const ADMINS: &str = "
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    )
    SELECT ('01a1bb07-9a00-7e5f-8a6b-00000000000' || n)::uuid, '2026-11-08 12:00:00+00',
      decode(rpad('0001', 66, '0'), 'hex'), decode(repeat('0' || n, 32), 'hex'),
      'serialmint-7d9f8b6c4-x2k8q'
    FROM generate_series(1, 2) AS n;
    INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
    SELECT id, 'issued',
      '$argon2id$v=19$m=65536,t=3,p=4$BwcHBwcHBwcHBwcHBwcHBw$'
        || 'IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo',
      created_at
    FROM admin_users";

const ARGUMENTS: &str = "decode(rpad('0004', 62, '0'), 'hex')";

type Values = &'static [(&'static str, &'static str)];

fn insert(table: &str, held: Values, with: Values) -> String {
    for (column, _) in with {
        assert!(held.iter().any(|(name, _)| name == column), "{column}: a column of {table}");
    }
    let value = |column: &str, held: &'static str| {
        let given = with.iter().find(|(name, _)| *name == column);
        given.map_or(held, |(_, value)| value)
    };
    let columns: Vec<_> = held.iter().map(|(column, _)| *column).collect();
    let values: Vec<_> = held.iter().map(|(column, held)| value(column, held)).collect();
    format!("INSERT INTO {table} ({}) VALUES ({})", columns.join(", "), values.join(", "))
}

fn token(with: Values) -> String {
    let held = &[
        ("public_id", "'01a1bb07-9a00-7e5f-8a6b-0000000000a1'"),
        ("name", "'a token'"),
        ("token_sha256", "decode(repeat('01', 32), 'hex')"),
        ("created_at", "'2026-11-08 12:00:01+00'"),
        ("created_by_admin_user_id", "1"),
        ("expires_at", "'2026-11-09 12:00:01+00'"),
        ("revoked_at", "NULL"),
        ("revoked_by_admin_user_id", "NULL"),
    ];
    insert("mcp_tokens", held, with)
}

fn call(with: Values) -> String {
    let held = &[
        ("mcp_token_id", "1"),
        ("tool", "'get_solvency'"),
        ("arguments", ARGUMENTS),
        ("commit", "NULL"),
        ("trace_id", "NULL"),
        ("at", "'2026-11-08 12:00:02+00'"),
    ];
    insert("mcp_calls", held, with)
}

fn answer(outcome: &str) -> String {
    format!(
        "INSERT INTO mcp_call_answers (mcp_call_id, outcome)
         VALUES ((SELECT max(id) FROM mcp_calls), {outcome})"
    )
}

async fn setup(
    states: &[String],
) -> Result<(database::testing::TestDatabase, tokio_postgres::Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(ADMINS).await?;
    for state in states {
        client.batch_execute(state).await?;
    }
    Ok((test_database, client))
}

async fn refused_by(client: &tokio_postgres::Client, statement: &str) -> Option<String> {
    let error = client.batch_execute(statement).await.err()?;
    let error = error.as_db_error()?;
    Some(error.constraint().unwrap_or_else(|| error.message()).to_owned())
}

#[tokio::test]
async fn a_token_holds_its_digest_until_it_is_revoked_and_lives_30_days_at_most() {
    let (_test_database, client) = setup(&[]).await.unwrap();
    let refusals: [(&str, Values, &str); 16] = [
        (
            "revoked with its digest",
            &[("revoked_at", "'2026-11-08 13:00:00+00'"), ("revoked_by_admin_user_id", "1")],
            "mcp_tokens_revoked_without_its_token",
        ),
        (
            "unrevoked without its digest",
            &[("token_sha256", "NULL")],
            "mcp_tokens_revoked_without_its_token",
        ),
        (
            "revoked by no one",
            &[("token_sha256", "NULL"), ("revoked_at", "'2026-11-08 13:00:00+00'")],
            "mcp_tokens_revoked_by_an_admin",
        ),
        (
            "unrevoked by someone",
            &[("revoked_by_admin_user_id", "1")],
            "mcp_tokens_revoked_by_an_admin",
        ),
        (
            "revoked before it was made",
            &[
                ("token_sha256", "NULL"),
                ("revoked_at", "'2026-11-08 12:00:00+00'"),
                ("revoked_by_admin_user_id", "1"),
            ],
            "mcp_tokens_revoked_after_created",
        ),
        (
            "expired as it is made",
            &[("expires_at", "'2026-11-08 12:00:01+00'")],
            "mcp_tokens_expire_within_30_days",
        ),
        (
            "over 30 days",
            &[("expires_at", "'2026-12-08 12:00:01.000001+00'")],
            "mcp_tokens_expire_within_30_days",
        ),
        ("no name", &[("name", "''")], "mcp_token_name_of_1_to_64_plain_characters"),
        (
            "a name of 65 characters",
            &[("name", "repeat('a', 65)")],
            "mcp_token_name_of_1_to_64_plain_characters",
        ),
        (
            "a name that starts with a space",
            &[("name", "' a'")],
            "mcp_token_name_of_1_to_64_plain_characters",
        ),
        (
            "a name of two lines",
            &[("name", "E'a\\n'")],
            "mcp_token_name_of_1_to_64_plain_characters",
        ),
        ("a name beyond ASCII", &[("name", "'é'")], "mcp_token_name_of_1_to_64_plain_characters"),
        ("a digest of 31 bytes", &[("token_sha256", "decode(repeat('01', 31), 'hex')")], "sha256"),
        (
            "a public id of another version",
            &[("public_id", "'01a1bb07-9a00-4e5f-8a6b-0000000000a1'")],
            "uuidv7",
        ),
        (
            "made by no admin",
            &[("created_by_admin_user_id", "-1")],
            "mcp_tokens_created_by_admin_user_id_fkey",
        ),
        (
            "revoked by no admin there is",
            &[
                ("token_sha256", "NULL"),
                ("revoked_at", "'2026-11-08 13:00:00+00'"),
                ("revoked_by_admin_user_id", "-1"),
            ],
            "mcp_tokens_revoked_by_admin_user_id_fkey",
        ),
    ];
    for (label, with, constraint) in refusals {
        let refused = refused_by(&client, &token(with)).await;
        let held = refused.as_ref().is_some_and(|refused| refused.starts_with(constraint));
        assert!(held, "{label}: {refused:?}");
    }

    let longest = token(&[
        ("name", "'Z' || repeat('-', 60) || ' ._'"),
        ("expires_at", "'2026-12-08 12:00:01+00'"),
    ]);
    client.batch_execute(&longest).await.unwrap();
}

#[tokio::test]
async fn a_token_s_name_is_unique_until_it_is_revoked_and_its_digest_and_id_always() {
    let (_test_database, client) = setup(&[token(&[])]).await.unwrap();
    let another: Values = &[
        ("public_id", "'01a1bb07-9a00-7e5f-8a6b-0000000000a2'"),
        ("token_sha256", "decode(repeat('02', 32), 'hex')"),
    ];
    let refused = refused_by(&client, &token(another)).await;
    assert_eq!(refused.as_deref(), Some("mcp_tokens_name_unique_among_unrevoked"));
    let same_id = token(&[("name", "'b'"), ("token_sha256", "decode(repeat('02', 32), 'hex')")]);
    let refused = refused_by(&client, &same_id).await;
    assert_eq!(refused.as_deref(), Some("mcp_tokens_public_id_unique"));
    let same_digest =
        token(&[("name", "'b'"), ("public_id", "'01a1bb07-9a00-7e5f-8a6b-0000000000a2'")]);
    let refused = refused_by(&client, &same_digest).await;
    assert_eq!(refused.as_deref(), Some("mcp_tokens_token_sha256_unique"));

    let revoke = "UPDATE mcp_tokens SET token_sha256 = NULL, revoked_by_admin_user_id = 2,
                    revoked_at = '2026-11-08 13:00:00+00'";
    client.batch_execute(revoke).await.unwrap();
    client.batch_execute(&token(another)).await.unwrap();
    let refused = refused_by(&client, "DELETE FROM admin_users WHERE id = 2").await;
    assert!(refused.is_some(), "an admin that revoked a token stays");
}

#[tokio::test]
async fn a_call_is_of_a_token_with_its_arguments_sealed() {
    let (_test_database, client) = setup(&[token(&[])]).await.unwrap();
    let refusals: [(&str, Values, &str); 8] = [
        ("of no token", &[("mcp_token_id", "-1")], "mcp_calls_mcp_token_id_fkey"),
        ("a tool of no name", &[("tool", "''")], "mcp_tool_of_1_to_64_lowercase_characters"),
        ("a capital", &[("tool", "'Get'")], "mcp_tool_of_1_to_64_lowercase_characters"),
        ("a digit first", &[("tool", "'1_get'")], "mcp_tool_of_1_to_64_lowercase_characters"),
        (
            "a name of 65 characters",
            &[("tool", "repeat('a', 65)")],
            "mcp_tool_of_1_to_64_lowercase_characters",
        ),
        ("in the clear", &[("arguments", "convert_to('{}', 'UTF8')")], "sealed_bytea_sealed"),
        (
            "sealed as another class",
            &[("arguments", "decode(rpad('0003', 62, '0'), 'hex')")],
            "sealed_admin_log_class",
        ),
        ("a dirty commit", &[("commit", "'dirty'")], "git_commit_of_40_hex_digits"),
    ];
    for (label, with, constraint) in refusals {
        let refused = refused_by(&client, &call(with)).await;
        assert_eq!(refused.as_deref(), Some(constraint), "{label}");
    }
    for with in [
        &[][..],
        &[("tool", "'a' || repeat('_', 63)")],
        &[
            ("commit", "'0123456789abcdef0123456789abcdef01234567'"),
            ("trace_id", "decode(repeat('ab', 16), 'hex')"),
        ],
    ] {
        client.batch_execute(&call(with)).await.unwrap();
    }
    client.batch_execute(&answer("'answered'")).await.unwrap();
    let refused = refused_by(&client, &answer("'answered'")).await;
    assert_eq!(refused.as_deref(), Some("mcp_call_answers_pkey"));
}

#[tokio::test]
async fn a_call_and_its_answer_are_never_updated_deleted_or_truncated() {
    let states = [token(&[]), call(&[]), answer("'forbidden'")];
    let (_test_database, client) = setup(&states).await.unwrap();
    for statement in [
        "UPDATE mcp_calls SET tool = 'another'",
        "DELETE FROM mcp_calls",
        "TRUNCATE mcp_calls CASCADE",
        "UPDATE mcp_call_answers SET outcome = 'answered'",
        "DELETE FROM mcp_call_answers",
        "TRUNCATE mcp_call_answers",
        "TRUNCATE mcp_tokens CASCADE",
    ] {
        let refused = refused_by(&client, statement).await;
        assert_eq!(refused.as_deref(), Some("mcp_calls_kept"), "{statement}");
    }
    let count = "SELECT (SELECT count(*) FROM mcp_calls), (SELECT count(*) FROM mcp_call_answers)";
    let row = client.query_one(count, &[]).await.unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (1, 1));
}

#[tokio::test]
async fn with_no_call_logged_the_tables_can_be_emptied() {
    let (_test_database, client) = setup(&[]).await.unwrap();
    client.batch_execute("TRUNCATE mcp_calls, mcp_call_answers").await.unwrap();
}
