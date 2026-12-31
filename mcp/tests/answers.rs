const SERVER: mcp::Server = mcp::Server {
    name: "a server",
    version: "1.2.3",
    instructions: "how to use it",
    tools_fresh_for: std::time::Duration::from_secs(5),
};

#[cfg(test)]
fn body(reply: mcp::Reply) -> serde_json::Value {
    assert_eq!((reply.status, reply.error), (mcp::Status::Ok, None));
    serde_json::from_str(&reply.body.unwrap()).unwrap()
}

#[cfg(test)]
fn result(reply: mcp::Reply) -> serde_json::Value {
    let mut body = body(reply);
    let result = body.as_object_mut().unwrap().remove("result").unwrap();
    assert_eq!(body, serde_json::json!({ "jsonrpc": "2.0", "id": 7 }));
    result
}

#[cfg(test)]
const fn modern() -> mcp::Asked<mcp::Modern> {
    mcp::Asked::new(mcp::Id::Integer(7), mcp::Modern::V20260728)
}

#[cfg(test)]
const fn legacy() -> mcp::Asked<mcp::Legacy> {
    mcp::Asked::new(mcp::Id::Integer(7), mcp::Legacy::V20250618)
}

#[cfg(test)]
fn listed(reads_only: bool) -> mcp::Listed {
    mcp::Listed {
        name: "a_tool",
        title: "A tool",
        description: "Does a thing",
        input: serde_json::json!({ "type": "object" }),
        output: serde_json::json!({ "type": "object", "properties": {} }),
        reads_only,
    }
}

#[cfg(test)]
fn listed_json(reads_only: bool) -> serde_json::Value {
    serde_json::json!({
        "name": "a_tool",
        "title": "A tool",
        "description": "Does a thing",
        "inputSchema": { "type": "object" },
        "outputSchema": { "type": "object", "properties": {} },
        "annotations": {
            "readOnlyHint": reads_only,
            "destructiveHint": !reads_only,
            "idempotentHint": reads_only,
            "openWorldHint": false,
        },
    })
}

#[test]
fn discover_names_the_revisions_and_the_server() {
    let expected = serde_json::json!({
        "resultType": "complete",
        "supportedVersions": ["2026-07-28", "2025-11-25", "2025-06-18"],
        "capabilities": { "tools": {} },
        "instructions": "how to use it",
        "ttlMs": 5000,
        "cacheScope": "private",
        "_meta": {
            "io.modelcontextprotocol/serverInfo": { "name": "a server", "version": "1.2.3" }
        },
    });
    assert_eq!(result(modern().discovered(&SERVER)), expected);
}

#[test]
fn initialize_names_its_revision_and_the_server() {
    for (era, name) in
        [(mcp::Legacy::V20251125, "2025-11-25"), (mcp::Legacy::V20250618, "2025-06-18")]
    {
        let initialize = mcp::Initialize::new(mcp::Id::Integer(7), era);
        let expected = serde_json::json!({
            "protocolVersion": name,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "a server", "version": "1.2.3" },
            "instructions": "how to use it",
        });
        assert_eq!(result(initialize.initialized(&SERVER)), expected);
    }
}

#[test]
fn ping_is_answered_with_nothing_in_it() {
    assert_eq!(result(legacy().ponged()), serde_json::json!({}));
}

#[test]
fn tools_are_listed_in_the_shape_of_the_asking_era() {
    let tools = serde_json::json!([listed_json(true), listed_json(false)]);
    let asking = mcp::Asking::Modern(modern());
    let expected = serde_json::json!({
        "resultType": "complete",
        "tools": tools,
        "ttlMs": 5000,
        "cacheScope": "private",
        "_meta": {
            "io.modelcontextprotocol/serverInfo": { "name": "a server", "version": "1.2.3" }
        },
    });
    assert_eq!(result(asking.listed(&SERVER, vec![listed(true), listed(false)])), expected);
    let asking = mcp::Asking::Legacy(legacy());
    assert_eq!(
        result(asking.listed(&SERVER, vec![listed(true), listed(false)])),
        serde_json::json!({ "tools": tools })
    );
}

#[test]
fn a_call_is_answered_in_the_shape_of_the_asking_era() {
    let answered = serde_json::json!({ "one": 1 });
    let answered_members = serde_json::json!({
        "content": [{ "type": "text", "text": "{\"one\":1}" }],
        "structuredContent": { "one": 1 },
        "isError": false,
    });
    let erred_members = serde_json::json!({
        "content": [{ "type": "text", "text": "no such thing" }],
        "isError": true,
    });
    for (answer, members) in [
        (mcp::ToolAnswer::Answered(answered), answered_members),
        (mcp::ToolAnswer::Erred("no such thing".to_owned()), erred_members),
    ] {
        let asking = mcp::Asking::Legacy(legacy());
        assert_eq!(result(asking.called(&SERVER, answer.clone())), members);
        let mut modern_members = members;
        modern_members.as_object_mut().unwrap().extend([
            ("resultType".to_owned(), serde_json::json!("complete")),
            (
                "_meta".to_owned(),
                serde_json::json!({
                    "io.modelcontextprotocol/serverInfo": {
                        "name": "a server",
                        "version": "1.2.3",
                    }
                }),
            ),
        ]);
        let asking = mcp::Asking::Modern(modern());
        assert_eq!(result(asking.called(&SERVER, answer)), modern_members);
    }
}

#[test]
fn an_unknown_tool_and_a_failure_are_protocol_errors() {
    let name = mcp::ToolName::new("missing_tool".to_owned());
    let sanitized = mcp::ToolName::new(format!("bad\ntool {}", "a".repeat(100)));
    for (asking, unknown) in
        [(mcp::Asking::Modern(modern()), 400), (mcp::Asking::Legacy(legacy()), 200)]
    {
        for (reply, status, code, expected_message) in [
            (
                asking.unknown_tool(&name),
                unknown,
                -32602,
                "Unknown tool 'missing_tool': call tools/list to see available tools".to_owned(),
            ),
            (
                asking.unknown_tool(&sanitized),
                unknown,
                -32602,
                format!(
                    "Unknown tool '{}': call tools/list to see available tools",
                    sanitized.bounded()
                ),
            ),
            (asking.failed("failed"), 500, -32603, "failed".to_owned()),
        ] {
            assert_eq!((reply.status.code(), reply.error), (status, Some(code)));
            let body: serde_json::Value = serde_json::from_str(&reply.body.unwrap()).unwrap();
            assert_eq!(body["id"], 7);
            assert_eq!(body["error"]["code"], code);
            assert_eq!(body["error"]["message"], expected_message);
        }
    }
}

#[test]
fn a_notification_is_accepted_without_a_body() {
    let headers = mcp::Headers {
        protocol_version: mcp::Header::Once(b"2025-11-25"),
        method: mcp::Header::Absent,
        name: mcp::Header::Absent,
    };
    let notified = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let Ok(mcp::Message::Notification(notification)) = mcp::parse(&headers, notified) else {
        panic!("a notification");
    };
    let reply = notification.accepted();
    assert_eq!((reply.status.code(), reply.body, reply.error), (202, None, None));
}
