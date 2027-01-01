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
            static UNANSWERED: std::sync::LazyLock<opentelemetry::metrics::Counter<u64>> =
                std::sync::LazyLock::new(|| {
                    opentelemetry::global::meter(crate::SERVICE_NAME)
                        .u64_counter("admin.logs.unanswered")
                        .with_description("Admin requests whose code their log doesn't hold")
                        .with_unit("{request}")
                        .build()
                });
            UNANSWERED.add(1, &[]);
        }
    }
}

pub struct Call<'a> {
    pub commit: Option<database::queries::admin_logs::Commit>,
    pub token: Option<&'a crate::admin_sessions::Token>,
    pub method: database::queries::admin_logs::Method,
    pub body: &'a [u8],
    pub trace_id: Option<database::queries::admin_logs::TraceId>,
}

type SealedBody = Option<seal::Ciphertext<database::queries::admin_logs::BodyClass>>;

struct Prepared {
    commit: Option<database::queries::admin_logs::Commit>,
    digest: Option<database::queries::admin_sessions::TokenDigest>,
    method: database::queries::admin_logs::Method,
    body: SealedBody,
    trace_id: Option<database::queries::admin_logs::TraceId>,
}

impl Prepared {
    fn seal(cipher: &impl seal::Seal, call: &Call<'_>) -> Result<Self, Error> {
        let Call { commit, token, method, body, trace_id } = *call;
        assert!(body.len() <= BODY_BYTES_MAX, "{}: an admin's request is bounded", body.len());
        let body =
            if body.is_empty() { None } else { Some(cipher.seal(body).map_err(Error::Seal)?) };
        let digest = token.map(crate::admin_sessions::Token::digest);
        Ok(Self { commit, digest, method, body, trace_id })
    }

    async fn create(
        &self,
        connection: &mut database::WriteConnection<'_>,
        admin_session_id: Option<database::types::AdminSessionId>,
    ) -> Result<database::types::AdminLogId, database::Error> {
        let log = database::queries::admin_logs::NewLog {
            admin_session_id,
            method: self.method,
            body: self.body.as_ref(),
            commit: self.commit,
            trace_id: self.trace_id,
        };
        database::queries::admin_logs::create(connection, log).await
    }

    async fn create_gated(
        &self,
        connection: &mut database::WriteConnection<'_>,
        permission: crate::admin_permissions::Permission,
    ) -> Result<(database::types::AdminLogId, GateResult), database::Error> {
        assert_eq!(
            self.method.name(),
            permission.method().name(),
            "a request is gated by the permission of its own RPC"
        );
        let gated = match &self.digest {
            None => crate::admin_permissions::Gated::NoSession,
            Some(digest) => crate::admin_permissions::gate(connection, digest, permission).await?,
        };
        let id = self.create(connection, gated.session_id()).await?;
        Ok((id, gated.into_permitted()))
    }
}

type GateResult =
    Result<crate::admin_permissions::Permitted, crate::admin_permissions::PermissionRefused>;

pub async fn open(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_>,
) -> Result<Opened, Error> {
    let prepared = Prepared::seal(cipher, &call)?;
    let created = database.write(async move |connection| {
        let admin_session_id = match &prepared.digest {
            None => None,
            Some(digest) => database::queries::admin_sessions::find_by_token(connection, digest)
                .await?
                .map(|session| session.id()),
        };
        prepared.create(connection, admin_session_id).await
    });
    let id = created.await.map_err(Error::Database)?;
    Ok(Opened { id, answered: false })
}

pub async fn open_permissioned(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_>,
    permission: crate::admin_permissions::Permission,
) -> Result<(Opened, Result<(), crate::admin_permissions::PermissionRefused>), Error> {
    let prepared = Prepared::seal(cipher, &call)?;
    let created = database.write(async move |connection| {
        let (id, permitted) = prepared.create_gated(connection, permission).await?;
        Ok((id, permitted.map(drop)))
    });
    let (id, permitted) = created.await.map_err(Error::Database)?;
    Ok((Opened { id, answered: false }, permitted))
}

pub struct Answer<T> {
    pub code: database::queries::admin_logs::Code,
    pub value: T,
}

pub async fn audited<T, Work>(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_>,
    permission: crate::admin_permissions::Permission,
    work: Work,
) -> Result<T, Error>
where
    Work: AsyncFn(
        &mut database::WriteConnection<'_>,
        Result<&crate::admin_permissions::Permitted, crate::admin_permissions::PermissionRefused>,
    ) -> Result<Answer<T>, database::Error>,
{
    let prepared = Prepared::seal(cipher, &call)?;
    let answered = database.write(async move |connection| {
        let (id, permitted) = prepared.create_gated(connection, permission).await?;
        let gated = permitted.as_ref().map_err(|refused| *refused);
        let Answer { code, value } = work(connection, gated).await?;
        database::queries::admin_logs::answer(connection, id, code).await?;
        Ok(value)
    });
    answered.await.map_err(Error::Database)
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedLog {
    pub id: database::types::AdminLogId,
    pub session: Option<database::queries::admin_logs::LoggedSession>,
    pub method: database::queries::admin_logs::StoredMethod,
    pub body: Vec<u8>,
    pub commit: Option<database::queries::admin_logs::Commit>,
    pub trace_id: Option<database::queries::admin_logs::TraceId>,
    pub at: time::OffsetDateTime,
    pub code: Option<database::queries::admin_logs::Code>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRequest {
    pub order: database::queries::admin_logs::Order,
    pub page_size: database::queries::admin_logs::PageSize,
    pub methods: Vec<database::queries::admin_logs::MethodName>,
    pub admin_public_id: Option<database::types::Uuidv7>,
    pub codes: Vec<database::queries::admin_logs::Code>,
    pub time_range: database::queries::admin_logs::TimeRange,
    pub mutations_only: bool,
}

fn is_mutation(name: &str) -> bool {
    match database::queries::admin_user_permissions::RetiredMethod::named(name) {
        Some(database::queries::admin_user_permissions::RetiredMethod::ResolvePendingMelt) => true,
        None => crate::admin_permissions::Rpc::named(name)
            .is_some_and(crate::admin_permissions::Rpc::is_mutation),
    }
}

pub fn known_methods() -> impl Iterator<Item = database::queries::admin_logs::MethodName> {
    let current = crate::admin_permissions::Rpc::ALL
        .into_iter()
        .map(|rpc| database::queries::admin_logs::MethodName::from(rpc.method()));
    let retired =
        database::queries::admin_user_permissions::RetiredMethod::ALL.into_iter().map(|method| {
            let name = method.name();
            database::queries::admin_logs::MethodName::parse(name)
                .unwrap_or_else(|error| unreachable!("{name}: {error}"))
        });
    current.chain(retired)
}

fn mutations() -> impl Iterator<Item = database::queries::admin_logs::MethodName> {
    known_methods().filter(|method| is_mutation(method.as_str()))
}

fn expand_methods(
    methods: &[database::queries::admin_logs::MethodName],
    mutations_only: bool,
) -> Option<Vec<database::queries::admin_logs::StoredMethod>> {
    if methods.is_empty() {
        return mutations_only
            .then(|| mutations().flat_map(|method| method.stored_pair()).collect());
    }
    let mut expanded = Vec::with_capacity(methods.len() * 2);
    for method in methods {
        if mutations_only && !is_mutation(method.as_str()) {
            continue;
        }
        expanded.extend(method.stored_pair());
    }
    Some(expanded)
}

struct PreparedListQuery<'a> {
    request: &'a ListRequest,
    stored_methods: Option<Vec<database::queries::admin_logs::StoredMethod>>,
}

impl<'a> PreparedListQuery<'a> {
    fn new(request: &'a ListRequest) -> Self {
        let stored_methods = expand_methods(&request.methods, request.mutations_only);
        assert_eq!(
            stored_methods.is_some(),
            !request.methods.is_empty() || request.mutations_only,
            "method and mutation filters are expanded before querying",
        );
        if request.mutations_only {
            assert!(
                stored_methods
                    .as_deref()
                    .is_some_and(|stored| stored.iter().all(|method| is_mutation(method.name()))),
                "mutations_only filters only to mutation methods",
            );
        }
        Self { request, stored_methods }
    }

    fn as_query(&self) -> database::queries::admin_logs::ListQuery<'_> {
        let ListRequest {
            order,
            page_size,
            methods: _,
            admin_public_id,
            codes,
            time_range,
            mutations_only: _,
        } = self.request;
        database::queries::admin_logs::ListQuery {
            order: *order,
            page_size: *page_size,
            methods: self.stored_methods.as_deref(),
            admin_public_id: *admin_public_id,
            codes,
            time_range: *time_range,
        }
    }
}

pub async fn list(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    cipher: &impl seal::Open,
    request: &ListRequest,
) -> Result<Result<database::Page<DecryptedLog>, seal::OpenError>, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_ADMIN_LOGS);
    let prepared = PreparedListQuery::new(request);
    let page = database::queries::admin_logs::list(connection, prepared.as_query()).await?;
    Ok(page.try_map(|row| {
        let body = match row.body {
            Some(sealed) => cipher.open::<seal::AdminLog, Vec<u8>, _>(&sealed)?,
            None => Vec::new(),
        };
        Ok(DecryptedLog {
            id: row.id,
            session: row.session,
            method: row.method,
            body,
            commit: row.commit,
            trace_id: row.trace_id,
            at: row.at,
            code: row.code,
        })
    }))
}

pub async fn list_without_bodies(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    request: &ListRequest,
) -> Result<database::Page<database::queries::admin_logs::LoggedMetadataRow>, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_ADMIN_LOGS);
    let prepared = PreparedListQuery::new(request);
    database::queries::admin_logs::list_without_bodies(connection, prepared.as_query()).await
}

#[cfg(test)]
mod tests {
    use seal::Open as _;

    fn method(name: &'static str) -> database::queries::admin_logs::Method {
        database::queries::admin_logs::Method::new(database::queries::admin_logs::SERVICE, name)
            .unwrap()
    }

    #[test]
    fn mutation_filter_intersects_the_selected_methods_for_both_services() {
        let names = ["ListAdmins", "ReconcileStuckMelt", "GetSolvency", "ResolvePendingMelt"]
            .map(|name| database::queries::admin_logs::MethodName::from(method(name)));
        let all = crate::admin_logs::expand_methods(&names, false).unwrap();
        assert_eq!(all.len(), 8);
        let mutations = crate::admin_logs::expand_methods(&names, true).unwrap();
        assert_eq!(mutations, [names[1].stored_pair(), names[3].stored_pair()].concat());
        assert_eq!(crate::admin_logs::expand_methods(&names[..1], true), Some(Vec::new()));
        let every = crate::admin_logs::expand_methods(&[], true).unwrap();
        assert!(mutations.iter().all(|method| every.contains(method)), "{every:?}");
        assert!(!every.contains(&names[0].stored_pair()[0]), "{every:?}");
        assert_eq!(crate::admin_logs::expand_methods(&[], false), None);
    }

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    async fn open(
        setup: &crate::admin_sessions::tests::Setup,
        token: Option<&crate::admin_sessions::Token>,
        body: &[u8],
    ) -> crate::admin_logs::Opened {
        let call = crate::admin_logs::Call {
            commit: Some(database::queries::admin_logs::Commit::new(COMMIT).unwrap()),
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

        let commit = COMMIT;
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
        let found = setup.identified(&signed_in.token).await;
        let ended = open(&setup, Some(&signed_in.token), b"").await;

        let no_session = matches!(found, crate::admin_sessions::IdentifyOutcome::NoSession);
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
                    commit: None,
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

    async fn list(
        database: &database::Pool,
        cipher: &seal::Cipher,
        token: &crate::admin_sessions::Token,
        request: crate::admin_logs::ListRequest,
    ) -> Result<
        Result<
            database::Page<crate::admin_logs::DecryptedLog>,
            crate::admin_permissions::PermissionRefused,
        >,
        seal::OpenError,
    > {
        let permission = crate::admin_permissions::Permission::LIST_ADMIN_LOGS;
        let listed = crate::admin_permissions::tests::run(
            database,
            token,
            permission,
            async |connection, permitted| {
                crate::admin_logs::list(connection, permitted, cipher, &request).await
            },
        );
        listed.await.unwrap().map_or_else(|refused| Ok(Err(refused)), |page| page.map(Ok))
    }

    #[tokio::test]
    async fn list_decrypts_paginates_joins_answers_and_enforces_permission() {
        let setup = crate::admin_sessions::tests::setup().await;
        let cipher = seal::testing::cipher();
        let unauthed = crate::admin_sessions::Token::generate().unwrap();
        let list_request = |after: Option<database::types::AdminLogId>, page_size| {
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Asc { after },
                page_size: database::queries::admin_logs::PageSize::new(page_size).unwrap(),
                methods: Vec::new(),
                admin_public_id: None,
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: false,
            }
        };
        let outcome =
            list(&setup.database, &cipher, &unauthed, list_request(None, 10)).await.unwrap();
        assert!(matches!(outcome, Err(crate::admin_permissions::PermissionRefused::NoSession,)));

        let token = setup.signed_in(setup.password.expose()).await.token;
        let must_change =
            list(&setup.database, &cipher, &token, list_request(None, 10)).await.unwrap();
        assert!(matches!(
            must_change,
            Err(crate::admin_permissions::PermissionRefused::MustChangePassword,)
        ));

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

        let forbidden =
            list(&setup.database, &cipher, &token, list_request(None, 10)).await.unwrap();
        assert!(matches!(
            forbidden,
            Err(crate::admin_permissions::PermissionRefused::Forbidden(
                crate::admin_permissions::Permission::LIST_ADMIN_LOGS
            ),)
        ));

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
                commit: None,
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

        let first = list(&setup.database, &cipher, &token, list_request(None, 2)).await.unwrap();
        let Ok(page_one) = first else {
            panic!("expected Listed, got {first:?}");
        };
        assert_eq!(page_one.rows().len(), 2);
        assert!(page_one.more_after().is_some());
        assert_eq!(
            page_one.rows()[0].method.to_string(),
            "/serialmint.admin.v1.AdminService/WhoAmI"
        );
        assert_eq!(page_one.rows()[0].method.name(), "WhoAmI");
        assert_eq!(page_one.rows()[0].trace_id.map(|trace| *trace.as_bytes()), Some([1; 16]));
        assert_eq!(page_one.rows()[0].body, [b'x', 0]);
        assert_eq!(page_one.rows()[0].code, Some(database::queries::admin_logs::Code::Ok));
        assert!(page_one.rows()[0].session.is_some());

        let second = list(
            &setup.database,
            &cipher,
            &token,
            list_request(page_one.more_after().map(|entry| entry.id), 2),
        )
        .await
        .unwrap();
        let Ok(page_two) = second else {
            panic!("expected Listed");
        };
        assert_eq!(page_two.rows().len(), 1);
        assert!(page_two.more_after().is_none());
        assert_eq!(page_two.rows()[0].body, [b'x', 2]);
    }

    #[tokio::test]
    async fn list_supports_reverse_pagination_and_plaintext_filters() {
        let setup = crate::admin_sessions::tests::setup().await;
        let cipher = seal::testing::cipher();
        let token = setup.signed_in(setup.password.expose()).await.token;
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
        let admin_public_id: String = setup
            .client
            .query_one("SELECT public_id::text FROM admin_users", &[])
            .await
            .unwrap()
            .get(0);
        let admin_public_id =
            database::types::Uuidv7::try_from(uuid::Uuid::try_parse(&admin_public_id).unwrap())
                .unwrap();
        let session_id: i64 =
            setup.client.query_one("SELECT id FROM admin_sessions", &[]).await.unwrap().get(0);

        let t1 = *setup.clock.lock().unwrap() + time::Duration::seconds(10);
        *setup.clock.lock().unwrap() = t1;
        let opened_read = crate::admin_logs::open(
            &setup.database,
            &cipher,
            crate::admin_logs::Call {
                commit: None,
                token: Some(&token),
                method: method("WhoAmI"),
                body: b"r1",
                trace_id: None,
            },
        )
        .await
        .unwrap();
        crate::admin_logs::answer(
            &setup.database,
            opened_read,
            database::queries::admin_logs::Code::Ok,
        )
        .await
        .unwrap();

        let t2 = t1 + time::Duration::seconds(10);
        *setup.clock.lock().unwrap() = t2;
        let opened_mut = crate::admin_logs::open(
            &setup.database,
            &cipher,
            crate::admin_logs::Call {
                commit: None,
                token: Some(&token),
                method: method("SetCronEnabled"),
                body: b"m1",
                trace_id: None,
            },
        )
        .await
        .unwrap();
        crate::admin_logs::answer(
            &setup.database,
            opened_mut,
            database::queries::admin_logs::Code::PermissionDenied,
        )
        .await
        .unwrap();

        let t3 = t2 + time::Duration::seconds(10);
        *setup.clock.lock().unwrap() = t3;
        let legacy_epoch = t3.unix_timestamp();
        setup
            .client
            .execute(
                "INSERT INTO admin_logs (admin_session_id, method, at) \
                 VALUES ($1, '/cashu_mint.admin.v1.AdminService/SetCronEnabled', \
                         to_timestamp($2::bigint))",
                &[&session_id, &legacy_epoch],
            )
            .await
            .unwrap();
        let legacy_id: i64 =
            setup.client.query_one("SELECT max(id) FROM admin_logs", &[]).await.unwrap().get(0);
        setup
            .client
            .execute(
                "INSERT INTO admin_log_answers (admin_log_id, code) VALUES ($1, 0)",
                &[&legacy_id],
            )
            .await
            .unwrap();

        let t4 = t3 + time::Duration::seconds(10);
        *setup.clock.lock().unwrap() = t4;
        let opened_anon = crate::admin_logs::open(
            &setup.database,
            &cipher,
            crate::admin_logs::Call {
                commit: None,
                token: None,
                method: method("SignIn"),
                body: b"a1",
                trace_id: None,
            },
        )
        .await
        .unwrap();
        drop(opened_anon);

        let desc_one = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: database::queries::admin_logs::PageSize::new(2).unwrap(),
                methods: Vec::new(),
                admin_public_id: None,
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: false,
            },
        )
        .await
        .unwrap();
        let Ok(desc_one) = desc_one else {
            panic!("expected Listed");
        };
        assert_eq!(desc_one.rows().len(), 2);
        assert!(desc_one.more_after().is_some());
        assert!(*desc_one.rows()[0].id > *desc_one.rows()[1].id);
        assert_eq!(desc_one.rows()[0].method.name(), "SignIn");
        assert_eq!(desc_one.rows()[1].method.name(), "SetCronEnabled");

        let desc_two = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc {
                    before: desc_one.more_after().map(|entry| entry.id),
                },
                page_size: database::queries::admin_logs::PageSize::new(2).unwrap(),
                methods: Vec::new(),
                admin_public_id: None,
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: false,
            },
        )
        .await
        .unwrap();
        let Ok(desc_two) = desc_two else {
            panic!("expected Listed");
        };
        assert_eq!(desc_two.rows().len(), 2);
        assert!(desc_two.more_after().is_none());
        assert_eq!(desc_two.rows()[0].method.name(), "SetCronEnabled");
        assert_eq!(desc_two.rows()[1].method.name(), "WhoAmI");

        let by_method = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                methods: vec![
                    database::queries::admin_logs::MethodName::parse("SetCronEnabled").unwrap(),
                ],
                admin_public_id: None,
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: false,
            },
        )
        .await
        .unwrap();
        let Ok(by_method) = by_method else {
            panic!("expected Listed");
        };
        assert_eq!(by_method.rows().len(), 2);
        assert_eq!(
            by_method.rows()[0].method.to_string(),
            "/cashu_mint.admin.v1.AdminService/SetCronEnabled",
        );
        assert_eq!(
            by_method.rows()[1].method.to_string(),
            "/serialmint.admin.v1.AdminService/SetCronEnabled",
        );

        let by_code = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                methods: Vec::new(),
                admin_public_id: Some(admin_public_id),
                codes: vec![database::queries::admin_logs::Code::PermissionDenied],
                time_range: database::queries::admin_logs::TimeRange::new(Some(t2), Some(t3))
                    .unwrap(),
                mutations_only: true,
            },
        )
        .await
        .unwrap();
        let Ok(by_code) = by_code else {
            panic!("expected Listed");
        };
        assert_eq!(by_code.rows().len(), 1);
        assert_eq!(by_code.rows()[0].body, b"m1");
        assert_eq!(
            by_code.rows()[0].code,
            Some(database::queries::admin_logs::Code::PermissionDenied)
        );

        let mutations = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                methods: Vec::new(),
                admin_public_id: None,
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: true,
            },
        )
        .await
        .unwrap();
        let Ok(mutations) = mutations else {
            panic!("expected Listed");
        };
        assert_eq!(mutations.rows().len(), 3);
        assert!(mutations.rows().iter().all(|row| row.method.name() != "WhoAmI"));

        let read_plus_mutations = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                methods: vec![database::queries::admin_logs::MethodName::parse("WhoAmI").unwrap()],
                admin_public_id: None,
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: true,
            },
        )
        .await
        .unwrap();
        let Ok(read_plus_mutations) = read_plus_mutations else {
            panic!("expected Listed");
        };
        assert_eq!(read_plus_mutations.rows(), &[]);

        let unknown_admin = database::types::Uuidv7::try_from(
            uuid::Uuid::try_parse("01900000-0000-7000-8000-000000000099").unwrap(),
        )
        .unwrap();
        let unknown = list(
            &setup.database,
            &cipher,
            &token,
            crate::admin_logs::ListRequest {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                methods: Vec::new(),
                admin_public_id: Some(unknown_admin),
                codes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
                mutations_only: false,
            },
        )
        .await
        .unwrap();
        let Ok(unknown) = unknown else {
            panic!("expected Listed");
        };
        assert_eq!(unknown.rows(), &[]);
        assert!(unknown.more_after().is_none());
    }

    async fn list_without_bodies(
        database: &database::Pool,
        token: &crate::admin_sessions::Token,
        request: crate::admin_logs::ListRequest,
    ) -> Result<
        database::Page<database::queries::admin_logs::LoggedMetadataRow>,
        crate::admin_permissions::PermissionRefused,
    > {
        let permission = crate::admin_permissions::Permission::LIST_ADMIN_LOGS;
        crate::admin_permissions::tests::run(
            database,
            token,
            permission,
            async |connection, permitted| {
                crate::admin_logs::list_without_bodies(connection, permitted, &request).await
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn list_without_bodies_enforces_permission_matches_metadata_and_skips_body_decryption() {
        let setup = crate::admin_sessions::tests::setup().await;
        let cipher = seal::testing::cipher();
        let key = |text: &str| text.parse::<seal::Key>().unwrap();
        let other_cipher = seal::Cipher::new(seal::Keys {
            sensitive: key("U1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1M="),
            regular: key("UlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlI="),
            totp: key("VFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFQ="),
            admin_log: key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
        })
        .unwrap();
        let unauthed = crate::admin_sessions::Token::generate().unwrap();
        let base_request =
            |before: Option<database::types::AdminLogId>, page_size: u32, mutations_only: bool| {
                crate::admin_logs::ListRequest {
                    order: database::queries::admin_logs::Order::Desc { before },
                    page_size: database::queries::admin_logs::PageSize::new(page_size).unwrap(),
                    methods: Vec::new(),
                    admin_public_id: None,
                    codes: Vec::new(),
                    time_range: database::queries::admin_logs::TimeRange::default(),
                    mutations_only,
                }
            };

        let no_session =
            list_without_bodies(&setup.database, &unauthed, base_request(None, 10, false)).await;
        assert!(matches!(no_session, Err(crate::admin_permissions::PermissionRefused::NoSession)));

        let token = setup.signed_in(setup.password.expose()).await.token;
        let must_change =
            list_without_bodies(&setup.database, &token, base_request(None, 10, false)).await;
        assert!(matches!(
            must_change,
            Err(crate::admin_permissions::PermissionRefused::MustChangePassword)
        ));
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

        let forbidden =
            list_without_bodies(&setup.database, &token, base_request(None, 10, false)).await;
        assert!(matches!(
            forbidden,
            Err(crate::admin_permissions::PermissionRefused::Forbidden(
                crate::admin_permissions::Permission::LIST_ADMIN_LOGS
            ))
        ));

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

        let opened_read = crate::admin_logs::open(
            &setup.database,
            &cipher,
            crate::admin_logs::Call {
                commit: Some(database::queries::admin_logs::Commit::new(COMMIT).unwrap()),
                token: Some(&token),
                method: method("WhoAmI"),
                body: b"readable",
                trace_id: database::queries::admin_logs::TraceId::new([9; 16]),
            },
        )
        .await
        .unwrap();
        crate::admin_logs::answer(
            &setup.database,
            opened_read,
            database::queries::admin_logs::Code::Ok,
        )
        .await
        .unwrap();

        let opened_empty = crate::admin_logs::open(
            &setup.database,
            &cipher,
            crate::admin_logs::Call {
                commit: None,
                token: None,
                method: method("SetCronEnabled"),
                body: b"",
                trace_id: None,
            },
        )
        .await
        .unwrap();
        drop(opened_empty);

        let full = list(&setup.database, &cipher, &token, base_request(None, 1, false))
            .await
            .unwrap()
            .unwrap();
        let meta = list_without_bodies(&setup.database, &token, base_request(None, 1, false))
            .await
            .unwrap();
        assert_eq!(meta.more_after().map(|row| row.id), full.more_after().map(|row| row.id));
        let expected: Vec<_> = full
            .into_rows()
            .into_iter()
            .map(|row| database::queries::admin_logs::LoggedMetadataRow {
                id: row.id,
                session: row.session,
                method: row.method,
                commit: row.commit,
                trace_id: row.trace_id,
                at: row.at,
                code: row.code,
            })
            .collect();
        assert_eq!(meta.rows(), expected.as_slice());

        let opened_undecryptable = crate::admin_logs::open(
            &setup.database,
            &other_cipher,
            crate::admin_logs::Call {
                commit: None,
                token: Some(&token),
                method: method("SetCronEnabled"),
                body: b"sealed with another key",
                trace_id: None,
            },
        )
        .await
        .unwrap();
        crate::admin_logs::answer(
            &setup.database,
            opened_undecryptable,
            database::queries::admin_logs::Code::Ok,
        )
        .await
        .unwrap();

        let failed_full =
            list(&setup.database, &cipher, &token, base_request(None, 10, false)).await;
        assert!(failed_full.is_err(), "list should fail on undecryptable body");

        let metadata_all =
            list_without_bodies(&setup.database, &token, base_request(None, 10, false))
                .await
                .unwrap();
        assert_eq!(metadata_all.rows().len(), 3);
        assert!(metadata_all.more_after().is_none());
        assert_eq!(metadata_all.rows()[0].method.name(), "SetCronEnabled");
        assert_eq!(metadata_all.rows()[1].method.name(), "SetCronEnabled");
        assert_eq!(metadata_all.rows()[1].code, None);
        assert_eq!(metadata_all.rows()[1].session, None);
        assert_eq!(metadata_all.rows()[2].method.name(), "WhoAmI");

        let metadata_mutations =
            list_without_bodies(&setup.database, &token, base_request(None, 10, true))
                .await
                .unwrap();
        assert_eq!(metadata_mutations.rows().len(), 2);
        assert!(metadata_mutations.rows().iter().all(|row| row.method.name() == "SetCronEnabled"));
    }

    const AUDITED: crate::admin_permissions::Permission =
        crate::admin_permissions::Permission::LIST_KEYSETS;

    async fn audited<T, Work>(
        setup: &crate::admin_sessions::tests::Setup,
        token: Option<&crate::admin_sessions::Token>,
        work: Work,
    ) -> Result<T, crate::admin_logs::Error>
    where
        Work: AsyncFn(
            &mut database::WriteConnection<'_>,
            Result<
                &crate::admin_permissions::Permitted,
                crate::admin_permissions::PermissionRefused,
            >,
        ) -> Result<crate::admin_logs::Answer<T>, database::Error>,
    {
        let call = crate::admin_logs::Call {
            commit: Some(database::queries::admin_logs::Commit::new(COMMIT).unwrap()),
            token,
            method: method("ListKeysets"),
            body: b"a body",
            trace_id: database::queries::admin_logs::TraceId::new([7; 16]),
        };
        let cipher = seal::testing::cipher();
        crate::admin_logs::audited(&setup.database, &cipher, call, AUDITED, work).await
    }

    async fn permitted_token(
        setup: &crate::admin_sessions::tests::Setup,
    ) -> crate::admin_sessions::Token {
        let token = crate::admin_permissions::tests::first(setup).await.token;
        let insert = "INSERT INTO admin_user_permissions (admin_user_id, method, granted_at)
                      SELECT id, '/serialmint.admin.v1.AdminService/ListKeysets',
                             '2020-01-01T00:00:00Z'::timestamptz FROM admin_users";
        assert_eq!(setup.client.execute(insert, &[]).await.unwrap(), 1);
        token
    }

    async fn end_its_sessions(
        connection: &mut database::WriteConnection<'_>,
        permitted: Result<
            &crate::admin_permissions::Permitted,
            crate::admin_permissions::PermissionRefused,
        >,
    ) -> Result<(), database::Error> {
        let admin_user_id = permitted.unwrap().admin().id();
        let end = database::queries::admin_sessions::End::Replaced;
        database::queries::admin_sessions::end_of(connection, admin_user_id, end).await?;
        Ok(())
    }

    #[tokio::test]
    async fn an_audited_call_commits_its_log_its_work_and_its_code_in_one_transaction() {
        let setup = crate::admin_sessions::tests::setup().await;
        let token = permitted_token(&setup).await;
        let unknown = crate::admin_sessions::Token::generate().unwrap();
        let one_write = crate::admin_sessions::tests::TransactionCounts { reads: 0, writes: 1 };

        let (worked, counts) = crate::admin_sessions::tests::count_transactions(audited(
            &setup,
            Some(&token),
            async |connection, permitted| {
                end_its_sessions(connection, permitted).await?;
                let code = database::queries::admin_logs::Code::NotFound;
                Ok(crate::admin_logs::Answer { code, value: "worked" })
            },
        ))
        .await;
        assert_eq!((worked.unwrap(), counts), ("worked", one_write));
        for token in [Some(&token), Some(&unknown), None] {
            let refused = audited(&setup, token, async |_, permitted| {
                let code = database::queries::admin_logs::Code::Unauthenticated;
                Ok(crate::admin_logs::Answer { code, value: permitted.err() })
            });
            let no_session = crate::admin_permissions::PermissionRefused::NoSession;
            assert_eq!(refused.await.unwrap(), Some(no_session));
        }

        let logs = logs(&setup).await;
        let [worked, refused @ ..] = logs.as_slice() else {
            panic!("every call is logged");
        };
        assert!(!worked.starts_with("none ") && worked.ends_with(" 5"), "{worked}");
        assert_eq!(refused.len(), 3);
        let unnamed = |log: &String| log.starts_with("none ") && log.ends_with(" 16");
        assert!(refused.iter().all(unnamed), "{refused:?}");
        assert!(!setup.sessions().await.contains(&"open".to_owned()));
    }

    #[tokio::test]
    async fn an_audited_call_whose_work_or_answer_fails_leaves_neither_its_work_nor_its_log() {
        let setup = crate::admin_sessions::tests::setup().await;
        let token = permitted_token(&setup).await;
        let sessions = setup.sessions().await;
        let ok = database::queries::admin_logs::Code::Ok;

        let failed = audited(&setup, Some(&token), async |connection, permitted| {
            end_its_sessions(connection, permitted).await?;
            let unlogged = database::types::AdminLogId::from_positive(i64::MAX).unwrap();
            database::queries::admin_logs::answer(connection, unlogged, ok).await?;
            Ok(crate::admin_logs::Answer { code: ok, value: () })
        });
        assert!(matches!(failed.await, Err(crate::admin_logs::Error::Database(_))));
        assert_eq!(logs(&setup).await, Vec::<String>::new());
        assert_eq!(setup.sessions().await, sessions);

        let refuse = "ALTER TABLE admin_log_answers
                        ADD CONSTRAINT admin_log_answers_refused CHECK (FALSE) NOT VALID";
        setup.client.batch_execute(refuse).await.unwrap();
        let unanswered = audited(&setup, Some(&token), async |connection, permitted| {
            end_its_sessions(connection, permitted).await?;
            Ok(crate::admin_logs::Answer { code: ok, value: () })
        });
        assert!(matches!(unanswered.await, Err(crate::admin_logs::Error::Database(_))));
        assert_eq!(logs(&setup).await, Vec::<String>::new());
        assert_eq!(setup.sessions().await, sessions);
    }
}
