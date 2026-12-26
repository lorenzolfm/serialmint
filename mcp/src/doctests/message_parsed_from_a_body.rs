let headers = mcp::Headers {
    protocol_version: mcp::Header::Once(b"2025-11-25"),
    method: mcp::Header::Absent,
    name: mcp::Header::Absent,
};
let message = mcp::parse(&headers, br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
assert!(matches!(message, Ok(mcp::Message::Ping(_))));
