let asked = mcp::Asked::new(mcp::Id::Integer(1), mcp::Legacy::V20251125);
let reply = asked.called(mcp::ToolAnswer::Erred("no such row".to_owned()));
assert!(!reply.body.unwrap().contains("resultType"));
