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
    '/cashu_mint.admin.v1.AdminService/ListDeadMessages',
    '/cashu_mint.admin.v1.AdminService/ReviveMessage',
    '/cashu_mint.admin.v1.AdminService/ListKeysets',
    '/cashu_mint.admin.v1.AdminService/ListAdminLogs',
    '/serialmint.admin.v1.AdminService/GrantPermission',
    '/serialmint.admin.v1.AdminService/RevokePermission',
    '/serialmint.admin.v1.AdminService/ListPermissions',
    '/serialmint.admin.v1.AdminService/SetCronEnabled',
    '/serialmint.admin.v1.AdminService/ListCrons',
    '/serialmint.admin.v1.AdminService/RotateKeyset',
    '/serialmint.admin.v1.AdminService/ListPendingMelts',
    '/serialmint.admin.v1.AdminService/ListDeadMessages',
    '/serialmint.admin.v1.AdminService/ReviveMessage',
    '/serialmint.admin.v1.AdminService/ListKeysets',
    '/serialmint.admin.v1.AdminService/ListAdminLogs'
  ));

ALTER TABLE admin_user_permissions
  DROP CONSTRAINT admin_user_permissions_granted_by_an_admin_or_at_creation;

ALTER TABLE admin_user_permissions
  ADD CONSTRAINT admin_user_permissions_granted_by_an_admin_or_at_creation CHECK (
    granted_by_admin_user_id IS NOT NULL
    OR method = '/cashu_mint.admin.v1.AdminService/GrantPermission'
    OR method LIKE '/serialmint.admin.v1.AdminService/%'
  );
