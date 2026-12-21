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
    '/serialmint.admin.v1.AdminService/SetControls'
  ));

CREATE TABLE operational_controls (
  id tautology PRIMARY KEY,
  mint_disabled BOOLEAN NOT NULL,
  melt_disabled BOOLEAN NOT NULL,
  motd TEXT NULL,
  changed_at TIMESTAMPTZ NOT NULL,
  changed_by_admin_user_id INT NOT NULL REFERENCES admin_users (id) ON DELETE RESTRICT,
  CONSTRAINT operational_controls_motd_bounds CHECK (
    motd IS NULL OR octet_length(motd) BETWEEN 1 AND 1024
  ),
  CONSTRAINT operational_controls_changed_at_finite CHECK (isfinite(changed_at))
);

CREATE INDEX operational_controls_of_an_admin
  ON operational_controls (changed_by_admin_user_id);
