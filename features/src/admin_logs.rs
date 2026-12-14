pub const COMMIT: Option<database::queries::admin_logs::Commit> =
    match option_env!("SERIALMINT_COMMIT") {
        None => None,
        Some(text) => match database::queries::admin_logs::Commit::new(text) {
            Ok(commit) => Some(commit),
            Err(_) => panic!("SERIALMINT_COMMIT is a commit's 40 lowercase hex digits"),
        },
    };

pub const BODY_BYTES_MAX: usize = 64 * 1024;

#[derive(Debug)]
pub enum Error {
    Database(database::Error),
    Seal(seal::SealError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "an admin's request wasn't logged: {error}"),
            Self::Seal(error) => {
                write!(formatter, "an admin's request wasn't sealed for its log: {error}")
            },
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug)]
#[must_use = "a log is answered once its handler returns"]
pub struct Opened {
    id: database::types::AdminLogId,
    answered: bool,
}

impl Drop for Opened {
    fn drop(&mut self) {
        if !self.answered {
            static UNANSWERED: std::sync::OnceLock<opentelemetry::metrics::Counter<u64>> =
                std::sync::OnceLock::new();
            let unanswered = UNANSWERED.get_or_init(|| {
                opentelemetry::global::meter(crate::SERVICE_NAME)
                    .u64_counter("admin.logs.unanswered")
                    .with_description("Admin requests whose code their log doesn't hold")
                    .with_unit("{request}")
                    .build()
            });
            unanswered.add(1, &[]);
        }
    }
}

pub struct Call<'a> {
    pub token: Option<&'a crate::admin_sessions::Token>,
    pub method: database::queries::admin_logs::Method,
    pub body: &'a [u8],
    pub trace_id: Option<database::queries::admin_logs::TraceId>,
}

async fn open_with<T, Gate>(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_>,
    gate: Gate,
) -> Result<(Opened, T), Error>
where
    Gate: AsyncFn(
        &mut database::WriteConnection<'_>,
        Option<&database::queries::admin_sessions::TokenDigest>,
    ) -> Result<(Option<database::types::AdminSessionId>, T), database::Error>,
{
    let Call { token, method, body, trace_id } = call;
    assert!(body.len() <= BODY_BYTES_MAX, "{}: an admin's request is bounded", body.len());
    let digest = token.map(crate::admin_sessions::Token::digest);
    let body: Option<seal::Ciphertext<database::queries::admin_logs::BodyClass>> =
        if body.is_empty() { None } else { Some(cipher.seal(body).map_err(Error::Seal)?) };
    let created = database.write(async move |connection| {
        let (admin_session_id, out) = gate(connection, digest.as_ref()).await?;
        let log = database::queries::admin_logs::NewLog {
            admin_session_id,
            method,
            body: body.as_ref(),
            commit: COMMIT,
            trace_id,
        };
        let id = database::queries::admin_logs::create(connection, log).await?;
        Ok((id, out))
    });
    let (id, out) = created.await.map_err(Error::Database)?;
    Ok((Opened { id, answered: false }, out))
}

pub async fn open(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_>,
) -> Result<Opened, Error> {
    let (opened, ()) = open_with(database, cipher, call, async |connection, digest| {
        let admin_session_id = match digest {
            None => None,
            Some(digest) => database::queries::admin_sessions::find_by_token(connection, digest)
                .await?
                .map(|session| session.id()),
        };
        Ok((admin_session_id, ()))
    })
    .await?;
    Ok(opened)
}

pub async fn open_permissioned(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_>,
    permission: crate::admin_permissions::Permission,
) -> Result<(Opened, crate::admin_permissions::Check), Error> {
    open_with(database, cipher, call, async move |connection, digest| {
        let Some(digest) = digest else {
            return Ok((None, crate::admin_permissions::Check::NoSession));
        };
        let gated = crate::admin_permissions::gate(connection, digest, permission);
        Ok(match gated.await? {
            crate::admin_permissions::Gated::NoSession => {
                (None, crate::admin_permissions::Check::NoSession)
            },
            crate::admin_permissions::Gated::Ended(session_id) => {
                (Some(session_id), crate::admin_permissions::Check::NoSession)
            },
            crate::admin_permissions::Gated::Checked { session_id, checked } => {
                (Some(session_id), checked.into())
            },
        })
    })
    .await
}

pub async fn answer(
    database: &database::Pool,
    mut opened: Opened,
    code: database::queries::admin_logs::Code,
) -> Result<(), database::Error> {
    let id = opened.id;
    let answered = database.write(async move |connection| {
        database::queries::admin_logs::answer(connection, id, code).await
    });
    let answered = answered.await;
    opened.answered = answered.is_ok();
    answered
}

#[derive(Debug)]
pub enum ListError {
    Database(database::Error),
    Open(seal::OpenError),
}

impl std::fmt::Display for ListError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => error.fmt(formatter),
            Self::Open(error) => write!(formatter, "an admin log's body didn't open: {error}"),
        }
    }
}

impl std::error::Error for ListError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoggedSession {
    pub id: database::types::AdminSessionId,
    pub admin_public_id: database::types::Uuidv7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedLog {
    pub id: database::types::AdminLogId,
    pub session: Option<LoggedSession>,
    pub method: database::queries::admin_logs::StoredMethod,
    pub body: Vec<u8>,
    pub commit: Option<database::queries::admin_logs::Commit>,
    pub trace_id: Option<database::queries::admin_logs::TraceId>,
    pub at: time::OffsetDateTime,
    pub code: Option<database::queries::admin_logs::Code>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub logs: Vec<DecryptedLog>,
    pub next_after: Option<database::types::AdminLogId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListOutcome {
    Listed(Page),
    NoSession,
    MustChangePassword,
    Forbidden,
}

enum ReadOutcome {
    Listed {
        rows: Vec<database::queries::admin_logs::LoggedRow>,
        public_ids:
            std::collections::BTreeMap<database::types::AdminUserId, database::types::Uuidv7>,
        next_after: Option<database::types::AdminLogId>,
    },
    NoSession,
    MustChangePassword,
    Forbidden,
}

pub async fn list(
    database: &database::Pool,
    cipher: &impl seal::Open,
    token: &crate::admin_sessions::Token,
    after: Option<database::types::AdminLogId>,
    page_size: database::queries::admin_logs::PageSize,
) -> Result<ListOutcome, ListError> {
    let digest = token.digest();
    let read = database
        .write(async move |connection| {
            let Some(admin) = crate::admin_sessions::authenticated(connection, &digest).await?
            else {
                return Ok(ReadOutcome::NoSession);
            };
            let permission = crate::admin_permissions::Permission::LIST_ADMIN_LOGS;
            match crate::admin_permissions::checked(connection, &admin, permission).await? {
                crate::admin_permissions::Checked::Permitted => {},
                crate::admin_permissions::Checked::Forbidden => {
                    return Ok(ReadOutcome::Forbidden);
                },
                crate::admin_permissions::Checked::MustChangePassword => {
                    return Ok(ReadOutcome::MustChangePassword);
                },
            }
            let page = database::queries::admin_logs::list(connection, after, page_size).await?;
            let next_after = page.more_after().map(|row| row.id);
            let rows = page.into_rows();
            let mut admin_user_ids: Vec<database::types::AdminUserId> = rows
                .iter()
                .filter_map(|row| row.session.map(|session| session.admin_user_id))
                .collect();
            admin_user_ids.sort_unstable();
            admin_user_ids.dedup();
            let mut public_ids = std::collections::BTreeMap::new();
            if !admin_user_ids.is_empty() {
                for named in
                    database::queries::admin_users::public_ids(connection, &admin_user_ids).await?
                {
                    public_ids.insert(named.id, named.public_id);
                }
                assert_eq!(public_ids.len(), admin_user_ids.len());
            }
            Ok(ReadOutcome::Listed { rows, public_ids, next_after })
        })
        .await
        .map_err(ListError::Database)?;
    let (rows, public_ids, next_after) = match read {
        ReadOutcome::Listed { rows, public_ids, next_after } => (rows, public_ids, next_after),
        ReadOutcome::NoSession => return Ok(ListOutcome::NoSession),
        ReadOutcome::MustChangePassword => return Ok(ListOutcome::MustChangePassword),
        ReadOutcome::Forbidden => return Ok(ListOutcome::Forbidden),
    };
    let mut logs = Vec::with_capacity(rows.len());
    for row in rows {
        let body = match row.body {
            Some(sealed) => {
                cipher.open::<seal::AdminLog, Vec<u8>, _>(&sealed).map_err(ListError::Open)?
            },
            None => Vec::new(),
        };
        let session = row.session.map(|session| {
            let Some(&admin_public_id) = public_ids.get(&session.admin_user_id) else {
                unreachable!("every admin user id in rows was loaded above");
            };
            LoggedSession { id: session.id, admin_public_id }
        });
        logs.push(DecryptedLog {
            id: row.id,
            session,
            method: row.method,
            body,
            commit: row.commit,
            trace_id: row.trace_id,
            at: row.at,
            code: row.code,
        });
    }
    Ok(ListOutcome::Listed(Page { logs, next_after }))
}

#[cfg(test)]
mod tests {
    use seal::Open as _;

    fn method(name: &'static str) -> database::queries::admin_logs::Method {
        database::queries::admin_logs::Method::new(database::queries::admin_logs::SERVICE, name)
            .unwrap()
    }

    async fn open(
        setup: &crate::admin_sessions::tests::Setup,
        token: Option<&crate::admin_sessions::Token>,
        body: &[u8],
    ) -> crate::admin_logs::Opened {
        let call = crate::admin_logs::Call {
            token,
            method: method("WhoAmI"),
            body,
            trace_id: database::queries::admin_logs::TraceId::new([7; 16]),
        };
        crate::admin_logs::open(&setup.database, &seal::testing::cipher(), call).await.unwrap()
    }

    async fn logs(setup: &crate::admin_sessions::tests::Setup) -> Vec<String> {
        let select = "SELECT concat_ws(' ', coalesce(admin_session_id::text, 'none'), method,
                        encode(trace_id, 'hex'), coalesce(commit, 'no-commit'),
                        coalesce((SELECT code::text FROM admin_log_answers
                                  WHERE admin_log_id = id), 'unanswered'))
                      FROM admin_logs ORDER BY id";
        let rows = setup.client.query(select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    #[tokio::test]
    async fn a_log_names_the_session_its_token_finds_and_none_for_another() {
        let setup = crate::admin_sessions::tests::setup().await;
        let signed_in = setup.signed_in(setup.password.expose()).await;
        let session: i64 =
            setup.client.query_one("SELECT id FROM admin_sessions", &[]).await.unwrap().get(0);
        let other = crate::admin_sessions::Token::from_text(&"A".repeat(43)).unwrap();

        let opened = [
            open(&setup, Some(&signed_in.token), b"a body").await,
            open(&setup, Some(&other), b"").await,
            open(&setup, None, b"").await,
        ];
        for opened in opened {
            let code = database::queries::admin_logs::Code::Ok;
            crate::admin_logs::answer(&setup.database, opened, code).await.unwrap();
        }

        let commit = crate::admin_logs::COMMIT
            .map_or_else(|| "no-commit".to_owned(), |commit| commit.as_str().to_owned());
        let path = "/serialmint.admin.v1.AdminService/WhoAmI";
        let trace = "07".repeat(16);
        assert_eq!(
            logs(&setup).await,
            [
                format!("{session} {path} {trace} {commit} 0"),
                format!("none {path} {trace} {commit} 0"),
                format!("none {path} {trace} {commit} 0"),
            ]
        );
        let rows = setup.client.query("SELECT body FROM admin_logs ORDER BY id", &[]).await;
        let cipher = seal::testing::cipher();
        let open_body = |row: &tokio_postgres::Row| {
            let sealed: Option<Vec<u8>> = row.get(0);
            sealed
                .map(|sealed| cipher.open::<seal::AdminLog, Vec<u8>, _>(sealed.as_slice()).unwrap())
        };
        let bodies: Vec<Option<Vec<u8>>> = rows.unwrap().iter().map(open_body).collect();
        assert_eq!(bodies, [Some(b"a body".to_vec()), None, None]);
    }

    #[tokio::test]
    async fn a_session_that_timed_out_is_still_named_and_an_ended_one_is_not() {
        let setup = crate::admin_sessions::tests::setup().await;
        let signed_in = setup.signed_in(setup.password.expose()).await;
        setup.pass(database::queries::admin_sessions::IDLE_MAX);

        let timed_out = open(&setup, Some(&signed_in.token), b"").await;
        let found = setup.authenticated(&signed_in.token).await;
        let ended = open(&setup, Some(&signed_in.token), b"").await;

        let no_session = matches!(found, crate::admin_sessions::AuthenticateOutcome::NoSession);
        assert!(no_session, "{found:?}");
        drop((timed_out, ended));
        let logs = logs(&setup).await;
        assert!(!logs[0].starts_with("none "), "{logs:?}");
        assert!(logs[1].starts_with("none "), "{logs:?}");
    }

    #[tokio::test]
    async fn a_log_is_answered_once_with_its_handler_s_code() {
        let setup = crate::admin_sessions::tests::setup().await;
        let opened = open(&setup, None, b"").await;

        let code = database::queries::admin_logs::Code::Unauthenticated;
        crate::admin_logs::answer(&setup.database, opened, code).await.unwrap();

        assert!(logs(&setup).await[0].ends_with(" 16"), "{:?}", logs(&setup).await);
    }

    #[tokio::test]
    async fn a_log_dropped_or_whose_answer_fails_is_counted_and_one_answered_is_not() {
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(metrics.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());
        let setup = crate::admin_sessions::tests::setup().await;
        let code = database::queries::admin_logs::Code::Ok;

        let answered = open(&setup, None, b"").await;
        crate::admin_logs::answer(&setup.database, answered, code).await.unwrap();
        drop(open(&setup, None, b"").await);
        let refuse = "ALTER TABLE admin_log_answers
                        ADD CONSTRAINT admin_log_answers_refused CHECK (FALSE) NOT VALID";
        setup.client.batch_execute(refuse).await.unwrap();
        let refused = open(&setup, None, b"").await;
        let failed = crate::admin_logs::answer(&setup.database, refused, code).await;

        assert!(failed.is_err(), "{failed:?}");
        meters.force_flush().unwrap();
        let exported = metrics.get_finished_metrics().unwrap();
        let last = exported.last().unwrap();
        let unanswered: Vec<u64> = last
            .scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == "admin.logs.unanswered")
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                ) = metric.data()
                else {
                    panic!("admin.logs.unanswered is a sum of whole numbers");
                };
                sum.data_points()
                    .map(opentelemetry_sdk::metrics::data::SumDataPoint::value)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(unanswered, [2]);
    }

    #[tokio::test]
    async fn two_pods_logging_at_once_never_conflict() {
        const ROUNDS: usize = 100;
        let setup = crate::admin_sessions::tests::setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        let connections = std::num::NonZeroU16::new(4).unwrap();
        let url = setup.test_database.url();
        let pod = || {
            let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
            database::testing::pool(url, connections, wait).unwrap()
        };
        let pods = [pod(), pod()];
        let log_rounds = async |database: &database::Pool, token| {
            let cipher = seal::testing::cipher();
            for round in 0..ROUNDS {
                let body = round.to_be_bytes();
                let call = crate::admin_logs::Call {
                    token,
                    method: method("WhoAmI"),
                    body: &body,
                    trace_id: None,
                };
                let opened = crate::admin_logs::open(database, &cipher, call).await.unwrap();
                let code = database::queries::admin_logs::Code::Ok;
                crate::admin_logs::answer(database, opened, code).await.unwrap();
            }
        };

        tokio::join!(log_rounds(&pods[0], Some(&token)), log_rounds(&pods[1], None));

        let logs = logs(&setup).await;
        assert_eq!(logs.len(), 2 * ROUNDS);
        assert_eq!(logs.iter().filter(|log| log.starts_with("none ")).count(), ROUNDS);
        assert!(logs.iter().all(|log| log.ends_with(" 0")), "{logs:?}");
    }

    #[tokio::test]
    async fn list_decrypts_paginates_joins_answers_and_enforces_permission() {
        let setup = crate::admin_sessions::tests::setup().await;
        let cipher = seal::testing::cipher();
        let unauthed = crate::admin_sessions::Token::generate().unwrap();
        let outcome = crate::admin_logs::list(
            &setup.database,
            &cipher,
            &unauthed,
            None,
            database::queries::admin_logs::PageSize::new(10).unwrap(),
        )
        .await
        .unwrap();
        assert!(matches!(outcome, crate::admin_logs::ListOutcome::NoSession));

        let token = setup.signed_in(setup.password.expose()).await.token;
        let must_change = crate::admin_logs::list(
            &setup.database,
            &cipher,
            &token,
            None,
            database::queries::admin_logs::PageSize::new(10).unwrap(),
        )
        .await
        .unwrap();
        assert!(matches!(must_change, crate::admin_logs::ListOutcome::MustChangePassword));

        *setup.clock.lock().unwrap() += time::Duration::seconds(1);
        let changed = setup
            .change_with(
                &token,
                setup.password.expose(),
                crate::admin_totp::Offered::Nothing,
                "correct horse battery staple",
            )
            .await;
        assert!(matches!(changed, crate::admin_sessions::ChangePasswordOutcome::Changed));

        let forbidden = crate::admin_logs::list(
            &setup.database,
            &cipher,
            &token,
            None,
            database::queries::admin_logs::PageSize::new(10).unwrap(),
        )
        .await
        .unwrap();
        assert!(matches!(forbidden, crate::admin_logs::ListOutcome::Forbidden));

        setup
            .client
            .execute(
                "INSERT INTO admin_user_permissions (admin_user_id, method, granted_at) \
                 SELECT id, '/serialmint.admin.v1.AdminService/ListAdminLogs', \
                        '2020-01-01T00:00:00Z'::timestamptz \
                 FROM admin_users",
                &[],
            )
            .await
            .unwrap();

        for index in 0_u8..3 {
            let body = [b'x', index];
            let trace_id = database::queries::admin_logs::TraceId::new([index + 1; 16]).unwrap();
            let call = crate::admin_logs::Call {
                token: Some(&token),
                method: method("WhoAmI"),
                body: &body,
                trace_id: Some(trace_id),
            };
            let opened = crate::admin_logs::open(&setup.database, &cipher, call).await.unwrap();
            crate::admin_logs::answer(
                &setup.database,
                opened,
                database::queries::admin_logs::Code::Ok,
            )
            .await
            .unwrap();
        }

        let first = crate::admin_logs::list(
            &setup.database,
            &cipher,
            &token,
            None,
            database::queries::admin_logs::PageSize::new(2).unwrap(),
        )
        .await
        .unwrap();
        let crate::admin_logs::ListOutcome::Listed(page_one) = first else {
            panic!("expected Listed, got {first:?}");
        };
        assert_eq!(page_one.logs.len(), 2);
        assert!(page_one.next_after.is_some());
        assert_eq!(page_one.logs[0].method.to_string(), "/serialmint.admin.v1.AdminService/WhoAmI");
        assert_eq!(page_one.logs[0].method.name(), "WhoAmI");
        assert_eq!(page_one.logs[0].trace_id.map(|trace| *trace.as_bytes()), Some([1; 16]));
        assert_eq!(page_one.logs[0].body, [b'x', 0]);
        assert_eq!(page_one.logs[0].code, Some(database::queries::admin_logs::Code::Ok));
        assert!(page_one.logs[0].session.is_some());

        let second = crate::admin_logs::list(
            &setup.database,
            &cipher,
            &token,
            page_one.next_after,
            database::queries::admin_logs::PageSize::new(2).unwrap(),
        )
        .await
        .unwrap();
        let crate::admin_logs::ListOutcome::Listed(page_two) = second else {
            panic!("expected Listed");
        };
        assert_eq!(page_two.logs.len(), 1);
        assert!(page_two.next_after.is_none());
        assert_eq!(page_two.logs[0].body, [b'x', 2]);
    }
}
