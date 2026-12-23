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
    '/serialmint.admin.v1.AdminService/GetActivity'
  ));

ALTER TYPE admin_auth_kind ADD VALUE 'set_controls';

CREATE INDEX mint_quotes_issued_sat
  ON mint_quotes (issued_at) INCLUDE (amount_issued)
  WHERE unit = 'sat' AND issued_at IS NOT NULL;

CREATE INDEX melt_quotes_paid_sat
  ON melt_quotes (paid_at) INCLUDE (amount, fee_paid)
  WHERE unit = 'sat' AND paid_at IS NOT NULL;

CREATE INDEX melt_quotes_payment_unavailable
  ON melt_quotes (created_at)
  WHERE payment_unavailable_version = state_version;

CREATE INDEX cron_runs_failed
  ON cron_runs (finished_at)
  WHERE outcome IN ('failure', 'abandoned');

CREATE FUNCTION mints_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COUNT(*)
        FROM mint_quotes
        WHERE unit = 'sat'
          AND issued_at >= first_day + make_interval(hours => 24 * day)
          AND issued_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION minted_satoshis_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COALESCE(SUM(amount_issued), 0)::BIGINT
        FROM mint_quotes
        WHERE unit = 'sat'
          AND issued_at >= first_day + make_interval(hours => 24 * day)
          AND issued_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION melts_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COUNT(*)
        FROM melt_quotes
        WHERE unit = 'sat'
          AND paid_at >= first_day + make_interval(hours => 24 * day)
          AND paid_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION melted_satoshis_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COALESCE(SUM(amount), 0)::BIGINT
        FROM melt_quotes
        WHERE unit = 'sat'
          AND paid_at >= first_day + make_interval(hours => 24 * day)
          AND paid_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION melt_fees_satoshis_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COALESCE(SUM(fee_paid), 0)::BIGINT
        FROM melt_quotes
        WHERE unit = 'sat'
          AND paid_at >= first_day + make_interval(hours => 24 * day)
          AND paid_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;
