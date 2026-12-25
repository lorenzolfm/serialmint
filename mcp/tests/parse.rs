use proptest::strategy::Strategy as _;

const MODERN: mcp::Revision = mcp::Revision::Modern(mcp::Modern::V20260728);
const LATEST_LEGACY: mcp::Revision = mcp::Revision::Legacy(mcp::Legacy::V20251125);
const OLDEST_LEGACY: mcp::Revision = mcp::Revision::Legacy(mcp::Legacy::V20250618);

#[cfg(test)]
fn once(value: &str) -> mcp::Header<'_> {
    mcp::Header::Once(value.as_bytes())
}

#[cfg(test)]
fn headers<'a>(revision: &'a str, method: &'a str) -> mcp::Headers<'a> {
    mcp::Headers {
        protocol_version: once(revision),
        method: once(method),
        name: mcp::Header::Absent,
    }
}

#[cfg(test)]
fn legacy_headers(revision: mcp::Revision) -> mcp::Headers<'static> {
    mcp::Headers {
        protocol_version: once(revision.name()),
        method: mcp::Header::Absent,
        name: mcp::Header::Absent,
    }
}

#[cfg(test)]
fn meta() -> serde_json::Value {
    serde_json::json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

#[cfg(test)]
fn request(method: &str, params: serde_json::Value) -> Vec<u8> {
    let mut body = serde_json::json!({ "jsonrpc": "2.0", "id": 7, "method": method });
    body["params"] = params;
    body.to_string().into_bytes()
}

#[cfg(test)]
fn refused(headers: &mcp::Headers<'_>, body: &[u8]) -> (mcp::Status, serde_json::Value) {
    let refusal = mcp::parse(headers, body).unwrap_err();
    let mcp::Reply { status, body, error } = refusal.reply();
    let body: serde_json::Value = serde_json::from_str(&body.unwrap()).unwrap();
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["error"]["code"], serde_json::json!(error.unwrap()));
    assert!(body.get("result").is_none(), "{body}");
    (status, body)
}

#[cfg(test)]
fn code(headers: &mcp::Headers<'_>, body: &[u8]) -> (u16, i64) {
    let (status, body) = refused(headers, body);
    (status.code(), body["error"]["code"].as_i64().unwrap())
}

#[test]
fn a_modern_request_of_each_method_is_read() {
    let body = request("server/discover", serde_json::json!({ "_meta": meta() }));
    let discover = mcp::parse(&headers("2026-07-28", "server/discover"), &body).unwrap();
    assert!(matches!(discover, mcp::Message::Discover(_)));
    assert_eq!((discover.method(), discover.revision()), (mcp::Method::Discover, MODERN));

    let body = request("tools/list", serde_json::json!({ "_meta": meta() }));
    let list = mcp::parse(&headers("2026-07-28", "tools/list"), &body).unwrap();
    assert!(matches!(list, mcp::Message::ListTools(mcp::Asking::Modern(_))));
    assert_eq!((list.method(), list.revision()), (mcp::Method::ListTools, MODERN));

    let params =
        serde_json::json!({ "_meta": meta(), "name": "a_tool", "arguments": { "one": 1.5 } });
    let body = request("tools/call", params);
    let named = mcp::Headers { name: once("a_tool"), ..headers("2026-07-28", "tools/call") };
    let call = mcp::parse(&named, &body).unwrap();
    assert_eq!((call.method(), call.revision()), (mcp::Method::CallTool, MODERN));
    let mcp::Message::CallTool(call) = call else {
        panic!("a call");
    };
    assert_eq!(call.name.as_str(), "a_tool");
    assert_eq!(call.arguments.to_json(), r#"{"one":1.5}"#);
    assert_eq!(format!("{:?}", call.arguments), "Arguments(..)");
}

#[test]
fn a_legacy_request_of_each_method_is_read() {
    for revision in [LATEST_LEGACY, OLDEST_LEGACY] {
        let headers = legacy_headers(revision);
        let ping = mcp::parse(&headers, &request("ping", serde_json::json!({}))).unwrap();
        assert!(matches!(ping, mcp::Message::Ping(_)));
        assert_eq!((ping.method(), ping.revision()), (mcp::Method::Ping, revision));
        let list = mcp::parse(&headers, &request("tools/list", serde_json::json!({}))).unwrap();
        assert!(matches!(list, mcp::Message::ListTools(mcp::Asking::Legacy(_))));
        assert_eq!(list.revision(), revision);
        let call = request("tools/call", serde_json::json!({ "name": "a_tool" }));
        let mcp::Message::CallTool(call) = mcp::parse(&headers, &call).unwrap() else {
            panic!("a call");
        };
        assert_eq!(call.arguments.to_json(), "{}");
        assert_eq!(call.asking.revision(), revision);
    }
}

#[test]
fn initialize_answers_the_revision_asked_or_the_latest_with_a_handshake() {
    let no_headers = mcp::Headers {
        protocol_version: mcp::Header::Absent,
        method: mcp::Header::Absent,
        name: mcp::Header::Absent,
    };
    for (asked, answered) in [
        ("2025-11-25", LATEST_LEGACY),
        ("2025-06-18", OLDEST_LEGACY),
        ("2025-03-26", LATEST_LEGACY),
        ("2026-07-28", LATEST_LEGACY),
        ("nothing", LATEST_LEGACY),
    ] {
        let params = serde_json::json!({
            "protocolVersion": asked,
            "capabilities": {},
            "clientInfo": { "name": "a client", "version": "1" },
        });
        let body = request("initialize", params);
        let read = mcp::parse(&no_headers, &body).unwrap();
        assert!(matches!(read, mcp::Message::Initialize(_)));
        for revision in [LATEST_LEGACY, OLDEST_LEGACY] {
            assert_eq!(mcp::parse(&legacy_headers(revision), &body), Ok(read.clone()));
        }
        assert_eq!((read.method(), read.revision()), (mcp::Method::Initialize, answered));
    }
    let whole = serde_json::json!({
        "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {},
    });
    for left_out in ["protocolVersion", "capabilities", "clientInfo"] {
        let mut params = whole.clone();
        params.as_object_mut().unwrap().remove(left_out).unwrap();
        assert_eq!(code(&no_headers, &request("initialize", params)), (200, -32602), "{left_out}");
    }
    let notified = br#"{"jsonrpc":"2.0","method":"initialize","params":{}}"#;
    assert_eq!(code(&no_headers, notified), (400, -32600));
    let modern = headers("2026-07-28", "initialize");
    let params = serde_json::json!({ "_meta": meta() });
    assert_eq!(code(&modern, &request("initialize", params)), (404, -32601));
}

#[test]
fn a_body_that_is_not_one_request_is_refused() {
    let headers = legacy_headers(LATEST_LEGACY);
    for (body, expected) in [
        ("", -32700),
        ("{", -32700),
        (r#"{"jsonrpc":"2.0","id":1,"method":"ping"} x"#, -32700),
        (r#"{"jsonrpc":"2.0","id":1,"method":"ping"}{}"#, -32700),
        (r#"{"jsonrpc":"2.0","id":1,"id":2,"method":"ping"}"#, -32700),
        (r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"a":{"b":1,"b":1}}}"#, -32700),
        (r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, -32600),
        ("[]", -32600),
        ("null", -32600),
        (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":[1],"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, -32600),
        (r#"{"id":1,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1,"result":{}}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1,"method":7}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#, -32600),
    ] {
        assert_eq!(code(&headers, body.as_bytes()), (400, expected), "{body}");
    }
    assert_eq!(code(&headers, b"\xff"), (400, -32700));
}

#[test]
fn an_id_is_bounded_and_comes_back_as_it_was_given() {
    let headers = legacy_headers(LATEST_LEGACY);
    let ask = |id: serde_json::Value| {
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": "nothing" }).to_string()
    };
    let longest = "i".repeat(mcp::ID_BYTES_MAX);
    for id in [
        serde_json::json!(i64::MIN),
        serde_json::json!(i64::MAX),
        serde_json::json!(""),
        serde_json::json!(longest),
    ] {
        let (status, body) = refused(&headers, ask(id.clone()).as_bytes());
        assert_eq!((status, &body["id"]), (mcp::Status::Ok, &id));
        assert_eq!(body["error"]["code"], -32601);
    }
    let (_, body) = refused(&headers, ask(serde_json::json!(format!("{longest}i"))).as_bytes());
    assert_eq!(body["error"]["code"], -32600);
    assert!(body.get("id").is_none(), "{body}");
    let (_, body) = refused(&headers, ask(serde_json::json!(u64::MAX)).as_bytes());
    assert_eq!(body["error"]["code"], -32600);
    assert_eq!(mcp::Id::text(longest.clone()).map(|id| id == mcp::Id::Integer(1)), Some(false));
    assert_eq!(mcp::Id::text(format!("{longest}i")), None);
}

#[test]
fn a_header_that_does_not_agree_with_the_body_is_refused() {
    let list = request("tools/list", serde_json::json!({ "_meta": meta() }));
    let good = headers("2026-07-28", "tools/list");
    mcp::parse(&good, &list).unwrap();
    let mismatched = |headers: mcp::Headers<'_>, body: &[u8], named: &str| {
        let (status, body) = refused(&headers, body);
        assert_eq!((status.code(), &body["error"]["code"]), (400, &serde_json::json!(-32020)));
        assert_eq!(body["id"], 7);
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains(named), "{named}: {message}");
    };
    for protocol_version in [
        mcp::Header::Absent,
        mcp::Header::Repeated,
        mcp::Header::Once(b"\xff"),
        once("2025-11-25"),
        once("2027-01-01"),
    ] {
        mismatched(mcp::Headers { protocol_version, ..good }, &list, "MCP-Protocol-Version");
    }
    for method in [
        mcp::Header::Absent,
        mcp::Header::Repeated,
        once("tools/call"),
        once("Tools/List"),
        once(""),
    ] {
        mismatched(mcp::Headers { method, ..good }, &list, "Mcp-Method");
    }
    let params = serde_json::json!({ "_meta": meta(), "name": "a_tool" });
    let call = request("tools/call", params);
    let good = mcp::Headers { name: once("a_tool"), ..headers("2026-07-28", "tools/call") };
    mcp::parse(&good, &call).unwrap();
    for name in [
        mcp::Header::Absent,
        mcp::Header::Repeated,
        mcp::Header::Once(b"\xff"),
        once("another"),
        once("=?base64?YW5vdGhlcg==?="),
        once("=?base64?*?="),
        once("=?base64?YV90b29s"),
    ] {
        mismatched(mcp::Headers { name, ..good }, &call, "Mcp-Name");
    }
    mcp::parse(&mcp::Headers { name: once("=?base64?YV90b29s?="), ..good }, &call).unwrap();
}

#[test]
fn a_legacy_request_is_not_held_to_the_modern_headers() {
    let headers = mcp::Headers {
        method: once("tools/call"),
        name: mcp::Header::Repeated,
        ..legacy_headers(LATEST_LEGACY)
    };
    mcp::parse(&headers, &request("ping", serde_json::json!({}))).unwrap();
}

#[test]
fn an_unknown_revision_is_refused_with_the_ones_there_are() {
    for requested in ["2025-03-26", "2024-11-05", "2027-01-01", ""] {
        let headers = headers(requested, "tools/list");
        let body = request("tools/list", serde_json::json!({}));
        let (status, body) = refused(&headers, &body);
        assert_eq!(status, mcp::Status::BadRequest);
        assert_eq!(body["error"]["code"], -32022);
        let data = serde_json::json!({
            "supported": ["2026-07-28", "2025-11-25", "2025-06-18"],
            "requested": requested,
        });
        assert_eq!(body["error"]["data"], data);
    }
    let long = format!("2 {}", "v".repeat(100));
    let (_, body) = refused(&headers(&long, "ping"), &request("ping", serde_json::json!({})));
    let requested = body["error"]["data"]["requested"].as_str().unwrap();
    assert_eq!(requested, format!("2{}", "v".repeat(mcp::REVISION_BYTES_MAX - 1)));
}

#[test]
fn an_unknown_method_is_answered_as_its_era_says() {
    for method in ["resources/list", "notifications/initialized", "", "TOOLS/LIST"] {
        let modern = headers("2026-07-28", method);
        let body = request(method, serde_json::json!({ "_meta": meta() }));
        assert_eq!(code(&modern, &body), (404, -32601), "{method}");
        let body = request(method, serde_json::json!({}));
        assert_eq!(code(&legacy_headers(OLDEST_LEGACY), &body), (200, -32601), "{method}");
    }
    let ping = request("ping", serde_json::json!({ "_meta": meta() }));
    assert_eq!(code(&headers("2026-07-28", "ping"), &ping), (404, -32601));
    for method in ["server/discover", "initialize/again"] {
        let body = request(method, serde_json::json!({}));
        assert_eq!(code(&legacy_headers(LATEST_LEGACY), &body), (200, -32601), "{method}");
    }
}

#[test]
fn a_modern_request_names_its_revision_and_capabilities_in_the_body() {
    let list = headers("2026-07-28", "tools/list");
    for meta in [
        serde_json::json!({}),
        serde_json::json!({ "_meta": {} }),
        serde_json::json!({ "_meta": [] }),
        serde_json::json!({ "_meta": { "io.modelcontextprotocol/clientCapabilities": {} } }),
        serde_json::json!({
            "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" }
        }),
        serde_json::json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": 7,
                "io.modelcontextprotocol/clientCapabilities": {},
            }
        }),
        serde_json::json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": [],
            }
        }),
    ] {
        assert_eq!(code(&list, &request("tools/list", meta.clone())), (400, -32602), "{meta}");
    }
}

#[test]
fn parameters_of_the_wrong_shape_are_refused() {
    let legacy = legacy_headers(LATEST_LEGACY);
    for params in [
        serde_json::json!({}),
        serde_json::json!({ "name": 7 }),
        serde_json::json!({ "name": "a_tool", "arguments": [] }),
        serde_json::json!({ "name": "a_tool", "arguments": null }),
    ] {
        assert_eq!(code(&legacy, &request("tools/call", params.clone())), (200, -32602));
        let mut params = params;
        params.as_object_mut().unwrap().insert("_meta".to_owned(), meta());
        let modern = mcp::Headers { name: once("a_tool"), ..headers("2026-07-28", "tools/call") };
        assert_eq!(code(&modern, &request("tools/call", params)), (400, -32602));
    }
    let body = request("tools/list", serde_json::json!({ "cursor": "one" }));
    assert_eq!(code(&legacy, &body), (200, -32602));
    let body = request("tools/list", serde_json::json!({ "_meta": meta(), "cursor": "one" }));
    assert_eq!(code(&headers("2026-07-28", "tools/list"), &body), (400, -32602));
}

#[test]
fn arguments_are_taken_up_to_their_bound() {
    let call = |bytes: usize| {
        let text = "a".repeat(bytes - r#"{"a":""}"#.len());
        let params = serde_json::json!({ "name": "a_tool", "arguments": { "a": text } });
        request("tools/call", params)
    };
    let headers = legacy_headers(LATEST_LEGACY);
    let longest = call(mcp::ARGUMENTS_BYTES_MAX);
    let Ok(mcp::Message::CallTool(read)) = mcp::parse(&headers, &longest) else {
        panic!("a call");
    };
    assert_eq!(read.arguments.to_json().len(), mcp::ARGUMENTS_BYTES_MAX);
    assert_eq!(code(&headers, &call(mcp::ARGUMENTS_BYTES_MAX + 1)), (200, -32602));
}

#[test]
fn a_request_method_with_no_id_is_refused_and_not_taken_as_a_notification() {
    for method in ["server/discover", "ping", "tools/list", "tools/call"] {
        let body = serde_json::json!({
            "jsonrpc": "2.0", "method": method, "params": { "name": "a_tool" },
        });
        let body = body.to_string().into_bytes();
        let modern = mcp::Headers { name: once("a_tool"), ..headers("2026-07-28", method) };
        let unnamed = mcp::Headers { method: mcp::Header::Absent, ..modern };
        for headers in [legacy_headers(LATEST_LEGACY), modern, unnamed] {
            assert_eq!(code(&headers, &body), (400, -32600), "{method}");
        }
    }
}

#[test]
fn a_refusal_names_the_revision_whose_rules_it_was_held_to() {
    let revision =
        |headers: &mcp::Headers<'_>, body: &[u8]| mcp::parse(headers, body).unwrap_err().revision();
    let nothing = request("nothing", serde_json::json!({ "_meta": meta() }));
    assert_eq!(revision(&headers("2026-07-28", "nothing"), &nothing), Some(MODERN));
    let call = request("tools/call", serde_json::json!({}));
    assert_eq!(revision(&legacy_headers(OLDEST_LEGACY), &call), Some(OLDEST_LEGACY));
    assert_eq!(revision(&headers("2026-07-28", "another"), &nothing), None);
    assert_eq!(revision(&headers("2027-01-01", "tools/call"), &call), None);
    assert_eq!(revision(&legacy_headers(LATEST_LEGACY), b"{}"), None);
    assert_eq!(revision(&legacy_headers(LATEST_LEGACY), b"{"), None);
}

#[test]
fn a_notification_is_taken_whatever_it_notifies_of() {
    let notified = |method: &str| {
        serde_json::json!({ "jsonrpc": "2.0", "method": method }).to_string().into_bytes()
    };
    for (method, read) in [
        ("notifications/initialized", mcp::Method::Initialized),
        ("notifications/cancelled", mcp::Method::Cancelled),
        ("notifications/of-another-kind", mcp::Method::Other),
    ] {
        let legacy = mcp::parse(&legacy_headers(LATEST_LEGACY), &notified(method)).unwrap();
        assert!(matches!(legacy, mcp::Message::Notification(_)));
        assert_eq!((legacy.method(), legacy.revision()), (read, LATEST_LEGACY));
        for header in [once(method), mcp::Header::Absent] {
            let headers = mcp::Headers { method: header, ..headers("2026-07-28", "") };
            let modern = mcp::parse(&headers, &notified(method)).unwrap();
            assert_eq!((modern.method(), modern.revision()), (read, MODERN));
        }
        for header in [once("tools/call"), mcp::Header::Repeated] {
            let headers = mcp::Headers { method: header, ..headers("2026-07-28", "") };
            assert_eq!(code(&headers, &notified(method)), (400, -32020));
        }
    }
}

#[test]
fn a_tool_name_is_logged_bounded_and_plain() {
    let name = mcp::ToolName::new(format!("a_tool-1.é\n{}", "x".repeat(100)));
    let bounded = name.bounded();
    assert!(bounded.starts_with("a_tool-1.??x"), "{bounded}");
    assert_eq!(bounded.len(), mcp::TOOL_NAME_BYTES_MAX);
}

#[cfg(test)]
fn id() -> impl proptest::strategy::Strategy<Value = mcp::Id> {
    proptest::prop_oneof![
        proptest::arbitrary::any::<i64>().prop_map(mcp::Id::Integer),
        ".{0,64}".prop_map(|text| mcp::Id::text(text).unwrap()),
    ]
}

#[cfg(test)]
fn json() -> impl proptest::strategy::Strategy<Value = serde_json::Value> {
    let leaf = proptest::prop_oneof![
        proptest::strategy::Just(serde_json::Value::Null),
        proptest::arbitrary::any::<bool>().prop_map(serde_json::Value::from),
        proptest::arbitrary::any::<i64>().prop_map(serde_json::Value::from),
        proptest::arbitrary::any::<u64>().prop_map(serde_json::Value::from),
        proptest::num::f64::NORMAL.prop_map(serde_json::Value::from),
        ".{0,16}".prop_map(serde_json::Value::from),
    ];
    leaf.prop_recursive(4, 32, 4, |inner| {
        proptest::prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(serde_json::Value::from),
            proptest::collection::btree_map(".{0,8}", inner, 0..4)
                .prop_map(|members| serde_json::Value::Object(members.into_iter().collect())),
        ]
    })
}

#[cfg(test)]
fn asking() -> impl proptest::strategy::Strategy<Value = mcp::Asking> {
    proptest::prop_oneof![
        id().prop_map(|id| mcp::Asking::Modern(mcp::Asked::new(id, mcp::Modern::V20260728))),
        (id(), legacy()).prop_map(|(id, era)| mcp::Asking::Legacy(mcp::Asked::new(id, era))),
    ]
}

#[cfg(test)]
fn legacy() -> impl proptest::strategy::Strategy<Value = mcp::Legacy> {
    proptest::prop_oneof![
        proptest::strategy::Just(mcp::Legacy::V20251125),
        proptest::strategy::Just(mcp::Legacy::V20250618),
    ]
}

#[cfg(test)]
fn message() -> impl proptest::strategy::Strategy<Value = mcp::Message> {
    let arguments = proptest::collection::btree_map(".{0,8}", json(), 0..4).prop_map(|members| {
        let members = serde_json::Value::Object(members.into_iter().collect());
        mcp::testing::arguments(members).unwrap()
    });
    let name = proptest::prop_oneof!["[a-z_]{1,16}", ".{0,16}", r"=\?base64\?[a-zA-Z]{0,8}\?="];
    proptest::prop_oneof![
        id().prop_map(|id| { mcp::Message::Discover(mcp::Asked::new(id, mcp::Modern::V20260728)) }),
        (id(), legacy())
            .prop_map(|(id, era)| mcp::Message::Initialize(mcp::Initialize::new(id, era))),
        (id(), legacy()).prop_map(|(id, era)| mcp::Message::Ping(mcp::Asked::new(id, era))),
        asking().prop_map(mcp::Message::ListTools),
        (asking(), name, arguments).prop_map(|(asking, name, arguments)| {
            let name = mcp::ToolName::new(name);
            mcp::Message::CallTool(mcp::ToolCall { asking, name, arguments })
        }),
    ]
}

proptest::proptest! {
    #[test]
    fn a_request_survives_being_written_and_parsed(message in message()) {
        let written = mcp::testing::Written::of(&message);
        proptest::prop_assert_eq!(written.parse(), Ok(message));
    }

    #[test]
    fn whatever_the_bytes_a_refusal_is_answered_with_json(
        body in proptest::collection::vec(proptest::arbitrary::any::<u8>(), 0..64),
    ) {
        let refused = mcp::parse(&legacy_headers(LATEST_LEGACY), &body);
        if let Err(refusal) = refused {
            let reply = refusal.reply();
            let read: serde_json::Value = serde_json::from_str(&reply.body.unwrap()).unwrap();
            proptest::prop_assert_eq!(&read["jsonrpc"], "2.0");
        }
    }
}

#[test]
fn a_name_a_header_cant_hold_is_written_in_base64() {
    let written = |asking: mcp::Asking, name: &str| {
        let name = mcp::ToolName::new(name.to_owned());
        let arguments = mcp::testing::arguments(serde_json::json!({})).unwrap();
        let call = mcp::ToolCall { asking, name, arguments };
        let written = mcp::testing::Written::of(&mcp::Message::CallTool(call));
        written.name.map(|name| String::from_utf8(name).unwrap())
    };
    let modern =
        || mcp::Asking::Modern(mcp::Asked::new(mcp::Id::Integer(1), mcp::Modern::V20260728));
    for (name, header) in [
        ("a_tool", "a_tool"),
        ("=?base64?", "=?base64?"),
        ("", "=?base64??="),
        ("é", "=?base64?w6k=?="),
        ("=?base64?YQ==?=", "=?base64?PT9iYXNlNjQ/WVE9PT89?="),
    ] {
        assert_eq!(written(modern(), name).as_deref(), Some(header), "{name}");
    }
    let legacy = mcp::Asked::new(mcp::Id::Integer(1), mcp::Legacy::V20251125);
    assert_eq!(written(mcp::Asking::Legacy(legacy), "a_tool"), None);
}

#[test]
fn the_sizes_are_what_a_client_was_told() {
    assert_eq!(mcp::BODY_BYTES_MAX, 65_536);
    assert_eq!(mcp::ARGUMENTS_BYTES_MAX, 32_768);
    assert_eq!(mcp::ENVELOPE_BYTES_MAX, 4_096);
    assert_eq!(mcp::ID_BYTES_MAX, 256);
    assert_eq!(mcp::TOOL_NAME_BYTES_MAX, 64);
}
