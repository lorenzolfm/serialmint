ALTER DOMAIN admin_permission_method
  DROP CONSTRAINT admin_permission_method_of_a_permissioned_rpc;

ALTER DOMAIN admin_permission_method
  ADD CONSTRAINT admin_permission_method_of_a_permissioned_rpc CHECK (VALUE IN (
    '/cashu_mint.admin.v1.AdminService/GrantPermission',
    '/cashu_mint.admin.v1.AdminService/RevokePermission',
    '/cashu_mint.admin.v1.AdminService/ListPermissions',
    '/cashu_mint.admin.v1.AdminService/SetCronEnabled',
    '/cashu_mint.admin.v1.AdminService/ListCrons',
    '/cashu_mint.admin.v1.AdminService/RotateKeyset',
    '/cashu_mint.admin.v1.AdminService/ListPendingMelts',
    '/cashu_mint.admin.v1.AdminService/ReconcileStuckMelt',
    '/cashu_mint.admin.v1.AdminService/ListDeadMessages',
    '/cashu_mint.admin.v1.AdminService/ReviveMessage',
    '/cashu_mint.admin.v1.AdminService/DismissMessage',
    '/cashu_mint.admin.v1.AdminService/ListKeysets',
    '/cashu_mint.admin.v1.AdminService/ListAdminLogs',
    '/cashu_mint.admin.v1.AdminService/ListAdmins',
    '/cashu_mint.admin.v1.AdminService/ResolvePendingMelt',
    '/cashu_mint.admin.v1.AdminService/GetSolvency',
    '/cashu_mint.admin.v1.AdminService/GetControls',
    '/cashu_mint.admin.v1.AdminService/SetControls',
    '/cashu_mint.admin.v1.AdminService/GetActivity',
    '/cashu_mint.admin.v1.AdminService/CreateMcpToken',
    '/cashu_mint.admin.v1.AdminService/ListMcpTokens',
    '/cashu_mint.admin.v1.AdminService/RevokeMcpToken',
    '/cashu_mint.admin.v1.AdminService/ListMcpCalls',
    '/serialmint.admin.v1.AdminService/GrantPermission',
    '/serialmint.admin.v1.AdminService/RevokePermission',
    '/serialmint.admin.v1.AdminService/ListPermissions',
    '/serialmint.admin.v1.AdminService/SetCronEnabled',
    '/serialmint.admin.v1.AdminService/ListCrons',
    '/serialmint.admin.v1.AdminService/RotateKeyset',
    '/serialmint.admin.v1.AdminService/ListPendingMelts',
    '/serialmint.admin.v1.AdminService/ReconcileStuckMelt',
    '/serialmint.admin.v1.AdminService/ListDeadMessages',
    '/serialmint.admin.v1.AdminService/ReviveMessage',
    '/serialmint.admin.v1.AdminService/DismissMessage',
    '/serialmint.admin.v1.AdminService/ListKeysets',
    '/serialmint.admin.v1.AdminService/ListAdminLogs',
    '/serialmint.admin.v1.AdminService/ListAdmins',
    '/serialmint.admin.v1.AdminService/ResolvePendingMelt',
    '/serialmint.admin.v1.AdminService/GetSolvency',
    '/serialmint.admin.v1.AdminService/GetControls',
    '/serialmint.admin.v1.AdminService/SetControls',
    '/serialmint.admin.v1.AdminService/GetActivity',
    '/serialmint.admin.v1.AdminService/CreateMcpToken',
    '/serialmint.admin.v1.AdminService/ListMcpTokens',
    '/serialmint.admin.v1.AdminService/RevokeMcpToken',
    '/serialmint.admin.v1.AdminService/ListMcpCalls'
  ));

CREATE INDEX mcp_calls_by_tool ON mcp_calls (tool, id);

CREATE INDEX mcp_calls_by_at ON mcp_calls (at, id);

CREATE INDEX mcp_call_answers_by_outcome ON mcp_call_answers (outcome, mcp_call_id);
