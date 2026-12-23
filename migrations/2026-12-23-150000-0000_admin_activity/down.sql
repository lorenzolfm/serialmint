DROP FUNCTION melt_fees_satoshis_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION melted_satoshis_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION melts_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION minted_satoshis_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION mints_by_day(TIMESTAMPTZ, INTEGER);

DROP INDEX cron_runs_failed;
DROP INDEX melt_quotes_payment_unavailable;
DROP INDEX melt_quotes_paid_sat;
DROP INDEX mint_quotes_issued_sat;

ALTER TABLE admin_sessions
  DROP CONSTRAINT admin_sessions_of_its_sign_in;

ALTER TABLE keysets
  DROP CONSTRAINT keysets_created_by_succeeded_attempt,
  DROP CONSTRAINT keysets_deactivated_by_succeeded_attempt;

ALTER TABLE admin_user_auth_attempts
  DROP CONSTRAINT admin_user_auth_attempts_succeeded_rotate_keyset,
  DROP COLUMN succeeded_rotate_keyset,
  DROP CONSTRAINT admin_user_auth_attempts_succeeded_sign_in,
  DROP COLUMN succeeded_sign_in,
  DROP CONSTRAINT admin_user_auth_attempts_fresh_sign_in_on_a_session,
  DROP CONSTRAINT admin_user_auth_attempts_confirm_totp_with_its_code,
  DROP CONSTRAINT admin_user_auth_attempts_passkey_changes_no_password;

ALTER TYPE admin_auth_kind RENAME TO admin_auth_kind_with_set_controls;

CREATE TYPE admin_auth_kind AS ENUM (
  'sign_in', 'change_password', 'confirm_totp', 'remove_totp', 'grant_permission',
  'revoke_permission', 'add_passkey', 'remove_passkey', 'rotate_keyset', 'reconcile_stuck_melt',
  'resolve_pending_melt'
);

ALTER TABLE admin_user_auth_attempts
  ALTER COLUMN kind TYPE admin_auth_kind USING kind::text::admin_auth_kind;

DROP TYPE admin_auth_kind_with_set_controls;

ALTER TABLE admin_user_auth_attempts
  ADD COLUMN succeeded_sign_in tautology
    GENERATED ALWAYS AS (
      CASE WHEN kind = 'sign_in' AND outcome = 'succeeded' THEN TRUE ELSE NULL END
    ) STORED,
  ADD CONSTRAINT admin_user_auth_attempts_succeeded_sign_in
    UNIQUE (id, admin_user_id, at, succeeded_sign_in),
  ADD COLUMN succeeded_rotate_keyset tautology
    GENERATED ALWAYS AS (
      CASE WHEN kind = 'rotate_keyset' AND outcome = 'succeeded' THEN TRUE ELSE NULL END
    ) STORED,
  ADD CONSTRAINT admin_user_auth_attempts_succeeded_rotate_keyset
    UNIQUE (id, admin_user_id, at, succeeded_rotate_keyset),
  ADD CONSTRAINT admin_user_auth_attempts_fresh_sign_in_on_a_session CHECK (
    kind = 'sign_in' OR outcome IN (
      'succeeded', 'wrong_password', 'wrong_second_factor', 'missing_second_factor',
      'wrong_passkey', 'locked_out'
    )
  ),
  ADD CONSTRAINT admin_user_auth_attempts_confirm_totp_with_its_code CHECK (
    kind <> 'confirm_totp' OR method = 'password_and_totp'
  ),
  ADD CONSTRAINT admin_user_auth_attempts_passkey_changes_no_password CHECK (
    method <> 'passkey' OR kind <> 'change_password'
  );

ALTER TABLE keysets
  ADD CONSTRAINT keysets_created_by_succeeded_attempt
    FOREIGN KEY (created_by_attempt_id, created_by_admin_user_id, created_at, created_succeeded)
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_rotate_keyset),
  ADD CONSTRAINT keysets_deactivated_by_succeeded_attempt
    FOREIGN KEY (
      deactivated_by_attempt_id, deactivated_by_admin_user_id, deactivated_at, deactivated_succeeded
    )
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_rotate_keyset);

ALTER TABLE admin_sessions
  ADD CONSTRAINT admin_sessions_of_its_sign_in
    FOREIGN KEY (sign_in_attempt_id, admin_user_id, created_at, sign_in_succeeded)
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_sign_in);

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
