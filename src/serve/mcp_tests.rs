use prost::Message as _;
use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tracing_subscriber::layer::SubscriberExt as _;

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const FIRST: &str = "first@example.com";

const OTHER: &str = "other@example.com";

const LEGACY: &str = "2025-11-25";

const PING: &str = r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#;

const TOOLS: [&str; 8] = [
    "get_solvency",
    "get_activity",
    "list_pending_melts",
    "list_keysets",
    "list_crons",
    "list_dead_messages",
    "list_admin_logs",
    "get_controls",
];

struct Setup {
    served: crate::testing::Served,
    client: crate::serve::admin_tests::Client,
    first: String,
    session: String,
    public_id: String,
}

async fn setup() -> Setup {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = crate::serve::admin_tests::client(&served.admin_url).await;
    let first = crate::serve::admin_tests::changed_as(&served, &mut client, FIRST).await;
    let session = crate::serve::admin_tests::changed_as(&served, &mut client, OTHER).await;
    let public_id = crate::serve::admin_tests::who_am_i(&mut client, &session).await.unwrap();
    for email in [FIRST, OTHER] {
        crate::serve::admin_tests::grant_all(&served, email).await;
    }
    Setup { served, client, first, session, public_id }
}

fn in_seconds(seconds: i64) -> prost_types::Timestamp {
    #[expect(clippy::disallowed_methods, reason = "the server's wall clock, as an app reads it")]
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    let seconds = i64::try_from(now.as_secs()).unwrap() + seconds;
    prost_types::Timestamp { seconds, nanos: 0 }
}

fn create(name: &str) -> crate::proto::admin::CreateMcpTokenRequest {
    crate::proto::admin::CreateMcpTokenRequest {
        name: name.to_owned(),
        expires_at: Some(in_seconds(3600)),
        proof: Some(crate::serve::admin_tests::password_proof()),
    }
}

impl Setup {
    async fn create(
        &mut self,
        request: crate::proto::admin::CreateMcpTokenRequest,
    ) -> Result<crate::proto::admin::CreateMcpTokenResponse, tonic::Status> {
        let request = crate::serve::admin_tests::with_token(request, &self.session);
        self.client.create_mcp_token(request).await.map(tonic::Response::into_inner)
    }

    async fn token(&mut self, name: &str) -> String {
        self.create(create(name)).await.unwrap().token
    }

    async fn revoke(&mut self, public_id: &str) -> Result<(), tonic::Status> {
        let request =
            crate::proto::admin::RevokeMcpTokenRequest { public_id: public_id.to_owned() };
        let request = crate::serve::admin_tests::with_token(request, &self.session);
        self.client.revoke_mcp_token(request).await.map(|_| ())
    }

    async fn tokens(&mut self) -> Vec<crate::proto::admin::McpToken> {
        self.tokens_after(None).await.unwrap()
    }

    async fn tokens_after(
        &mut self,
        after: Option<&str>,
    ) -> Result<Vec<crate::proto::admin::McpToken>, tonic::Status> {
        let request = crate::proto::admin::ListMcpTokensRequest { after: after.map(str::to_owned) };
        let request = crate::serve::admin_tests::with_token(request, &self.session);
        Ok(self.client.list_mcp_tokens(request).await?.into_inner().tokens)
    }

    async fn take_away(&mut self, name: &str) {
        let request = crate::proto::admin::RevokePermissionRequest {
            public_id: self.public_id.clone(),
            method: crate::serve::admin_tests::path(name),
            proof: Some(crate::serve::admin_tests::password_proof()),
        };
        let request = crate::serve::admin_tests::with_token(request, &self.first);
        self.client.revoke_permission(request).await.unwrap();
    }

    async fn post(&self, headers: &[(&str, &str)], body: &str) -> Answer {
        self.send("POST", headers, body).await
    }

    async fn send(&self, method: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let mut request =
            format!("{method} /mcp HTTP/1.1\r\nHost: serialmint\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.extend([*name, ": ", *value, "\r\n"]);
        }
        request.extend(["Content-Length: ", &body.len().to_string(), "\r\n\r\n", body]);
        let address = self.served.mcp_address;
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        let read = stream.read_to_string(&mut response);
        tokio::time::timeout(WAIT_MAX, read).await.unwrap().unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let head = head.lines().filter(|line| !line.starts_with("date: "));
        Answer { status, head: head.map(str::to_owned).collect(), body: body.to_owned() }
    }

    async fn ask(&self, token: &str, method: &str, params: serde_json::Value) -> Answer {
        let mut body = serde_json::json!({ "jsonrpc": "2.0", "id": 7, "method": method });
        body["params"] = params;
        let bearer = format!("Bearer {token}");
        let headers = [("Authorization", bearer.as_str()), ("MCP-Protocol-Version", LEGACY)];
        self.post(&headers, &body.to_string()).await
    }

    async fn listed(&self, token: &str) -> Vec<String> {
        let answer = self.ask(token, "tools/list", serde_json::json!({})).await;
        assert_eq!(answer.status, 200, "{answer:?}");
        let tools = answer.json()["result"]["tools"].take();
        let names = tools.as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap());
        names.map(str::to_owned).collect()
    }

    async fn call(
        &self,
        token: &str,
        tool: &str,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let mut params = serde_json::json!({ "name": tool });
        params["arguments"] = arguments;
        let answer = self.ask(token, "tools/call", params).await;
        assert_eq!(answer.status, 200, "{answer:?}");
        let result = &answer.json()["result"];
        if result["isError"] == false {
            Ok(result["structuredContent"].clone())
        } else {
            assert!(result.get("structuredContent").is_none(), "{result}");
            Err(result["content"][0]["text"].as_str().unwrap().to_owned())
        }
    }

    async fn calls(&self) -> Vec<(String, Option<String>)> {
        let look = self.served.look().await.unwrap();
        let select = "SELECT tool::text, outcome::text
                      FROM mcp_calls LEFT JOIN mcp_call_answers ON mcp_call_id = mcp_calls.id
                      ORDER BY mcp_calls.id";
        let rows = look.query(select, &[]).await.unwrap();
        rows.iter().map(|row| (row.get(0), row.get(1))).collect()
    }

    async fn run(&self, statement: &str) {
        self.served.look().await.unwrap().batch_execute(statement).await.unwrap();
    }

    async fn dead_messages(&self, count: u16) {
        self.dead_messages_for(features::outbox::Address::new("a-handler"), count).await;
    }

    async fn dead_messages_for(&self, address: features::outbox::Address, count: u16) {
        let address = address.get();
        self.run(&format!(
            "INSERT INTO outbox (
               address, payload, created_at, available_at, kind, concurrency, tries_max,
               pause_first_ms, pause_max_ms, attempts, revivals, dead_at, last_error
             ) SELECT '{address}', '{{}}'::jsonb, now(), now(), 'lasting', 'concurrent', 3,
                 1000, 1000, 3, 2, now(), 'boom'
               FROM generate_series(1, {count})"
        ))
        .await;
    }
}

fn logged(tool: &str, outcome: &str) -> (String, Option<String>) {
    (tool.to_owned(), Some(outcome.to_owned()))
}

fn forbidden(method: &str) -> String {
    let path = crate::serve::admin_tests::path(method);
    format!("{}: {path}", handlers::mcp::tools::FORBIDDEN)
}

#[derive(Debug, PartialEq)]
struct Answer {
    status: u16,
    head: Vec<String>,
    body: String,
}

impl Answer {
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|error| panic!("{self:?}: {error}"))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.iter().find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
    }
}

#[tokio::test]
async fn whatever_is_wrong_with_a_token_the_answer_is_one_401() {
    let mut setup = setup().await;
    let live = setup.token("live").await;
    let expired = setup.token("expired").await;
    let revoked = setup.create(create("revoked")).await.unwrap();
    setup.revoke(&revoked.public_id).await.unwrap();
    setup
        .run(
            "UPDATE mcp_tokens SET created_at = created_at - INTERVAL '2 hours',
               expires_at = expires_at - INTERVAL '2 hours' WHERE name = 'expired'",
        )
        .await;
    let version = ("MCP-Protocol-Version", LEGACY);
    let lowercase = format!("bearer {live}");
    let bearer = format!("Bearer {live}");
    for good in [&bearer, &lowercase] {
        let answered = setup.post(&[("Authorization", good), version], PING).await;
        assert_eq!(
            (answered.status, answered.json()["result"].clone()),
            (200, serde_json::json!({}))
        );
    }

    let mut refused = vec![
        setup.post(&[version], PING).await,
        setup.post(&[("Authorization", &bearer), ("Authorization", &bearer), version], PING).await,
    ];
    for authorization in [
        "Bearer".to_owned(),
        "Bearer ".to_owned(),
        live.clone(),
        setup.session.clone(),
        format!("Bearer {}", setup.session),
        format!("Basic {live}"),
        format!("Bearer  {live}"),
        format!("Bearer {live}x"),
        format!("Bearer {}", live.strip_prefix("serialmint_mcp_").unwrap()),
        format!("Bearer serialmint_mcp_{}", "A".repeat(43)),
        format!("Bearer {expired}"),
        format!("Bearer {}", revoked.token),
    ] {
        refused.push(setup.post(&[("Authorization", &authorization), version], PING).await);
    }
    refused.push(setup.post(&[version], &"x".repeat(100)).await);
    let email = features::admins::Email::try_from(OTHER.to_owned()).unwrap();
    let pool = setup.served.database_pool();
    let indexes = blind_index::testing::indexes();
    let deactivated = features::admin_sessions::deactivate(&pool, &indexes, &email);
    let deactivated = database::within(database::Budget::of(1), deactivated).await.unwrap();
    assert!(matches!(deactivated, features::admin_sessions::DeactivateOutcome::Deactivated));
    refused.push(setup.post(&[("Authorization", &bearer), version], PING).await);

    assert_eq!(refused[0].status, 401);
    assert_eq!(refused[0].header("www-authenticate"), Some(handlers::mcp::CHALLENGE));
    assert!(handlers::mcp::UNAUTHORIZED.contains("Authorization: Bearer"));
    let message = serde_json::json!({ "message": handlers::mcp::UNAUTHORIZED });
    assert_eq!(refused[0].json(), message);
    for answer in &refused {
        assert_eq!(answer, &refused[0]);
    }
}

#[tokio::test]
async fn an_origin_another_method_or_a_body_too_large_is_refused() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    let bearer = format!("Bearer {token}");
    let token = ("Authorization", bearer.as_str());
    let version = ("MCP-Protocol-Version", LEGACY);
    assert!(handlers::mcp::ORIGIN_REFUSED.contains("Origin"));
    for origin in ["https://example.com", "null", "http://localhost"] {
        for headers in [&[token, version, ("Origin", origin)][..], &[("Origin", origin)]] {
            let refused = setup.post(headers, PING).await;
            assert_eq!(refused.status, 403, "{origin}");
            let message = serde_json::json!({ "message": handlers::mcp::ORIGIN_REFUSED });
            assert_eq!(refused.json(), message);
        }
    }
    for method in ["GET", "DELETE", "PUT"] {
        let refused = setup.send(method, &[token, version], "").await;
        assert_eq!((refused.status, refused.header("allow")), (405, Some("POST")), "{method}");
    }
    let padded = |bytes: usize| format!("{PING}{}", " ".repeat(bytes - PING.len()));
    let largest = setup.post(&[token, version], &padded(mcp::BODY_BYTES_MAX)).await;
    assert_eq!(largest.status, 200);
    let too_large = setup.post(&[token, version], &padded(mcp::BODY_BYTES_MAX + 1)).await;
    assert_eq!(too_large.status, 413, "{too_large:?}");
}

#[tokio::test]
async fn a_token_asks_60_times_a_minute_and_another_is_not_held_to_it() {
    let mut setup = setup().await;
    let busy = setup.token("busy").await;
    let other = setup.token("other").await;
    let ping = async |token: &str| setup.ask(token, "ping", serde_json::json!({})).await;
    for _ in 0..60 {
        assert_eq!(ping(&busy).await.status, 200);
    }
    let refused = ping(&busy).await;
    assert_eq!(refused.status, 429);
    let after: u64 = refused.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&after), "{after}");
    assert!(handlers::mcp::RATE_REFUSED.contains("Retry-After"));
    let message = serde_json::json!({ "message": handlers::mcp::RATE_REFUSED });
    assert_eq!(refused.json(), message);
    assert_eq!(ping(&other).await.status, 200);
}

#[tokio::test]
async fn each_tool_answers_what_its_rpc_reads_and_each_call_is_logged() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    setup.served.lightning.set_channel_balance_satoshis(21_000);
    setup.served.lightning.set_paying_account_satoshis(Some(5_000));
    setup.dead_messages(1).await;
    let switch = crate::proto::admin::SetCronEnabledRequest {
        key: "expire-quotes".to_owned(),
        switch: Some(crate::proto::admin::set_cron_enabled_request::Switch::Off(())),
    };
    let switch = crate::serve::admin_tests::with_token(switch, &setup.session);
    setup.client.set_cron_enabled(switch).await.unwrap();
    assert_eq!(setup.listed(&token).await, TOOLS);

    let mut answers = std::collections::BTreeMap::new();
    for tool in TOOLS {
        answers.insert(tool, setup.call(&token, tool, serde_json::json!({})).await.unwrap());
    }

    let solvency = &answers["get_solvency"];
    assert_eq!(solvency["reserves"]["status"], "available", "{solvency}");
    assert_eq!(solvency["reserves"]["channel_local_satoshis"], 21_000);
    assert_eq!(solvency["reserves"]["verdict"], "solvent");
    assert_eq!(solvency["total_liabilities_satoshis"], 0);
    let paying = serde_json::json!({ "status": "available", "balance_satoshis": 5_000 });
    assert_eq!(solvency["paying_account"], paying);
    assert_eq!(answers["get_activity"]["days"].as_array().unwrap().len(), 30);
    assert_eq!(answers["get_activity"]["dead_messages"], 1);
    let none = serde_json::json!({ "melts": [], "next_after": null });
    assert_eq!(answers["list_pending_melts"], none);
    let keysets = answers["list_keysets"]["keysets"].as_array().unwrap();
    assert_eq!(keysets.len(), 1);
    assert_eq!((&keysets[0]["status"], &keysets[0]["unit"]), (&"active".into(), &"sat".into()));
    let crons = answers["list_crons"]["crons"].as_array().unwrap();
    assert_eq!(crons.len(), serialmint::crons::CRONS.len() + 1, "and the one that prunes runs");
    let switched = crons.iter().find(|cron| cron["key"] == "expire-quotes").unwrap();
    assert_eq!(
        (&switched["enabled"], &switched["enabled_by_default"], &switched["latest_run"]),
        (&false.into(), &true.into(), &serde_json::Value::Null)
    );
    let public_id = serde_json::Value::from(setup.public_id.as_str());
    assert_eq!(switched["switched_by"], public_id);
    let dead = &answers["list_dead_messages"]["messages"][0];
    assert_eq!((&dead["address"], &dead["attempts"]), (&"a-handler".into(), &3.into()));
    assert_eq!((&dead["revivals"], &dead["expires_at"]), (&2.into(), &serde_json::Value::Null));
    let log = &answers["list_admin_logs"]["logs"][0];
    assert_eq!(log["method"], crate::serve::admin_tests::path("SetCronEnabled"));
    assert_eq!((&log["admin_public_id"], &log["response_code"]), (&public_id, &"OK".into()));
    let controls = &answers["get_controls"];
    assert_eq!((&controls["mint_disabled"], &controls["motd"]), (&false.into(), &().into()));
    assert_eq!(controls["mint_min_satoshis"], 1);
    let expected: Vec<_> = TOOLS.into_iter().map(|tool| logged(tool, "answered")).collect();
    assert_eq!(setup.calls().await, expected);
}

#[tokio::test]
async fn a_balance_the_node_did_not_give_is_unavailable_and_never_0() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    setup.served.lightning.set_failure("no route to the node of 0201036c");

    let solvency = setup.call(&token, "get_solvency", serde_json::json!({})).await.unwrap();

    for (name, value) in solvency["reserves"].as_object().unwrap() {
        let expected = if name == "status" { Some("unavailable") } else { None };
        assert_eq!(value, &serde_json::Value::from(expected), "{name}");
    }
    let paying = serde_json::json!({ "status": "unavailable", "balance_satoshis": null });
    assert_eq!(solvency["paying_account"], paying);
    assert!(!solvency.to_string().contains("0201036c"), "{solvency}");
}

#[tokio::test]
async fn a_verdict_says_whether_the_reserves_cover_what_the_mint_owes() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    setup
        .run(
            "INSERT INTO mint_quotes (
               quote_sha256, unit, amount, created_at, expires_at, updated_at, request,
               payment_hash, amount_paid, amount_issued, paid_at
             ) VALUES (
               pg_catalog.sha256('a quote'::bytea), 'sat', 1000, now(),
               now() + INTERVAL '1 hour', now(), 'lnbcrt10u1test',
               pg_catalog.sha256('a hash'::bytea), 1000, 0, now()
             )",
        )
        .await;
    for (channel_local_satoshis, channel_limbo_satoshis, verdict, deficit, uncovered) in [
        (1_000, 0, "solvent", 0, 0),
        (900, 100, "limbo_covered", 100, 0),
        (900, 40, "insolvent", 100, 60),
    ] {
        setup.served.lightning.set_reserve_balances(features::solvency::LndBalances {
            channel_local_satoshis,
            channel_pending_open_satoshis: None,
            channel_limbo_satoshis,
            ..features::solvency::LndBalances::default()
        });
        let answer = setup.call(&token, "get_solvency", serde_json::json!({})).await.unwrap();
        assert_eq!(answer["paid_unminted_satoshis"], 1_000);
        assert_eq!(answer["total_liabilities_satoshis"], 1_000);
        let reserves = &answer["reserves"];
        assert_eq!(reserves["verdict"], verdict);
        assert_eq!(reserves["total_reserves_satoshis"], channel_local_satoshis);
        assert_eq!(reserves["deficit_satoshis"], deficit);
        assert_eq!(reserves["uncovered_deficit_satoshis"], uncovered);
        assert_eq!(reserves["channel_pending_open_satoshis"], serde_json::Value::Null);
        assert_eq!(reserves["onchain_confirmed_satoshis"], 0, "a known 0 is 0");
    }
}

#[tokio::test]
async fn no_more_than_two_solvency_reads_ask_the_node_at_once() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    let solvency = async || setup.call(&token, "get_solvency", serde_json::json!({})).await;
    let held = setup.served.lightning.hold_reserve_balances().await;
    let meanwhile = async {
        let asked = tokio::time::timeout(WAIT_MAX, async {
            while setup.served.lightning.reserve_balance_calls() < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        });
        asked.await.unwrap();
        let refused = solvency().await;
        let controls = setup.call(&token, "get_controls", serde_json::json!({})).await;
        drop(held);
        (refused, controls)
    };
    let (first, second, (refused, controls)) = tokio::join!(solvency(), solvency(), meanwhile);

    assert_eq!(refused, Err(handlers::mcp::tools::SOLVENCY_BUSY.to_owned()));
    assert!(first.is_ok() && second.is_ok() && controls.is_ok(), "{first:?} {second:?}");
    assert!(solvency().await.is_ok());
    let calls = setup.calls().await;
    let refusals = calls.iter().filter(|call| **call == logged("get_solvency", "refused"));
    assert_eq!((calls.len(), refusals.count()), (5, 1), "{calls:?}");
}

#[tokio::test]
async fn a_permission_taken_from_the_admin_takes_its_tool_from_the_next_request() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    let none = || serde_json::json!({});
    assert!(setup.call(&token, "get_solvency", none()).await.is_ok());

    setup.take_away("GetSolvency").await;

    let refused = setup.call(&token, "get_solvency", none()).await;
    assert_eq!(refused, Err(forbidden("GetSolvency")));
    let invalid = setup.call(&token, "get_solvency", serde_json::json!({ "a": 1 })).await;
    assert_eq!(invalid, Err(forbidden("GetSolvency")));
    assert_eq!(setup.served.lightning.reserve_balance_calls(), 1, "the node was asked");
    assert_eq!(setup.listed(&token).await, TOOLS[1..]);
    assert!(setup.call(&token, "get_activity", none()).await.is_ok());
    let public_id = setup.public_id.clone();
    let (client, first) = (&mut setup.client, &setup.first);
    crate::serve::admin_tests::grant(client, first, &public_id, "GetSolvency").await.unwrap();
    assert_eq!(setup.listed(&token).await, TOOLS);
    assert!(setup.call(&token, "get_solvency", none()).await.is_ok());
    let expected = [
        logged("get_solvency", "answered"),
        logged("get_solvency", "forbidden"),
        logged("get_solvency", "forbidden"),
        logged("get_activity", "answered"),
        logged("get_solvency", "answered"),
    ];
    assert_eq!(setup.calls().await, expected);
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error_and_writes_no_log() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    for name in ["set_controls", "Get_controls", "list_admins", "", &"a".repeat(1000)] {
        let answer = setup.ask(&token, "tools/call", serde_json::json!({ "name": name })).await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.json()["error"]["code"], -32602);
        assert_eq!(answer.json()["id"], 7);
    }
    assert_eq!(setup.calls().await, []);
}

#[tokio::test]
async fn an_argument_a_tool_does_not_take_is_named_and_logged() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    for (tool, arguments, expected) in [
        ("list_admin_logs", serde_json::json!({ "page_size": 101 }), "page_size is not"),
        ("list_admin_logs", serde_json::json!({ "mutations_only": 1 }), "mutations_only is not"),
        ("list_dead_messages", serde_json::json!({ "after": 0 }), "after is not"),
        ("list_dead_messages", serde_json::json!({ "address": "Not_Valid" }), "address is not"),
        ("list_pending_melts", serde_json::json!({ "after": "x" }), "after is not"),
    ] {
        let refused = setup.call(&token, tool, arguments).await.unwrap_err();
        assert!(refused.starts_with(&format!("invalid arguments: {expected}")), "{refused}");
    }
    let calls = setup.calls().await;
    assert_eq!(calls.len(), 5);
    assert!(calls.iter().all(|(_, outcome)| outcome.as_deref() == Some("invalid_arguments")));
}

async fn pages(
    setup: &Setup,
    token: &str,
    tool: &str,
    [rows, next, cursor]: [&str; 3],
) -> Vec<i64> {
    let mut ids = Vec::new();
    let mut arguments = serde_json::json!({});
    if tool == "list_admin_logs" {
        arguments["page_size"] = 2.into();
    }
    loop {
        let page = setup.call(token, tool, arguments.clone()).await.unwrap();
        let of = |row: &serde_json::Value| row["id"].as_str().unwrap().parse::<i64>().unwrap();
        ids.extend(page[rows].as_array().unwrap().iter().map(of));
        if page[next].is_null() {
            return ids;
        }
        arguments[cursor] = page[next].clone();
    }
}

#[tokio::test]
async fn a_page_leads_to_the_next_until_the_last() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    setup.dead_messages(201).await;
    setup
        .run(
            "INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash, created_at,
               expires_at, pending_at, pay_message_id, state_version
             ) SELECT sha256(convert_to('quote ' || number, 'UTF8')), 'sat', 100, 10,
                 'lnbcrt100n1test', sha256(convert_to('hash ' || number, 'UTF8')), now(),
                 now() + INTERVAL '1 hour', now(), number, 1
               FROM generate_series(1, 101) AS number",
        )
        .await;
    let look = setup.served.look().await.unwrap();
    let of = async |select: &str| -> Vec<i64> {
        look.query(select, &[]).await.unwrap().iter().map(|row| row.get(0)).collect()
    };

    let dead = ["messages", "next_after", "after"];
    let dead = pages(&setup, &token, "list_dead_messages", dead).await;
    assert_eq!(dead.len(), 201);
    assert_eq!(dead, of("SELECT id FROM outbox ORDER BY id").await);
    let melts = pages(&setup, &token, "list_pending_melts", ["melts", "next_after", "after"]).await;
    assert_eq!(melts.len(), 101);
    assert_eq!(melts, of("SELECT id FROM melt_quotes ORDER BY pending_at, id").await);
    let logs = pages(&setup, &token, "list_admin_logs", ["logs", "next_before", "before"]).await;
    assert!(logs.len() > 4, "{logs:?}");
    assert_eq!(logs, of("SELECT id FROM admin_logs ORDER BY id DESC").await);
}

#[tokio::test]
async fn dead_messages_can_be_filtered_by_address_and_unknown_addresses_are_invalid() {
    const PAGES_MAX: usize = 10;

    let mut setup = setup().await;
    let token = setup.token("a token").await;
    let listed = setup.ask(&token, "tools/list", serde_json::json!({})).await;
    assert_eq!(listed.status, 200, "{listed:?}");
    let listed_tools = listed.json()["result"]["tools"].take();
    let dead_tool = listed_tools
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "list_dead_messages")
        .unwrap();
    assert_eq!(
        dead_tool["inputSchema"]["properties"]["address"]["enum"],
        serde_json::json!(["mint-invoice-requested", "melt-pay-requested"])
    );

    setup.dead_messages_for(features::outbox::Address::new("melt-pay-requested"), 105).await;
    setup.dead_messages_for(features::outbox::Address::new("mint-invoice-requested"), 5).await;
    let look = setup.served.look().await.unwrap();
    let of = async |select: &str| -> Vec<i64> {
        look.query(select, &[]).await.unwrap().iter().map(|row| row.get(0)).collect()
    };

    let mut filtered_ids = Vec::new();
    let mut arguments = serde_json::json!({ "address": "melt-pay-requested" });
    let mut page_count = 0;
    for _ in 0..PAGES_MAX {
        page_count += 1;
        let page = setup.call(&token, "list_dead_messages", arguments.clone()).await.unwrap();
        let messages = page["messages"].as_array().unwrap();
        for message in messages {
            assert_eq!(message["address"], "melt-pay-requested");
            filtered_ids.push(message["id"].as_str().unwrap().parse::<i64>().unwrap());
        }
        if page["next_after"].is_null() {
            break;
        }
        arguments["after"] = page["next_after"].clone();
    }
    assert_eq!(page_count, 2);
    assert_eq!(filtered_ids.len(), 105);
    assert_eq!(
        filtered_ids,
        of("SELECT id FROM outbox WHERE address = 'melt-pay-requested' ORDER BY id").await
    );

    let mint_page = setup
        .call(
            &token,
            "list_dead_messages",
            serde_json::json!({ "address": "mint-invoice-requested" }),
        )
        .await
        .unwrap();
    let mint_messages = mint_page["messages"].as_array().unwrap();
    assert_eq!(mint_messages.len(), 5);
    assert!(mint_page["next_after"].is_null());
    assert!(mint_messages.iter().all(|message| message["address"] == "mint-invoice-requested"));

    let unfiltered =
        pages(&setup, &token, "list_dead_messages", ["messages", "next_after", "after"]).await;
    assert_eq!(unfiltered.len(), 110);
    assert_eq!(unfiltered, of("SELECT id FROM outbox ORDER BY id").await);

    for bad in ["unknown-handler", "-", "melt--pay"] {
        let refused = setup
            .call(&token, "list_dead_messages", serde_json::json!({ "address": bad }))
            .await
            .unwrap_err();
        assert!(
            refused.starts_with("invalid arguments: address is not a handled outbox address"),
            "{bad}: {refused}"
        );
        assert!(refused.contains("mint-invoice-requested"), "{bad}: {refused}");
        assert!(refused.contains("melt-pay-requested"), "{bad}: {refused}");
        assert_eq!(
            setup.calls().await.last(),
            Some(&logged("list_dead_messages", "invalid_arguments")),
            "{bad}"
        );
    }

    setup.take_away("ListDeadMessages").await;
    let denied = setup
        .call(&token, "list_dead_messages", serde_json::json!({ "address": "unknown-handler" }))
        .await
        .unwrap_err();
    assert_eq!(denied, forbidden("ListDeadMessages"));
    assert!(!denied.contains("mint-invoice-requested"), "{denied}");
    assert_eq!(setup.calls().await.last(), Some(&logged("list_dead_messages", "forbidden")));
}

#[tokio::test]
async fn the_admin_logs_can_be_narrowed_to_the_calls_that_change_something() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    assert_eq!(setup.tokens().await.len(), 1);
    let reads = crate::serve::admin_tests::path("ListMcpTokens");
    let creates = crate::serve::admin_tests::path("CreateMcpToken");

    for (arguments, reads_too) in [
        (serde_json::json!({}), true),
        (serde_json::json!({ "mutations_only": false }), true),
        (serde_json::json!({ "mutations_only": true }), false),
    ] {
        let page = setup.call(&token, "list_admin_logs", arguments).await.unwrap();
        let logs = page["logs"].as_array().unwrap();
        let held = |method: &str| logs.iter().any(|log| log["method"] == method);
        assert!(held(&creates), "{page}");
        assert_eq!(held(&reads), reads_too, "{page}");
    }
}

#[tokio::test]
async fn a_call_whose_log_cant_be_written_is_refused_and_its_tool_never_runs() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    setup.run("ALTER TABLE mcp_calls ADD CONSTRAINT refused CHECK (FALSE) NOT VALID").await;

    let params = serde_json::json!({ "name": "get_solvency" });
    let refused = setup.ask(&token, "tools/call", params).await;

    assert_eq!((refused.status, &refused.json()["error"]["code"]), (500, &(-32603).into()));
    assert_eq!(refused.json()["error"]["message"], "internal error");
    assert_eq!(setup.served.lightning.reserve_balance_calls(), 0);
}

#[tokio::test]
async fn an_outcome_that_cant_be_logged_leaves_the_answer_as_it_was() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    let refuse = "ALTER TABLE mcp_call_answers ADD CONSTRAINT refused CHECK (FALSE) NOT VALID";
    setup.run(refuse).await;

    let page = setup.call(&token, "list_dead_messages", serde_json::json!({})).await.unwrap();

    assert_eq!(page, serde_json::json!({ "messages": [], "next_after": null }));
    assert_eq!(setup.calls().await, [("list_dead_messages".to_owned(), None)]);
}

#[tokio::test]
async fn a_tool_that_fails_says_so_without_why_and_is_logged_failed() {
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    setup.run("ALTER TABLE keysets RENAME COLUMN derivation_index TO another").await;

    let failed = setup.call(&token, "list_keysets", serde_json::json!({})).await;

    assert_eq!(failed, Err("internal error".to_owned()));
    assert_eq!(setup.calls().await, [logged("list_keysets", "failed")]);
}

struct HttpRequests(tokio::sync::mpsc::Sender<Option<u64>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for HttpRequests {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() != "telemetry::requests" {
            return;
        }
        let mut fields = HttpRequestFields::default();
        event.record(&mut fields);
        if fields.http {
            match self.0.try_send(fields.status) {
                Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {},
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                    panic!("more HTTP requests logged than expected");
                },
            }
        }
    }
}

#[derive(Default)]
struct HttpRequestFields {
    http: bool,
    status: Option<u64>,
}

impl tracing::field::Visit for HttpRequestFields {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "status" {
            self.status = Some(value);
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" && format!("{value:?}") == "HTTP request" {
            self.http = true;
        }
    }
}

async fn waiting_on_answer_lock(client: &tokio_postgres::Client) -> bool {
    let query = "SELECT EXISTS (
                     SELECT 1
                     FROM pg_locks
                     JOIN pg_stat_activity ON pg_stat_activity.pid = pg_locks.pid
                     WHERE pg_locks.locktype = 'relation'
                       AND pg_locks.relation = 'mcp_call_answers'::regclass
                       AND NOT pg_locks.granted
                       AND pg_stat_activity.datname = current_database()
                       AND pg_stat_activity.application_name = 'test'
                 )";
    client.query_one(query, &[]).await.unwrap().get(0)
}

#[tokio::test]
async fn a_call_whose_client_gives_up_is_still_answered_in_its_log() {
    let (http_sent, mut http_received) = tokio::sync::mpsc::channel(4);
    let subscriber = tracing_subscriber::registry().with(HttpRequests(http_sent));
    let subscriber = tracing::subscriber::set_default(subscriber);
    let mut setup = setup().await;
    let token = setup.token("a token").await;
    let holder = setup.served.look().await.unwrap();
    let observer = setup.served.look().await.unwrap();
    holder
        .batch_execute("BEGIN; LOCK TABLE mcp_call_answers IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let mut call = Box::pin(setup.call(&token, "get_controls", serde_json::json!({})));
    let waiting = tokio::time::timeout(WAIT_MAX, async {
        while !waiting_on_answer_lock(&observer).await {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        biased;
        answer = &mut call => panic!("answered before its outcome was logged: {answer:?}"),
        waited = waiting => waited.expect("the MCP call blocked on mcp_call_answers"),
    }
    drop(call);
    let status = tokio::time::timeout(WAIT_MAX, http_received.recv())
        .await
        .expect("the server observed the client give up")
        .expect("the HTTP request logger stays open");
    assert_eq!(status, None, "answered before its outcome was logged");
    drop(subscriber);
    holder.batch_execute("COMMIT").await.unwrap();

    let answered = tokio::time::timeout(WAIT_MAX, async {
        while setup.calls().await != [logged("get_controls", "answered")] {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    answered.await.unwrap();
}

#[tokio::test]
async fn an_admin_lists_its_tokens_in_each_state_and_never_the_token_again() {
    let mut setup = setup().await;
    let active = setup.create(create("active")).await.unwrap();
    let revoked = setup.create(create("revoked")).await.unwrap();
    setup.revoke(&revoked.public_id).await.unwrap();

    let listed = setup.tokens().await;

    let ids: Vec<_> = listed.iter().map(|token| token.public_id.as_str()).collect();
    assert_eq!(ids, [&active.public_id, &revoked.public_id]);
    let rest = setup.tokens_after(Some(&active.public_id)).await.unwrap();
    let rest: Vec<_> = rest.iter().map(|token| token.public_id.as_str()).collect();
    assert_eq!(rest, ids[1..]);
    assert_eq!(listed[0].created_by, setup.public_id);
    assert!(matches!(listed[0].state, Some(crate::proto::admin::mcp_token::State::Active(()))));
    let Some(crate::proto::admin::mcp_token::State::Revoked(revocation)) = &listed[1].state else {
        panic!("the second one is revoked");
    };
    assert_eq!(revocation.by, setup.public_id);
    for made in [active, revoked] {
        let secret = made.token.strip_prefix("serialmint_mcp_").unwrap().as_bytes();
        for token in &listed {
            let token = token.encode_to_vec();
            assert!(!token.windows(secret.len()).any(|window| window == secret));
        }
    }
}

#[tokio::test]
async fn a_token_request_that_is_wrong_says_how() {
    let mut setup = setup().await;
    setup.token("taken").await;
    let taken = setup.create(create("taken")).await;
    let name_taken = handlers::grpc::admin::MCP_TOKEN_NAME_TAKEN;
    let already = tonic::Code::AlreadyExists;
    crate::serve::admin_tests::assert_status(taken, already, name_taken, &[]);
    let expiring =
        |expires_at| crate::proto::admin::CreateMcpTokenRequest { expires_at, ..create("a name") };
    for (request, expected) in [
        (create(""), "name: "),
        (create("a/b"), "name: "),
        (expiring(None), "expires_at: "),
        (expiring(Some(in_seconds(-1))), "expires_at: "),
        (expiring(Some(in_seconds(31 * 24 * 3600))), "expires_at: "),
    ] {
        let Err(refused) = setup.create(request).await else {
            panic!("{expected}: created");
        };
        assert_eq!(refused.code(), tonic::Code::InvalidArgument, "{refused:?}");
        assert!(refused.message().starts_with(expected), "{refused:?}");
    }
    let unproved = crate::proto::admin::CreateMcpTokenRequest { proof: None, ..create("a name") };
    let unproved = setup.create(unproved).await.map(|_| ()).unwrap_err();
    assert_eq!(unproved.code(), tonic::Code::InvalidArgument, "{unproved:?}");
    let unlisted = setup.tokens_after(Some("not an id")).await.map(drop).unwrap_err();
    assert_eq!(unlisted.code(), tonic::Code::InvalidArgument, "{unlisted:?}");
    assert!(unlisted.message().starts_with("after "), "{unlisted:?}");
    let id = setup.tokens().await.remove(0).public_id;
    setup.revoke(&id).await.unwrap();
    let again = setup.revoke(&id).await.unwrap_err();
    assert_eq!(
        (again.code(), again.message()),
        (tonic::Code::FailedPrecondition, handlers::grpc::admin::MCP_TOKEN_REVOKED)
    );
    let unknown = setup.revoke("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b").await.unwrap_err();
    assert_eq!(
        (unknown.code(), unknown.message()),
        (tonic::Code::NotFound, handlers::grpc::admin::NO_MCP_TOKEN)
    );
}

#[tokio::test]
async fn a_token_s_creation_is_logged_without_its_proof_or_the_token() {
    let mut setup = setup().await;
    let request = create("a token");
    let made = setup.create(request.clone()).await.unwrap();

    let bodies = crate::serve::admin_tests::bodies(&setup.served).await;

    let creations: Vec<_> =
        bodies.iter().filter(|(method, _)| method.ends_with("/CreateMcpToken")).collect();
    assert_eq!(creations.len(), 1);
    let logged = crate::proto::admin::CreateMcpTokenRequest::decode(&*creations[0].1).unwrap();
    assert_eq!((logged.name, logged.expires_at), (request.name, request.expires_at));
    let by = logged.proof.unwrap().by.unwrap();
    let crate::proto::admin::step_up_proof::By::Password(by) = by else {
        panic!("a password was given");
    };
    assert_eq!(by.password, "");
    let secret = made.token.strip_prefix("serialmint_mcp_").unwrap();
    for (method, body) in &bodies {
        let found = body.windows(secret.len()).any(|window| window == secret.as_bytes());
        assert!(!found, "{method}");
    }
}
