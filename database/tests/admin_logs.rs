#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Open as _;
use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

type Failed = Box<dyn std::error::Error>;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

const SESSION_TOKEN: u8 = 3;

const SESSION: &str = "
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    ) VALUES (
      '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00',
      decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('01', 32), 'hex'),
      'serialmint-7d9f8b6c4-x2k8q'
    );
    INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
    SELECT id, 'issued',
      '$argon2id$v=19$m=65536,t=3,p=4$BwcHBwcHBwcHBwcHBwcHBw$'
        || 'IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo',
      created_at
    FROM admin_users;
    INSERT INTO admin_user_auth_attempts (
      admin_user_id, kind, method, outcome, client_address, at
    )
    SELECT id, 'sign_in', 'password', 'succeeded', '203.0.113.7', created_at FROM admin_users;
    INSERT INTO admin_sessions (
      admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
    )
    SELECT id, sha256(decode(repeat('03', 32), 'hex')), created_at, created_at,
      (SELECT max(id) FROM admin_user_auth_attempts)
    FROM admin_users";

struct Setup {
    test_database: database::testing::TestDatabase,
    database: database_runtime::Database,
}

async fn setup() -> Result<Setup, Failed> {
    let test_database = database::testing::test_database().await;
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        database::Budgeting::WhenScoped,
    );
    Ok(Setup { test_database, database })
}

impl Setup {
    async fn session(&self) -> Result<database::types::AdminSessionId, Failed> {
        self.client().await?.batch_execute(SESSION).await?;
        let token = [SESSION_TOKEN; database::queries::admin_sessions::TOKEN_BYTES];
        let digest = database::queries::admin_sessions::TokenDigest::digest(&token);
        let found = self.database.read(async move |connection| {
            database::queries::admin_sessions::find_by_token(connection, &digest).await
        });
        Ok(found.await?.ok_or("no session of the token just made")?.id())
    }

    async fn log(
        &self,
        admin_session_id: Option<database::types::AdminSessionId>,
        name: &'static str,
        body: &[u8],
        commit: Option<database::queries::admin_logs::Commit>,
        trace_id: Option<database::queries::admin_logs::TraceId>,
    ) -> Result<database::types::AdminLogId, Failed> {
        let method = database::queries::admin_logs::Method::new(
            database::queries::admin_logs::SERVICE,
            name,
        )?;
        let body: Option<seal::Ciphertext<seal::AdminLog>> =
            if body.is_empty() { None } else { Some(seal::testing::cipher().seal(body)?) };
        let created = self.database.write(async move |connection| {
            let log = database::queries::admin_logs::NewLog {
                admin_session_id,
                method,
                body: body.as_ref(),
                commit,
                trace_id,
            };
            database::queries::admin_logs::create(connection, log).await
        });
        Ok(created.await?)
    }

    async fn answer(
        &self,
        id: database::types::AdminLogId,
        code: database::queries::admin_logs::Code,
    ) -> Result<(), database::Error> {
        self.database
            .write(async move |connection| {
                database::queries::admin_logs::answer(connection, id, code).await
            })
            .await
    }

    async fn client(&self) -> Result<tokio_postgres::Client, Failed> {
        let (client, connection) =
            tokio_postgres::connect(self.test_database.url(), tokio_postgres::NoTls).await?;
        tokio::spawn(connection);
        Ok(client)
    }
}

#[tokio::test]
async fn a_log_holds_what_it_was_given_and_its_body_sealed_or_none_where_empty() {
    let setup = setup().await.unwrap();
    let session = setup.session().await.unwrap();
    let commit = database::queries::admin_logs::Commit::new(COMMIT).unwrap();
    let trace_id = database::queries::admin_logs::TraceId::new([0xab; 16]).unwrap();

    let first =
        setup.log(Some(session), "WhoAmI", b"a body", Some(commit), Some(trace_id)).await.unwrap();
    let second = setup.log(None, "SignIn", b"", None, None).await.unwrap();

    assert!(*second > *first, "{first:?} then {second:?}");
    let client = setup.client().await.unwrap();
    let rows = client
        .query(
            "SELECT id, admin_session_id, method, body, commit, trace_id
             FROM admin_logs ORDER BY id",
            &[],
        )
        .await
        .unwrap();
    let held: Vec<_> = rows
        .iter()
        .map(|row| {
            let body: Option<Vec<u8>> = row.get(3);
            let opened = body.map(|body| {
                seal::testing::cipher().open::<seal::AdminLog, Vec<u8>, _>(body.as_slice()).unwrap()
            });
            (
                row.get::<_, i64>(0),
                row.get::<_, Option<i64>>(1),
                row.get::<_, String>(2),
                opened,
                row.get::<_, Option<String>>(4),
                row.get::<_, Option<Vec<u8>>>(5),
            )
        })
        .collect();
    assert_eq!(
        held,
        [
            (
                *first,
                Some(*session),
                "/serialmint.admin.v1.AdminService/WhoAmI".to_owned(),
                Some(b"a body".to_vec()),
                Some(COMMIT.to_owned()),
                Some(vec![0xab; 16]),
            ),
            (
                *second,
                None,
                "/serialmint.admin.v1.AdminService/SignIn".to_owned(),
                None,
                None,
                None,
            ),
        ]
    );
}

#[tokio::test]
async fn a_log_is_answered_once() {
    let setup = setup().await.unwrap();
    let first = setup.log(None, "SignIn", b"", None, None).await.unwrap();
    let second = setup.log(None, "SignIn", b"", None, None).await.unwrap();

    setup.answer(first, database::queries::admin_logs::Code::Unauthenticated).await.unwrap();
    setup.answer(second, database::queries::admin_logs::Code::Ok).await.unwrap();
    let again = setup.answer(first, database::queries::admin_logs::Code::Ok).await.unwrap_err();

    let database::Error::Query(diesel::result::Error::DatabaseError(kind, info)) = again else {
        panic!("{again:?}");
    };
    assert!(matches!(kind, diesel::result::DatabaseErrorKind::UniqueViolation), "{kind:?}");
    assert_eq!(info.constraint_name(), Some("admin_log_answers_pkey"));
    let client = setup.client().await.unwrap();
    let rows = client
        .query("SELECT admin_log_id, code FROM admin_log_answers ORDER BY admin_log_id", &[])
        .await
        .unwrap();
    let held: Vec<(i64, i16)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
    assert_eq!(held, [(*first, 16), (*second, 0)]);
}

#[tokio::test]
async fn list_filters_by_response_code_only_when_codes_are_provided() {
    let setup = setup().await.unwrap();
    let first = setup.log(None, "SignIn", b"", None, None).await.unwrap();
    let second = setup.log(None, "SignIn", b"", None, None).await.unwrap();
    setup.answer(first, database::queries::admin_logs::Code::Unauthenticated).await.unwrap();
    setup.answer(second, database::queries::admin_logs::Code::Ok).await.unwrap();

    let all = setup
        .database
        .read(async move |connection| {
            database::queries::admin_logs::list(
                connection,
                database::queries::admin_logs::ListQuery {
                    order: database::queries::admin_logs::Order::Asc { after: None },
                    page_size: database::queries::admin_logs::PageSize::DEFAULT,
                    methods: None,
                    admin_public_id: None,
                    codes: &[],
                    time_range: database::queries::admin_logs::TimeRange::default(),
                },
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(all.rows().iter().map(|row| row.id).collect::<Vec<_>>(), vec![first, second]);

    let only_unauth = setup
        .database
        .read(async move |connection| {
            database::queries::admin_logs::list(
                connection,
                database::queries::admin_logs::ListQuery {
                    order: database::queries::admin_logs::Order::Asc { after: None },
                    page_size: database::queries::admin_logs::PageSize::DEFAULT,
                    methods: None,
                    admin_public_id: None,
                    codes: &[database::queries::admin_logs::Code::Unauthenticated],
                    time_range: database::queries::admin_logs::TimeRange::default(),
                },
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(only_unauth.rows().iter().map(|row| row.id).collect::<Vec<_>>(), vec![first]);
}

#[tokio::test]
async fn list_respects_inclusive_bounds_between_stored_microseconds() {
    let setup = setup().await.unwrap();
    setup
        .client()
        .await
        .unwrap()
        .batch_execute(
            "INSERT INTO admin_logs (method, at) VALUES
         ('/serialmint.admin.v1.AdminService/SignIn', '1999-12-31 23:59:59.999999+00'),
         ('/serialmint.admin.v1.AdminService/SignIn', '2000-01-01 00:00:00+00'),
         ('/serialmint.admin.v1.AdminService/SignIn', '2000-01-01 00:00:00.000001+00')",
        )
        .await
        .unwrap();
    let middle = time::OffsetDateTime::from_unix_timestamp(946_684_800).unwrap();
    let nanos = time::Duration::nanoseconds;
    for (start, end, expected) in [
        (0, 0, vec![middle]),
        (-999, 999, vec![middle]),
        (1, 999, vec![]),
        (1, 1000, vec![middle + nanos(1000)]),
        (-1000, -1, vec![middle - nanos(1000)]),
    ] {
        let time_range = database::queries::admin_logs::TimeRange::new(
            Some(middle + nanos(start)),
            Some(middle + nanos(end)),
        )
        .unwrap();
        let page = setup
            .database
            .read(async move |connection| {
                database::queries::admin_logs::list(
                    connection,
                    database::queries::admin_logs::ListQuery {
                        order: database::queries::admin_logs::Order::Asc { after: None },
                        page_size: database::queries::admin_logs::PageSize::DEFAULT,
                        methods: None,
                        admin_public_id: None,
                        codes: &[],
                        time_range,
                    },
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(page.rows().iter().map(|row| row.at).collect::<Vec<_>>(), expected);
        assert!(page.more_after().is_none());
    }
}

const DEACTIVATED: &str = "01a1bb07-9a00-7e5f-8a6b-000000000007";

const UNKNOWN: &str = "01a1bb07-9a00-7e5f-8a6b-ffffffffffff";

const SEED_FILTER_LOGS: &str = "
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host, deactivated_at
    )
    SELECT
      ('01a1bb07-9a00-7e5f-8a6b-' || lpad(to_hex(n), 12, '0'))::uuid,
      TIMESTAMPTZ '2026-11-08 12:00:00+00',
      decode(rpad('0001', 62, '0'), 'hex'),
      decode(lpad(to_hex(n), 64, '0'), 'hex'),
      'serialmint-7d9f8b6c4-x2k8q',
      CASE WHEN n = 7 THEN TIMESTAMPTZ '2026-12-01 00:00:00+00' END
    FROM generate_series(1, 100) AS n;
    INSERT INTO admin_user_auth_attempts (
      admin_user_id, kind, method, outcome, client_address, at
    )
    SELECT admin_users.id, 'sign_in', 'password', 'succeeded', '203.0.113.7',
      TIMESTAMPTZ '2026-11-09 00:00:00+00' + make_interval(mins => n)
    FROM generate_series(1, 5000) AS n
    INNER JOIN admin_users
      ON admin_users.email_blind_index = decode(lpad(to_hex(1 + n % 100), 64, '0'), 'hex')
    ORDER BY n;
    INSERT INTO admin_sessions (
      admin_user_id, created_at, last_seen_at, ended_at, ended_by, sign_in_attempt_id
    )
    SELECT admin_user_id, at, at, at + INTERVAL '1 second', 'signed_out', id
    FROM admin_user_auth_attempts
    ORDER BY id;
    INSERT INTO admin_logs (admin_session_id, method, at)
    SELECT
      (SELECT id FROM admin_sessions WHERE n % 2 = 0 AND id = n / 2),
      CASE
        WHEN n % 250 = 0 THEN '/serialmint.admin.v1.AdminService/RotateKeyset'
        WHEN n % 500 = 1 THEN '/serialmint.admin.v1.AdminService/SetControls'
        WHEN n % 500 = 2 THEN '/cashu_mint.admin.v1.AdminService/SetControls'
        ELSE '/serialmint.admin.v1.AdminService/WhoAmI'
      END,
      TIMESTAMPTZ '2026-11-01 00:00:00+00' + make_interval(secs => n)
    FROM generate_series(1, 10000) AS n;
    INSERT INTO admin_log_answers (admin_log_id, code)
    SELECT
      id,
      CASE
        WHEN id % 500 = 0 THEN 7
        WHEN id % 500 = 1 THEN 16
        ELSE 0
      END
    FROM admin_logs
    WHERE id <= 9990;
    ANALYZE admin_users;
    ANALYZE admin_sessions;
    ANALYZE admin_logs;
    ANALYZE admin_log_answers";

const DROP_FILTER_INDEXES: &str = "
    DROP INDEX admin_log_answers_by_code;
    DROP INDEX admin_logs_by_at;
    DROP INDEX admin_logs_by_method;
    DROP INDEX admin_sessions_by_admin_user";

const LISTED: &str = "
    SELECT admin_logs.id, admin_logs.method, admin_logs.at, admin_log_answers.code,
      admin_sessions.id, admin_users.public_id
    FROM admin_logs
    LEFT OUTER JOIN admin_log_answers ON admin_log_answers.admin_log_id = admin_logs.id
    LEFT OUTER JOIN (
      admin_sessions INNER JOIN admin_users ON admin_users.id = admin_sessions.admin_user_id
    ) ON admin_logs.admin_session_id = admin_sessions.id";

fn public_id(text: &str) -> Result<database::types::Uuidv7, Failed> {
    Ok(database::types::Uuidv7::try_from(uuid::Uuid::try_parse(text)?)?)
}

fn collect_plan_nodes(
    plan: &serde_json::Value,
    indexes: &mut Vec<String>,
    node_types: &mut Vec<String>,
) {
    if let Some(node_type) = plan.get("Node Type").and_then(serde_json::Value::as_str) {
        node_types.push(node_type.to_owned());
    }
    if let Some(index_name) = plan.get("Index Name").and_then(serde_json::Value::as_str) {
        indexes.push(index_name.to_owned());
    }
    if let Some(children) = plan.get("Plans").and_then(serde_json::Value::as_array) {
        for child in children {
            collect_plan_nodes(child, indexes, node_types);
        }
    }
}

async fn explain_plan(
    client: &tokio_postgres::Client,
    sql: &str,
) -> Result<(Vec<String>, Vec<String>, u64), Failed> {
    let messages =
        client.simple_query(&format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {sql}")).await?;
    let payload: String = messages
        .into_iter()
        .filter_map(|message| match message {
            tokio_postgres::SimpleQueryMessage::Row(row) => row.get(0).map(str::to_owned),
            _ => None,
        })
        .collect();
    let json: serde_json::Value = serde_json::from_str(&payload)?;
    let root = &json[0]["Plan"];
    let mut indexes = Vec::new();
    let mut node_types = Vec::new();
    collect_plan_nodes(root, &mut indexes, &mut node_types);
    let shared_hit = root.get("Shared Hit Blocks").and_then(serde_json::Value::as_u64).unwrap_or(0);
    let shared_read =
        root.get("Shared Read Blocks").and_then(serde_json::Value::as_u64).unwrap_or(0);
    Ok((indexes, node_types, shared_hit + shared_read))
}

type PageSnapshot = (
    Vec<(
        database::types::AdminLogId,
        database::queries::admin_logs::StoredMethod,
        time::OffsetDateTime,
        Option<database::queries::admin_logs::Code>,
        Option<database::queries::admin_logs::LoggedSession>,
    )>,
    Option<database::types::AdminLogId>,
);

async fn list_snapshot(
    database: &database_runtime::Database,
    order: database::queries::admin_logs::Order,
    page_size: database::queries::admin_logs::PageSize,
    methods: Option<Vec<database::queries::admin_logs::StoredMethod>>,
    admin_public_id: Option<database::types::Uuidv7>,
    codes: Vec<database::queries::admin_logs::Code>,
    time_range: database::queries::admin_logs::TimeRange,
) -> Result<PageSnapshot, Failed> {
    let page = database
        .read(async move |connection| {
            database::queries::admin_logs::list(
                connection,
                database::queries::admin_logs::ListQuery {
                    order,
                    page_size,
                    methods: methods.as_deref(),
                    admin_public_id,
                    codes: &codes,
                    time_range,
                },
            )
            .await
        })
        .await?;
    let rows = page
        .rows()
        .iter()
        .map(|row| (row.id, row.method.clone(), row.at, row.code, row.session))
        .collect();
    let more_after = page.more_after().map(|row| row.id);
    Ok((rows, more_after))
}

async fn collect_filter_snapshots(
    database: &database_runtime::Database,
) -> Result<Vec<(PageSnapshot, Option<PageSnapshot>)>, Failed> {
    let page_size = database::queries::admin_logs::PageSize::new(25)?;
    let rotate = database::queries::admin_logs::MethodName::parse("RotateKeyset")?.stored_pair();
    let set_controls =
        database::queries::admin_logs::MethodName::parse("SetControls")?.stored_pair();
    let mutations: Vec<_> = rotate.iter().chain(set_controls.iter()).cloned().collect();
    let base = time::OffsetDateTime::from_unix_timestamp(1_793_491_200)?;
    let window = database::queries::admin_logs::TimeRange::new(
        Some(base + time::Duration::seconds(3600)),
        Some(base + time::Duration::seconds(3660)),
    )
    .ok_or("valid time range")?;
    let error_codes = vec![
        database::queries::admin_logs::Code::PermissionDenied,
        database::queries::admin_logs::Code::Unauthenticated,
    ];
    let every_time = database::queries::admin_logs::TimeRange::default();
    let cases = [
        (Some(rotate.to_vec()), None, Vec::new(), every_time),
        (Some(mutations), None, Vec::new(), every_time),
        (None, None, Vec::new(), window),
        (None, None, error_codes, every_time),
        (None, Some(public_id(DEACTIVATED)?), Vec::new(), every_time),
        (None, None, Vec::new(), every_time),
    ];
    let mut snapshots = Vec::new();
    for (methods, admin_public_id, codes, time_range) in cases {
        let asc_first = list_snapshot(
            database,
            database::queries::admin_logs::Order::Asc { after: None },
            page_size,
            methods.clone(),
            admin_public_id,
            codes.clone(),
            time_range,
        )
        .await?;
        let asc_next = if let Some(cursor) = asc_first.1 {
            Some(
                list_snapshot(
                    database,
                    database::queries::admin_logs::Order::Asc { after: Some(cursor) },
                    page_size,
                    methods.clone(),
                    admin_public_id,
                    codes.clone(),
                    time_range,
                )
                .await?,
            )
        } else {
            None
        };
        snapshots.push((asc_first, asc_next));

        let desc_first = list_snapshot(
            database,
            database::queries::admin_logs::Order::Desc { before: None },
            page_size,
            methods.clone(),
            admin_public_id,
            codes.clone(),
            time_range,
        )
        .await?;
        let desc_next = if let Some(cursor) = desc_first.1 {
            Some(
                list_snapshot(
                    database,
                    database::queries::admin_logs::Order::Desc { before: Some(cursor) },
                    page_size,
                    methods,
                    admin_public_id,
                    codes,
                    time_range,
                )
                .await?,
            )
        } else {
            None
        };
        snapshots.push((desc_first, desc_next));
    }
    Ok(snapshots)
}

#[tokio::test]
async fn list_filter_indexes_are_used_and_preserve_paginated_results() {
    let setup = setup().await.unwrap();
    let client = setup.client().await.unwrap();
    client.batch_execute(SEED_FILTER_LOGS).await.unwrap();

    let explain_cases = [
        (
            "method",
            "admin_logs_by_method",
            "admin_logs.method = ANY(ARRAY[
               '/serialmint.admin.v1.AdminService/RotateKeyset'
             ])
             ORDER BY admin_logs.id DESC",
        ),
        (
            "mutations_only",
            "admin_logs_by_method",
            "admin_logs.method = ANY(ARRAY[
               '/serialmint.admin.v1.AdminService/RotateKeyset',
               '/serialmint.admin.v1.AdminService/SetControls',
               '/cashu_mint.admin.v1.AdminService/SetControls'
             ])
             ORDER BY admin_logs.id DESC",
        ),
        (
            "at",
            "admin_logs_by_at",
            "admin_logs.at >= TIMESTAMPTZ '2026-11-01 01:00:00+00'
               AND admin_logs.at <= TIMESTAMPTZ '2026-11-01 01:01:00+00'
             ORDER BY admin_logs.id ASC",
        ),
        (
            "code",
            "admin_log_answers_by_code",
            "admin_log_answers.code = ANY(ARRAY[7::smallint, 16::smallint])
             ORDER BY admin_logs.id DESC",
        ),
        (
            "admin_public_id",
            "admin_sessions_by_admin_user",
            "admin_users.public_id = '01a1bb07-9a00-7e5f-8a6b-000000000007'
             ORDER BY admin_logs.id DESC",
        ),
    ]
    .map(|(label, index, filter)| (label, index, format!("{LISTED} WHERE {filter} LIMIT 51")));

    let mut indexed_buffers = Vec::new();
    for (label, expected_index, sql) in &explain_cases {
        let (indexes, _node_types, buffers) = explain_plan(&client, sql).await.unwrap();
        assert!(
            indexes.iter().any(|index| index == expected_index),
            "{label}: expected {expected_index}, saw {indexes:?}"
        );
        indexed_buffers.push((*label, buffers));
    }

    let indexed_snapshots = collect_filter_snapshots(&setup.database).await.unwrap();
    assert!(indexed_snapshots.iter().all(|(first, _)| !first.0.is_empty()));
    assert!(indexed_snapshots.last().unwrap().0.0.iter().any(|(_, _, _, code, _)| code.is_none()));

    client.batch_execute(DROP_FILTER_INDEXES).await.unwrap();

    for ((label, expected_index, sql), (checked_label, with_index_buffers)) in
        explain_cases.iter().zip(indexed_buffers)
    {
        assert_eq!(*label, checked_label);
        let (indexes, node_types, without_index_buffers) =
            explain_plan(&client, sql).await.unwrap();
        assert!(
            !indexes.iter().any(|index| index == expected_index),
            "{label}: dropped index {expected_index} still present in {indexes:?}"
        );
        assert!(
            node_types.iter().any(|node_type| node_type == "Seq Scan"),
            "{label}: expected Seq Scan without index, saw {node_types:?}"
        );
        assert!(
            with_index_buffers < without_index_buffers,
            "{label}: expected fewer shared buffers with {expected_index} \
             ({with_index_buffers} vs {without_index_buffers})"
        );
    }

    let unindexed_snapshots = collect_filter_snapshots(&setup.database).await.unwrap();
    assert_eq!(indexed_snapshots, unindexed_snapshots);
}

#[tokio::test]
async fn list_names_each_session_s_admin_and_filters_by_an_admin() {
    let setup = setup().await.unwrap();
    setup.client().await.unwrap().batch_execute(SEED_FILTER_LOGS).await.unwrap();
    let max = database::queries::admin_logs::PageSize::MAX;
    let list = async |admin_public_id| {
        let order = database::queries::admin_logs::Order::Asc { after: None };
        let every_time = database::queries::admin_logs::TimeRange::default();
        let listed =
            list_snapshot(&setup.database, order, max, None, admin_public_id, vec![], every_time);
        listed.await.unwrap()
    };

    let (all, more_after) = list(None).await;
    assert!(more_after.is_some());
    assert_eq!(all.len(), 100);
    for (id, _, _, _, session) in all {
        let expected = (*id % 2 == 0).then(|| {
            let session = *id / 2;
            let admin = format!("01a1bb07-9a00-7e5f-8a6b-{:012x}", 1 + session % 100);
            (session, public_id(&admin).unwrap())
        });
        assert_eq!(session.map(|session| (*session.id, session.admin_public_id)), expected);
    }

    let deactivated = public_id(DEACTIVATED).unwrap();
    let (theirs, more_after) = list(Some(deactivated)).await;
    assert_eq!(more_after, None);
    let ids: Vec<i64> = theirs.iter().map(|(id, _, _, _, _)| **id).collect();
    assert_eq!(ids, (0..50).map(|n| 2 * (6 + 100 * n)).collect::<Vec<_>>());
    assert!(theirs.iter().all(|(_, _, _, _, session)| {
        session.is_some_and(|session| session.admin_public_id == deactivated)
    }));

    assert_eq!(list(Some(public_id(UNKNOWN).unwrap())).await, (Vec::new(), None));
}

#[tokio::test]
async fn list_uses_the_filter_indexes_each_time_a_connection_runs_it() {
    const RUNS: i64 = 12;
    const POLLS_MAX: usize = 1000;

    let setup = setup().await.unwrap();
    let client = setup.client().await.unwrap();
    client.batch_execute(SEED_FILTER_LOGS).await.unwrap();
    let rotate = database::queries::admin_logs::MethodName::parse("RotateKeyset").unwrap();
    let base = time::OffsetDateTime::from_unix_timestamp(1_793_491_200).unwrap();
    let window = database::queries::admin_logs::TimeRange::new(
        Some(base + time::Duration::seconds(3600)),
        Some(base + time::Duration::seconds(3630)),
    )
    .unwrap();
    let every_time = database::queries::admin_logs::TimeRange::default();
    let denied = vec![database::queries::admin_logs::Code::PermissionDenied];
    let page_size = database::queries::admin_logs::PageSize::new(25).unwrap();
    for (methods, admin_public_id, codes, time_range, listed) in [
        (Some(rotate.stored_pair().to_vec()), None, Vec::new(), every_time, 25),
        (None, None, Vec::new(), window, 25),
        (None, None, denied, every_time, 19),
        (None, Some(public_id(DEACTIVATED).unwrap()), Vec::new(), every_time, 25),
    ] {
        for _ in 0..RUNS {
            let (rows, _more_after) = list_snapshot(
                &setup.database,
                database::queries::admin_logs::Order::Desc { before: None },
                page_size,
                methods.clone(),
                admin_public_id,
                codes.clone(),
                time_range,
            )
            .await
            .unwrap();
            assert_eq!(rows.len(), listed);
        }
    }

    let Setup { test_database: _test_database, database } = setup;
    drop(database);
    let mut closed = false;
    for _ in 0..POLLS_MAX {
        let active: i64 = client
            .query_one(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND application_name = 'test'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        if active == 0 {
            closed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(closed, "expected the pool's connection to close and flush its statistics");

    for index in [
        "admin_logs_by_method",
        "admin_logs_by_at",
        "admin_log_answers_by_code",
        "admin_sessions_by_admin_user",
    ] {
        let scans: i64 = client
            .query_one(
                "SELECT idx_scan FROM pg_stat_user_indexes WHERE indexrelname = $1::text",
                &[&index],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(scans, RUNS, "{index}");
    }
}

#[tokio::test]
async fn list_without_bodies_matches_list_metadata_filters_and_pagination() {
    let setup = setup().await.unwrap();
    let session = setup.session().await.unwrap();
    let admin_public_id = public_id("01a1bb07-9a00-7e5f-8a6b-000000000001").unwrap();
    let commit = database::queries::admin_logs::Commit::new(COMMIT).unwrap();
    let trace_id = database::queries::admin_logs::TraceId::new([0xcd; 16]).unwrap();

    let with_body = setup
        .log(Some(session), "WhoAmI", b"sealed request body", Some(commit), Some(trace_id))
        .await
        .unwrap();
    setup.answer(with_body, database::queries::admin_logs::Code::Ok).await.unwrap();

    let without_body_or_answer = setup.log(None, "SetCronEnabled", b"", None, None).await.unwrap();

    let legacy_body: seal::Ciphertext<seal::AdminLog> =
        seal::testing::cipher().seal(b"legacy sealed body").unwrap();
    let client = setup.client().await.unwrap();
    client
        .execute(
            "INSERT INTO admin_logs (admin_session_id, method, body, at) \
             VALUES ($1, '/cashu_mint.admin.v1.AdminService/SetCronEnabled', $2::bytea, \
                     TIMESTAMPTZ '2026-11-10 00:00:00+00')",
            &[&*session, &legacy_body.as_bytes()],
        )
        .await
        .unwrap();
    let legacy_id: i64 =
        client.query_one("SELECT max(id) FROM admin_logs", &[]).await.unwrap().get(0);
    let legacy = database::types::AdminLogId::from_positive(legacy_id).unwrap();
    setup.answer(legacy, database::queries::admin_logs::Code::PermissionDenied).await.unwrap();

    let project = |row: &database::queries::admin_logs::LoggedRow| {
        database::queries::admin_logs::LoggedMetadataRow {
            id: row.id,
            session: row.session,
            method: row.method.clone(),
            commit: row.commit,
            trace_id: row.trace_id,
            at: row.at,
            code: row.code,
        }
    };

    let set_cron = database::queries::admin_logs::MethodName::parse("SetCronEnabled")
        .unwrap()
        .stored_pair()
        .to_vec();
    let legacy_at = time::OffsetDateTime::from_unix_timestamp(1_794_268_800).unwrap();
    let legacy_window =
        database::queries::admin_logs::TimeRange::new(Some(legacy_at), Some(legacy_at)).unwrap();
    let cases = [
        (
            database::queries::admin_logs::Order::Desc { before: None },
            database::queries::admin_logs::PageSize::new(2).unwrap(),
            None,
            None,
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        ),
        (
            database::queries::admin_logs::Order::Desc { before: Some(without_body_or_answer) },
            database::queries::admin_logs::PageSize::new(2).unwrap(),
            None,
            None,
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        ),
        (
            database::queries::admin_logs::Order::Asc { after: Some(with_body) },
            database::queries::admin_logs::PageSize::DEFAULT,
            Some(set_cron),
            None,
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        ),
        (
            database::queries::admin_logs::Order::Desc { before: None },
            database::queries::admin_logs::PageSize::DEFAULT,
            None,
            Some(admin_public_id),
            vec![database::queries::admin_logs::Code::PermissionDenied],
            legacy_window,
        ),
    ];

    for (order, page_size, methods, admin_filter, codes, time_range) in cases {
        let (full, metadata) = setup
            .database
            .read(async move |connection| {
                let query = database::queries::admin_logs::ListQuery {
                    order,
                    page_size,
                    methods: methods.as_deref(),
                    admin_public_id: admin_filter,
                    codes: &codes,
                    time_range,
                };
                let full = database::queries::admin_logs::list(connection, query).await?;
                let metadata =
                    database::queries::admin_logs::list_without_bodies(connection, query).await?;
                Ok((full, metadata))
            })
            .await
            .unwrap();
        let expected_rows: Vec<_> = full.rows().iter().map(project).collect();
        assert_eq!(metadata.rows(), expected_rows.as_slice());
        assert_eq!(metadata.more_after().map(|row| row.id), full.more_after().map(|row| row.id));
    }
}

#[test]
fn a_commit_s_text_is_its_digits() {
    let commit = database::queries::admin_logs::Commit::new(COMMIT).unwrap();

    assert_eq!(commit.as_str(), COMMIT);
    assert_eq!(
        database::queries::admin_logs::Commit::new(""),
        Err(database::queries::admin_logs::NotACommit)
    );
}

#[test]
fn a_method_s_name_is_at_most_64_bytes() {
    let check = |name: &str| {
        database::queries::admin_logs::Method::check(database::queries::admin_logs::SERVICE, name)
    };
    let max = database::queries::admin_logs::METHOD_NAME_BYTES_MAX;

    assert_eq!(check(&"A".repeat(max)), Ok(()));
    for bytes in [max + 1, max + 2] {
        assert_eq!(check(&"A".repeat(bytes)), Err(database::queries::admin_logs::NotAMethod::Name));
    }
}

#[test]
fn each_refusal_says_what_a_value_has_to_be() {
    assert_eq!(
        database::queries::admin_logs::NotAMethod::OtherService.to_string(),
        "a method of a service other than serialmint.admin.v1.AdminService"
    );
    assert_eq!(
        database::queries::admin_logs::NotAMethod::Name.to_string(),
        "a method's name is an ASCII capital and up to 63 more ASCII letters and digits"
    );
    assert_eq!(
        database::queries::admin_logs::NotACommit.to_string(),
        "a commit is 40 lowercase hex digits"
    );
}
