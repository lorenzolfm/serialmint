async fn call(
    state: &handlers::mcp::McpState,
    caller: features::mcp_calls::Caller<features::mcp_tools::GetSolvency>,
    input: handlers::mcp::tools::GetSolvencyInput,
) {
    use handlers::mcp::tools::Tool as _;
    drop(features::mcp_tools::GetSolvency::call(state, caller, input).await);
}
