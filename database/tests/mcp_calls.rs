#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

type Failed = Box<dyn std::error::Error>;

const ADMIN_SQL: &str = "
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
    async fn client(&self) -> Result<tokio_postgres::Client, Failed> {
        let (client, connection) =
            tokio_postgres::connect(self.test_database.url(), tokio_postgres::NoTls).await?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(client)
    }

    async fn create_token(
        &self,
        admin_id: database::types::AdminUserId,
        name: &str,
        byte: u8,
    ) -> Result<(database::types::McpTokenId, database::types::Uuidv7), Failed> {
        let name = database::queries::mcp_tokens::Name::try_from(name.to_owned())?;
        let digest = database::queries::mcp_tokens::TokenDigest::digest(
            &[byte; database::queries::mcp_tokens::TOKEN_BYTES],
        );
        let (id, public_id) = self
            .database
            .write(async move |connection| {
                let now = connection.now();
                let Ok(expiry) = database::queries::mcp_tokens::Expiry::check(
                    now.get() + time::Duration::days(1),
                    now,
                ) else {
                    unreachable!("valid expiry");
                };
                let public_id = database::queries::mcp_tokens::create(
                    connection,
                    database::queries::mcp_tokens::NewToken {
                        name: &name,
                        digest: &digest,
                        creator: admin_id,
                        expiry,
                    },
                )
                .await?;
                let Some(found) =
                    database::queries::mcp_tokens::find_unended(connection, &digest).await?
                else {
                    unreachable!("token just created");
                };
                Ok((found.id, public_id))
            })
            .await?;
        Ok((id, public_id))
    }

    async fn record_call(
        &self,
        token: database::types::McpTokenId,
        tool: &'static str,
        outcome: Option<database::queries::mcp_calls::Outcome>,
    ) -> Result<database::types::McpCallId, Failed> {
        let tool = database::queries::mcp_calls::Tool::new(tool)?;
        let sealed: seal::Ciphertext<seal::AdminLog> = seal::testing::cipher().seal(b"{}")?;
        let commit =
            database::queries::admin_logs::Commit::new("0123456789abcdef0123456789abcdef01234567")?;
        let trace_id = database::queries::admin_logs::TraceId::new([0xab; 16]).ok_or("trace_id")?;
        let id = self
            .database
            .write(async move |connection| {
                let id = database::queries::mcp_calls::create(
                    connection,
                    database::queries::mcp_calls::NewCall {
                        token,
                        tool,
                        arguments: &sealed,
                        commit: Some(commit),
                        trace_id: Some(trace_id),
                    },
                )
                .await?;
                if let Some(outcome) = outcome {
                    database::queries::mcp_calls::answer(connection, id, outcome).await?;
                }
                Ok(id)
            })
            .await?;
        Ok(id)
    }

    async fn list(
        &self,
        order: database::queries::mcp_calls::Order,
        page_size: u32,
        token_public_id: Option<database::types::Uuidv7>,
        tools: Vec<database::queries::mcp_calls::ToolName>,
        outcomes: Vec<database::queries::mcp_calls::Outcome>,
        time_range: database::queries::admin_logs::TimeRange,
    ) -> Result<database::Page<database::queries::mcp_calls::LoggedCall>, Failed> {
        let page_size = database::queries::admin_logs::PageSize::new(page_size)?;
        let page = self
            .database
            .read(async move |connection| {
                database::queries::mcp_calls::list(
                    connection,
                    database::queries::mcp_calls::ListQuery {
                        order,
                        page_size,
                        token_public_id,
                        tools: &tools,
                        outcomes: &outcomes,
                        time_range,
                    },
                )
                .await
            })
            .await?;
        Ok(page)
    }
}

#[tokio::test]
async fn list_mcp_calls_filters_orders_paginates_and_handles_time_bounds() -> Result<(), Failed> {
    let setup = setup().await?;
    let client = setup.client().await?;
    client.batch_execute(ADMIN_SQL).await?;
    let admin_public_id = database::types::Uuidv7::try_from(uuid::Uuid::try_parse(
        "01a1bb07-9a00-7e5f-8a6b-000000000001",
    )?)?;
    let admin_id = setup
        .database
        .read(async move |connection| {
            database::queries::admin_users::find_by_public_id(connection, admin_public_id).await
        })
        .await?
        .ok_or("admin user missing")?
        .id;

    let (alpha_token, alpha_public_id) = setup.create_token(admin_id, "alpha", 1).await?;
    let (beta_token, beta_public_id) = setup.create_token(admin_id, "beta", 2).await?;

    let c1 = setup
        .record_call(
            alpha_token,
            "get_solvency",
            Some(database::queries::mcp_calls::Outcome::Answered),
        )
        .await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let c2 = setup
        .record_call(
            beta_token,
            "get_controls",
            Some(database::queries::mcp_calls::Outcome::Forbidden),
        )
        .await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let c3 = setup.record_call(alpha_token, "get_solvency", None).await?;

    let all_asc = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            10,
            None,
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    let all_ids: Vec<_> = all_asc.rows().iter().map(|row| row.id).collect();
    assert_eq!(all_ids, vec![c1, c2, c3]);
    let t1 = all_asc.rows()[0].at;
    let t2 = all_asc.rows()[1].at;
    let t3 = all_asc.rows()[2].at;
    assert!(t1 < t2 && t2 < t3);

    let asc_page = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            2,
            None,
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    let asc_ids: Vec<_> = asc_page.rows().iter().map(|row| row.id).collect();
    assert_eq!(asc_ids, vec![c1, c2]);
    assert!(asc_page.more_after().is_some());

    let asc_next = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: Some(c2) },
            2,
            None,
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    let asc_next_ids: Vec<_> = asc_next.rows().iter().map(|row| row.id).collect();
    assert_eq!(asc_next_ids, vec![c3]);
    assert_eq!(asc_next.rows()[0].outcome, None);
    assert!(asc_next.more_after().is_none());

    let desc_page = setup
        .list(
            database::queries::mcp_calls::Order::Desc { before: Some(c3) },
            10,
            None,
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    let desc_ids: Vec<_> = desc_page.rows().iter().map(|row| row.id).collect();
    assert_eq!(desc_ids, vec![c2, c1]);

    let by_token = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            10,
            Some(beta_public_id),
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    assert_eq!(by_token.rows().len(), 1);
    assert_eq!(by_token.rows()[0].id, c2);
    assert_eq!(by_token.rows()[0].token_public_id, beta_public_id);
    assert_eq!(by_token.rows()[0].admin_public_id, admin_public_id);

    let by_tool = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            10,
            Some(alpha_public_id),
            vec![database::queries::mcp_calls::ToolName::parse("get_solvency")?],
            Vec::new(),
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    let by_tool_ids: Vec<_> = by_tool.rows().iter().map(|row| row.id).collect();
    assert_eq!(by_tool_ids, vec![c1, c3]);

    let by_outcome = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            10,
            None,
            Vec::new(),
            vec![database::queries::mcp_calls::Outcome::Answered],
            database::queries::admin_logs::TimeRange::default(),
        )
        .await?;
    let by_outcome_ids: Vec<_> = by_outcome.rows().iter().map(|row| row.id).collect();
    assert_eq!(by_outcome_ids, vec![c1]);

    let exact_from = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            10,
            None,
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::new(Some(t1), Some(t2)).unwrap(),
        )
        .await?;
    let exact_from_ids: Vec<_> = exact_from.rows().iter().map(|row| row.id).collect();
    assert_eq!(exact_from_ids, vec![c1, c2]);

    let sub_micro_from = setup
        .list(
            database::queries::mcp_calls::Order::Asc { after: None },
            10,
            None,
            Vec::new(),
            Vec::new(),
            database::queries::admin_logs::TimeRange::new(
                Some(t1 + time::Duration::nanoseconds(1)),
                Some(t2),
            )
            .unwrap(),
        )
        .await?;
    let sub_micro_ids: Vec<_> = sub_micro_from.rows().iter().map(|row| row.id).collect();
    assert_eq!(sub_micro_ids, vec![c2]);

    Ok(())
}
