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
    '/cashu_mint.admin.v1.AdminService/ListKeysets',
    '/cashu_mint.admin.v1.AdminService/ListAdminLogs',
    '/cashu_mint.admin.v1.AdminService/ListAdmins',
    '/cashu_mint.admin.v1.AdminService/GetSolvency',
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
    '/serialmint.admin.v1.AdminService/ListKeysets',
    '/serialmint.admin.v1.AdminService/ListAdminLogs',
    '/serialmint.admin.v1.AdminService/ListAdmins',
    '/serialmint.admin.v1.AdminService/GetSolvency'
  ));

CREATE INDEX mint_quotes_paid_unminted_sat
  ON mint_quotes (id) INCLUDE (amount_paid, amount_issued)
  WHERE unit = 'sat' AND amount_paid > amount_issued;

CREATE INDEX melt_quotes_pending_unpaid_sat
  ON melt_quotes (id) INCLUDE (amount, fee_reserve)
  WHERE unit = 'sat' AND pending_at IS NOT NULL AND paid_at IS NULL;

CREATE FUNCTION paid_unminted_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount_paid - amount_issued), 0)::BIGINT
    FROM mint_quotes
    WHERE unit = 'sat' AND amount_paid > amount_issued;
  $$;

CREATE FUNCTION pending_melt_amount_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount), 0)::BIGINT
    FROM melt_quotes
    WHERE unit = 'sat' AND pending_at IS NOT NULL AND paid_at IS NULL;
  $$;

CREATE FUNCTION pending_melt_fee_reserve_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(fee_reserve), 0)::BIGINT
    FROM melt_quotes
    WHERE unit = 'sat' AND pending_at IS NOT NULL AND paid_at IS NULL;
  $$;
