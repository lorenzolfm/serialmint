fn answer(asked: &mcp::Asked<mcp::Legacy>, server: &mcp::Server) -> mcp::Reply {
    mcp::Asked::<mcp::Modern>::called(asked, server, mcp::ToolAnswer::Erred(String::new()))
}
