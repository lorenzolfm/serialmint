fn caller(
    permitted: features::admin_permissions::Permitted,
) -> features::mcp_calls::Caller<features::mcp_tools::GetSolvency> {
    features::mcp_calls::Caller { permitted, _tool: std::marker::PhantomData }
}
