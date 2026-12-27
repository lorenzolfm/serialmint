pub const ARGUMENTS_BYTES_MAX: usize = crate::admin_logs::BODY_BYTES_MAX;

#[derive(Debug)]
pub enum Error {
    Database(database::Error),
    Seal(seal::SealError),
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "an MCP call wasn't logged: {error}"),
            Self::Seal(error) => {
                write!(formatter, "an MCP call's arguments weren't sealed for its log: {error}")
            },
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug)]
#[must_use = "a call is answered once its tool returns"]
pub struct Opened {
    id: database::types::McpCallId,
    answered: bool,
}

impl Drop for Opened {
    fn drop(&mut self) {
        if !self.answered {
            static UNANSWERED: std::sync::OnceLock<opentelemetry::metrics::Counter<u64>> =
                std::sync::OnceLock::new();
            let unanswered = UNANSWERED.get_or_init(|| {
                opentelemetry::global::meter(crate::SERVICE_NAME)
                    .u64_counter("mcp.calls.unanswered")
                    .with_description("MCP tool calls whose outcome their log doesn't hold")
                    .with_unit("{call}")
                    .build()
            });
            unanswered.add(1, &[]);
        }
    }
}

pub struct Caller<T: crate::mcp_tools::Tool> {
    permitted: crate::admin_permissions::Permitted,
    _tool: std::marker::PhantomData<fn() -> T>,
}

impl<T: crate::mcp_tools::Tool> Caller<T> {
    #[must_use]
    pub const fn permitted(&self) -> &crate::admin_permissions::Permitted {
        &self.permitted
    }
}

pub struct Call<'a, Input, Invalid> {
    pub token: &'a crate::mcp_tokens::Token,
    pub arguments: &'a [u8],
    pub input: Result<Input, Invalid>,
    pub commit: Option<database::queries::admin_logs::Commit>,
    pub trace_id: Option<database::queries::admin_logs::TraceId>,
}

#[must_use]
pub enum OpenOutcome<T: crate::mcp_tools::Tool, Input, Invalid> {
    Opened { opened: Opened, caller: Caller<T>, input: Input },
    Invalid(Invalid),
    Forbidden,
    NoToken,
}

enum Recorded<T: crate::mcp_tools::Tool> {
    Allowed(database::types::McpCallId, Caller<T>),
    Forbidden,
    NoToken,
}

pub async fn open<T: crate::mcp_tools::Tool, Input, Invalid>(
    database: &database::Pool,
    cipher: &impl seal::Seal,
    call: Call<'_, Input, Invalid>,
) -> Result<OpenOutcome<T, Input, Invalid>, Error> {
    let Call { token, arguments, input, commit, trace_id } = call;
    let valid = input.is_ok();
    assert!(
        arguments.len() <= ARGUMENTS_BYTES_MAX,
        "{}: a call's arguments are bounded",
        arguments.len()
    );
    let digest = token.digest();
    let arguments: seal::Ciphertext<database::queries::mcp_calls::ArgumentsClass> =
        cipher.seal(arguments).map_err(Error::Seal)?;
    let recorded = database.write(async move |connection| {
        let found = crate::mcp_tokens::unended_with_its_admin(connection, &digest).await?;
        let Some((token, creator)) = found else {
            return Ok(Recorded::NoToken);
        };
        let call = database::queries::mcp_calls::NewCall {
            token: token.id,
            tool: T::NAME,
            arguments: &arguments,
            commit,
            trace_id,
        };
        let id = database::queries::mcp_calls::create(connection, call).await?;
        let permitted =
            crate::admin_permissions::permitted_to(connection, creator, T::PERMISSION).await?;
        let Ok(permitted) = permitted else {
            let forbidden = database::queries::mcp_calls::Outcome::Forbidden;
            database::queries::mcp_calls::answer(connection, id, forbidden).await?;
            return Ok(Recorded::Forbidden);
        };
        if !valid {
            let invalid = database::queries::mcp_calls::Outcome::InvalidArguments;
            database::queries::mcp_calls::answer(connection, id, invalid).await?;
        }
        Ok(Recorded::Allowed(id, Caller { permitted, _tool: std::marker::PhantomData }))
    });
    Ok(match recorded.await.map_err(Error::Database)? {
        Recorded::Allowed(id, caller) => match input {
            Ok(input) => {
                OpenOutcome::Opened { opened: Opened { id, answered: false }, caller, input }
            },
            Err(invalid) => OpenOutcome::Invalid(invalid),
        },
        Recorded::Forbidden => OpenOutcome::Forbidden,
        Recorded::NoToken => OpenOutcome::NoToken,
    })
}

pub async fn answer(
    database: &database::Pool,
    mut opened: Opened,
    outcome: database::queries::mcp_calls::Outcome,
) -> Result<(), database::Error> {
    let id = opened.id;
    let answered = database.write(async move |connection| {
        database::queries::mcp_calls::answer(connection, id, outcome).await
    });
    let answered = answered.await;
    opened.answered = answered.is_ok();
    answered
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedCall {
    pub id: database::types::McpCallId,
    pub token_public_id: database::types::Uuidv7,
    pub token_name: database::queries::mcp_tokens::Name,
    pub admin_public_id: database::types::Uuidv7,
    pub tool: database::queries::mcp_calls::ToolName,
    pub arguments: Vec<u8>,
    pub commit: Option<database::queries::admin_logs::Commit>,
    pub trace_id: Option<database::queries::admin_logs::TraceId>,
    pub at: time::OffsetDateTime,
    pub outcome: Option<database::queries::mcp_calls::Outcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRequest {
    pub order: database::queries::mcp_calls::Order,
    pub page_size: database::queries::admin_logs::PageSize,
    pub token_public_id: Option<database::types::Uuidv7>,
    pub tools: Vec<database::queries::mcp_calls::ToolName>,
    pub outcomes: Vec<database::queries::mcp_calls::Outcome>,
    pub time_range: database::queries::admin_logs::TimeRange,
}

pub async fn list(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    cipher: &impl seal::Open,
    request: &ListRequest,
) -> Result<Result<database::Page<DecryptedCall>, seal::OpenError>, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_MCP_CALLS);
    let ListRequest { order, page_size, token_public_id, tools, outcomes, time_range } = request;
    let query = database::queries::mcp_calls::ListQuery {
        order: *order,
        page_size: *page_size,
        token_public_id: *token_public_id,
        tools,
        outcomes,
        time_range: *time_range,
    };
    let page = database::queries::mcp_calls::list(connection, query).await?;
    Ok(page.try_map(|row| {
        let database::queries::mcp_calls::LoggedCall {
            id,
            token_public_id,
            token_name,
            admin_public_id,
            tool,
            arguments,
            commit,
            trace_id,
            at,
            outcome,
        } = row;
        let arguments =
            cipher.open::<database::queries::mcp_calls::ArgumentsClass, Vec<u8>, _>(&arguments)?;
        Ok(DecryptedCall {
            id,
            token_public_id,
            token_name,
            admin_public_id,
            tool,
            arguments,
            commit,
            trace_id,
            at,
            outcome,
        })
    }))
}

#[cfg(test)]
mod tests {
    use seal::Open as _;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn call<'a>(
        token: &'a crate::mcp_tokens::Token,
        input: Result<u8, &'static str>,
    ) -> crate::mcp_calls::Call<'a, u8, &'static str> {
        crate::mcp_calls::Call {
            token,
            arguments: b"{\"one\":1}",
            input,
            commit: database::queries::admin_logs::Commit::new(COMMIT).ok(),
            trace_id: database::queries::admin_logs::TraceId::new([0xab; 16]),
        }
    }

    async fn open<T: crate::mcp_tools::Tool>(
        database: &database::Pool,
        call: crate::mcp_calls::Call<'_, u8, &'static str>,
    ) -> crate::mcp_calls::OpenOutcome<T, u8, &'static str> {
        crate::mcp_calls::open(database, &seal::testing::cipher(), call).await.unwrap()
    }

    async fn calls(setup: &crate::admin_sessions::tests::Setup) -> Vec<String> {
        let select = "SELECT concat_ws(' ', name, tool, coalesce(outcome::text, 'unanswered'))
                      FROM mcp_calls JOIN mcp_tokens ON mcp_tokens.id = mcp_token_id
                        LEFT JOIN mcp_call_answers ON mcp_call_id = mcp_calls.id
                      ORDER BY mcp_calls.id";
        let rows = setup.client.query(select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    #[tokio::test]
    async fn a_call_is_logged_before_it_runs_and_answered_after() {
        let setup = crate::admin_sessions::tests::setup().await;
        let token = crate::mcp_tokens::tests::token(&setup).await;

        let opened =
            open::<crate::mcp_tools::GetSolvency>(&setup.database, call(&token, Ok(7))).await;

        let crate::mcp_calls::OpenOutcome::Opened { opened, caller, input } = opened else {
            panic!("a live token whose admin may call the tool");
        };
        assert_eq!(input, 7);
        caller.permitted().assert_to(crate::admin_permissions::Permission::GET_SOLVENCY);
        assert_eq!(calls(&setup).await, ["a token get_solvency unanswered"]);
        let select = "SELECT arguments, trace_id::bytea, commit::text FROM mcp_calls";
        let row = setup.client.query_one(select, &[]).await.unwrap();
        let sealed: Vec<u8> = row.get(0);
        let cipher = seal::testing::cipher();
        let arguments: Vec<u8> =
            cipher.open::<seal::AdminLog, Vec<u8>, _>(sealed.as_slice()).unwrap();
        assert_eq!(arguments, b"{\"one\":1}");
        assert_eq!(row.get::<_, Vec<u8>>(1), [0xab; 16]);
        assert_eq!(row.get::<_, String>(2), COMMIT);

        let refused = database::queries::mcp_calls::Outcome::Refused;
        crate::mcp_calls::answer(&setup.database, opened, refused).await.unwrap();
        assert_eq!(calls(&setup).await, ["a token get_solvency refused"]);
    }

    async fn forbidden<T: crate::mcp_tools::Tool>(
        setup: &crate::admin_sessions::tests::Setup,
        token: &crate::mcp_tokens::Token,
    ) -> bool {
        let live = crate::mcp_tokens::authenticate(&setup.database, token).await.unwrap();
        let crate::mcp_tokens::AuthenticateOutcome::Live(live) = live else {
            panic!("a live token");
        };
        let opened = open::<T>(&setup.database, call(token, Ok(7))).await;
        let forbidden = matches!(opened, crate::mcp_calls::OpenOutcome::Forbidden);
        assert_eq!(live.may_call::<T>(), !forbidden, "a listed tool is one that opens");
        forbidden
    }

    #[tokio::test]
    async fn a_call_takes_its_tool_s_own_grant_and_is_logged_forbidden_without_it() {
        let setup = crate::admin_sessions::tests::setup().await;
        let token = crate::mcp_tokens::tests::token(&setup).await;

        assert!(!forbidden::<crate::mcp_tools::GetSolvency>(&setup, &token).await);
        assert!(forbidden::<crate::mcp_tools::GetControls>(&setup, &token).await);
        let invalid = open::<crate::mcp_tools::GetControls>(&setup.database, call(&token, Err("")));
        assert!(matches!(invalid.await, crate::mcp_calls::OpenOutcome::Forbidden));
        let invalid = open::<crate::mcp_tools::GetSolvency>(&setup.database, call(&token, Err("")));
        assert!(matches!(invalid.await, crate::mcp_calls::OpenOutcome::Invalid("")));

        assert_eq!(
            calls(&setup).await,
            [
                "a token get_solvency unanswered",
                "a token get_controls forbidden",
                "a token get_controls forbidden",
                "a token get_solvency invalid_arguments",
            ]
        );
    }

    #[tokio::test]
    async fn a_grant_revoked_or_expired_is_gone_from_the_next_call() {
        for ended in [
            "revoked_at = clock.now, revoked_by_admin_user_id = granted_by_admin_user_id",
            "expires_at = clock.now",
        ] {
            let setup = crate::admin_sessions::tests::setup().await;
            let token = crate::mcp_tokens::tests::token(&setup).await;
            setup.pass(std::time::Duration::from_secs(1));
            assert!(!forbidden::<crate::mcp_tools::GetSolvency>(&setup, &token).await, "{ended}");

            crate::mcp_tokens::tests::end_grants(&setup, "GetSolvency", ended).await;

            assert!(forbidden::<crate::mcp_tools::GetSolvency>(&setup, &token).await, "{ended}");
        }
    }

    #[tokio::test]
    async fn an_admin_whose_password_must_change_calls_no_tool() {
        let setup = crate::admin_sessions::tests::setup().await;
        let token = crate::mcp_tokens::tests::token(&setup).await;
        let issue = "UPDATE admin_user_passwords SET source = 'issued'";
        setup.client.batch_execute(issue).await.unwrap();
        assert!(forbidden::<crate::mcp_tools::GetSolvency>(&setup, &token).await);
    }

    #[tokio::test]
    async fn a_token_no_longer_live_logs_no_call() {
        let setup = crate::admin_sessions::tests::setup().await;
        let token = crate::mcp_tokens::tests::token(&setup).await;
        setup.pass(crate::mcp_tokens::tests::DAY);
        let opened =
            open::<crate::mcp_tools::GetSolvency>(&setup.database, call(&token, Ok(7))).await;
        assert!(matches!(opened, crate::mcp_calls::OpenOutcome::NoToken));
        assert_eq!(calls(&setup).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn calls_of_one_token_at_once_on_two_pods_are_each_logged_and_answered() {
        const ROUNDS: usize = 50;
        let setup = crate::admin_sessions::tests::setup().await;
        let token = crate::mcp_tokens::tests::token(&setup).await;
        let pods = [
            crate::admin_permissions::tests::pod(&setup),
            crate::admin_permissions::tests::pod(&setup),
        ];
        let rounds = async |database: &database::Pool| {
            for _ in 0..ROUNDS {
                let call = call(&token, Ok(7));
                let crate::mcp_calls::OpenOutcome::Opened { opened, .. } =
                    open::<crate::mcp_tools::GetSolvency>(database, call).await
                else {
                    panic!("a live token whose admin may call the tool");
                };
                let answered = database::queries::mcp_calls::Outcome::Answered;
                crate::mcp_calls::answer(database, opened, answered).await.unwrap();
            }
        };

        tokio::join!(rounds(&pods[0]), rounds(&pods[1]));

        let calls = calls(&setup).await;
        assert_eq!(calls.len(), 2 * ROUNDS);
        assert!(calls.iter().all(|call| call == "a token get_solvency answered"), "{calls:?}");
    }

    #[tokio::test]
    async fn a_call_whose_outcome_is_not_logged_is_counted() {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        opentelemetry::global::set_meter_provider(provider.clone());
        let setup = crate::admin_sessions::tests::setup().await;
        let token = crate::mcp_tokens::tests::token(&setup).await;
        for answered in [true, false, false] {
            let opened =
                open::<crate::mcp_tools::GetSolvency>(&setup.database, call(&token, Ok(7))).await;
            let crate::mcp_calls::OpenOutcome::Opened { opened, .. } = opened else {
                panic!("a live token whose admin may call the tool");
            };
            if answered {
                let outcome = database::queries::mcp_calls::Outcome::Answered;
                crate::mcp_calls::answer(&setup.database, opened, outcome).await.unwrap();
            }
        }

        provider.force_flush().unwrap();
        let finished = exporter.get_finished_metrics().unwrap();
        let unanswered: Vec<u64> = finished
            .last()
            .unwrap()
            .scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == "mcp.calls.unanswered")
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                ) = metric.data()
                else {
                    panic!("mcp.calls.unanswered is a sum of whole numbers");
                };
                sum.data_points()
                    .map(opentelemetry_sdk::metrics::data::SumDataPoint::value)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(unanswered, [2]);
    }

    async fn list_with_permission(
        setup: &crate::admin_sessions::tests::Setup,
        admin: &crate::admin_permissions::tests::Signed,
        request: &crate::mcp_calls::ListRequest,
    ) -> database::Page<crate::mcp_calls::DecryptedCall> {
        let digest = admin.token.digest();
        let cipher = seal::testing::cipher();
        let request = request.clone();
        setup
            .database
            .write(async move |connection| {
                let gated = crate::admin_permissions::gate(
                    connection,
                    &digest,
                    crate::admin_permissions::Permission::LIST_MCP_CALLS,
                )
                .await?;
                let permitted = gated.into_permitted().unwrap();
                let listed = crate::mcp_calls::list(connection, &permitted, &cipher, &request);
                Ok(listed.await?.unwrap())
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn list_decrypts_arguments_includes_unanswered_and_applies_filters_and_cursors() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first_admin = crate::mcp_tokens::tests::granted(&setup).await;
        crate::mcp_tokens::tests::grant(&setup, "GetSolvency").await;
        crate::mcp_tokens::tests::grant(&setup, "ListMcpCalls").await;
        let created_one = crate::mcp_tokens::tests::made(
            &setup,
            &first_admin,
            "a token",
            crate::mcp_tokens::tests::DAY,
        )
        .await;
        let created_two = crate::mcp_tokens::tests::made(
            &setup,
            &first_admin,
            "second token",
            crate::mcp_tokens::tests::DAY,
        )
        .await;
        let token_one = created_one.token;
        let token_two = created_two.token;

        let t0 = *setup.clock.lock().unwrap();
        let mut call_one = call(&token_one, Ok(1));
        call_one.arguments = b"{\"step\":1}";
        let crate::mcp_calls::OpenOutcome::Opened { opened: opened_one, .. } =
            open::<crate::mcp_tools::GetSolvency>(&setup.database, call_one).await
        else {
            panic!("first call opened");
        };
        crate::mcp_calls::answer(
            &setup.database,
            opened_one,
            database::queries::mcp_calls::Outcome::Answered,
        )
        .await
        .unwrap();

        setup.pass(std::time::Duration::from_secs(10));
        let t1 = *setup.clock.lock().unwrap();
        let mut call_two = call(&token_one, Ok(2));
        call_two.arguments = b"{\"step\":2}";
        let crate::mcp_calls::OpenOutcome::Opened { opened: unanswered, .. } =
            open::<crate::mcp_tools::GetSolvency>(&setup.database, call_two).await
        else {
            panic!("second call opened");
        };

        setup.pass(std::time::Duration::from_secs(10));
        let t2 = *setup.clock.lock().unwrap();
        let mut call_three = call(&token_two, Ok(3));
        call_three.arguments = b"{\"step\":3}";
        let forbidden = open::<crate::mcp_tools::GetControls>(&setup.database, call_three).await;
        assert!(matches!(forbidden, crate::mcp_calls::OpenOutcome::Forbidden));

        let all_asc = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Asc { after: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                token_public_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
            },
        )
        .await;
        assert_eq!(all_asc.rows().len(), 3);
        assert!(all_asc.more_after().is_none());
        assert_eq!(all_asc.rows()[0].arguments, b"{\"step\":1}");
        assert_eq!(
            all_asc.rows()[0].outcome,
            Some(database::queries::mcp_calls::Outcome::Answered)
        );
        assert_eq!(&*all_asc.rows()[0].token_name, "a token");
        assert_eq!(all_asc.rows()[1].arguments, b"{\"step\":2}");
        assert_eq!(all_asc.rows()[1].outcome, None);
        assert_eq!(all_asc.rows()[2].arguments, b"{\"step\":3}");
        assert_eq!(
            all_asc.rows()[2].outcome,
            Some(database::queries::mcp_calls::Outcome::Forbidden)
        );
        assert_eq!(all_asc.rows()[2].token_public_id, created_two.public_id);
        assert_eq!(all_asc.rows()[2].admin_public_id, first_admin.public_id);

        let page_size = database::queries::admin_logs::PageSize::new(2).unwrap();
        let desc_first = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Desc { before: None },
                page_size,
                token_public_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
            },
        )
        .await;
        assert_eq!(desc_first.rows().len(), 2);
        let cursor = desc_first.more_after().unwrap().id;
        assert_eq!(desc_first.rows()[0].id, all_asc.rows()[2].id);
        assert_eq!(desc_first.rows()[1].id, all_asc.rows()[1].id);
        assert_eq!(cursor, all_asc.rows()[1].id);

        let desc_second = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Desc { before: Some(cursor) },
                page_size,
                token_public_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
            },
        )
        .await;
        assert_eq!(desc_second.rows().len(), 1);
        assert!(desc_second.more_after().is_none());
        assert_eq!(desc_second.rows()[0].id, all_asc.rows()[0].id);

        let by_token = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Asc { after: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                token_public_id: Some(created_two.public_id),
                tools: Vec::new(),
                outcomes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
            },
        )
        .await;
        assert_eq!(by_token.rows().len(), 1);
        assert_eq!(by_token.rows()[0].id, all_asc.rows()[2].id);

        let by_tool = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Asc { after: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                token_public_id: None,
                tools: vec![database::queries::mcp_calls::ToolName::parse("get_controls").unwrap()],
                outcomes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::default(),
            },
        )
        .await;
        assert_eq!(by_tool.rows().len(), 1);
        assert_eq!(by_tool.rows()[0].tool.as_str(), "get_controls");

        let by_outcome = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Asc { after: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                token_public_id: None,
                tools: Vec::new(),
                outcomes: vec![database::queries::mcp_calls::Outcome::Forbidden],
                time_range: database::queries::admin_logs::TimeRange::default(),
            },
        )
        .await;
        assert_eq!(by_outcome.rows().len(), 1);
        assert_eq!(by_outcome.rows()[0].id, all_asc.rows()[2].id);

        let by_time = list_with_permission(
            &setup,
            &first_admin,
            &crate::mcp_calls::ListRequest {
                order: database::queries::mcp_calls::Order::Asc { after: None },
                page_size: database::queries::admin_logs::PageSize::DEFAULT,
                token_public_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                time_range: database::queries::admin_logs::TimeRange::new(Some(t1), Some(t2))
                    .unwrap(),
            },
        )
        .await;
        assert_eq!(by_time.rows().len(), 2);
        assert_eq!(by_time.rows()[0].id, all_asc.rows()[1].id);
        assert_eq!(by_time.rows()[1].id, all_asc.rows()[2].id);
        assert!(t0 < t1);
        crate::mcp_calls::answer(
            &setup.database,
            unanswered,
            database::queries::mcp_calls::Outcome::Answered,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn list_returns_open_error_when_arguments_fail_decryption() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first_admin = crate::mcp_tokens::tests::granted(&setup).await;
        crate::mcp_tokens::tests::grant(&setup, "GetSolvency").await;
        crate::mcp_tokens::tests::grant(&setup, "ListMcpCalls").await;
        let created = crate::mcp_tokens::tests::made(
            &setup,
            &first_admin,
            "a token",
            crate::mcp_tokens::tests::DAY,
        )
        .await;
        let key = |text: &str| text.parse::<seal::Key>().unwrap();
        let other_cipher = seal::Cipher::new(seal::Keys {
            sensitive: key("U1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1M="),
            regular: key("UlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlI="),
            totp: key("VFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFQ="),
            admin_log: key("WFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFg="),
        })
        .unwrap();
        let opened = crate::mcp_calls::open::<crate::mcp_tools::GetSolvency, _, _>(
            &setup.database,
            &other_cipher,
            call(&created.token, Ok(1)),
        )
        .await
        .unwrap();
        let crate::mcp_calls::OpenOutcome::Opened { opened, .. } = opened else {
            panic!("call opened");
        };
        crate::mcp_calls::answer(
            &setup.database,
            opened,
            database::queries::mcp_calls::Outcome::Answered,
        )
        .await
        .unwrap();

        let digest = first_admin.token.digest();
        let cipher = seal::testing::cipher();
        let request = crate::mcp_calls::ListRequest {
            order: database::queries::mcp_calls::Order::Asc { after: None },
            page_size: database::queries::admin_logs::PageSize::DEFAULT,
            token_public_id: None,
            tools: Vec::new(),
            outcomes: Vec::new(),
            time_range: database::queries::admin_logs::TimeRange::default(),
        };
        let result = setup
            .database
            .write(async move |connection| {
                let gated = crate::admin_permissions::gate(
                    connection,
                    &digest,
                    crate::admin_permissions::Permission::LIST_MCP_CALLS,
                )
                .await?;
                let permitted = gated.into_permitted().unwrap();
                crate::mcp_calls::list(connection, &permitted, &cipher, &request).await
            })
            .await
            .unwrap();
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn list_requires_list_mcp_calls_permission() {
        let setup = crate::admin_sessions::tests::setup().await;
        let _first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "other@example.com").await;
        let digest = other.token.digest();
        let gated = setup
            .database
            .write(async move |connection| {
                crate::admin_permissions::gate(
                    connection,
                    &digest,
                    crate::admin_permissions::Permission::LIST_MCP_CALLS,
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(
            gated.into_permitted().err(),
            Some(crate::admin_permissions::PermissionRefused::Forbidden(
                crate::admin_permissions::Permission::LIST_MCP_CALLS
            )),
        );
    }
}
