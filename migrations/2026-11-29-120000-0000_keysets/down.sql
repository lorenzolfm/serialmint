DROP TABLE keysets;

DROP TYPE mint_unit;

DROP DOMAIN keyset_input_fee_parts_per_thousand;

DROP DOMAIN keyset_derivation_index;

DROP DOMAIN cashu_keyset_id;

ALTER DOMAIN admin_permission_method
  DROP CONSTRAINT admin_permission_method_of_a_permissioned_rpc;

ALTER DOMAIN admin_permission_method
  ADD CONSTRAINT admin_permission_method_of_a_permissioned_rpc CHECK (VALUE IN (
    '/cashu_mint.admin.v1.AdminService/GrantPermission',
    '/cashu_mint.admin.v1.AdminService/RevokePermission',
    '/cashu_mint.admin.v1.AdminService/ListPermissions',
    '/cashu_mint.admin.v1.AdminService/SetCronEnabled',
    '/cashu_mint.admin.v1.AdminService/ListCrons'
  ));

ALTER TABLE admin_sessions
  DROP CONSTRAINT admin_sessions_of_its_sign_in;

ALTER TABLE admin_user_auth_attempts
  DROP CONSTRAINT admin_user_auth_attempts_succeeded_rotate_keyset,
  DROP COLUMN succeeded_rotate_keyset,
  DROP CONSTRAINT admin_user_auth_attempts_succeeded_sign_in,
  DROP COLUMN succeeded_sign_in,
  DROP CONSTRAINT admin_user_auth_attempts_fresh_sign_in_on_a_session,
  DROP CONSTRAINT admin_user_auth_attempts_confirm_totp_with_its_code,
  DROP CONSTRAINT admin_user_auth_attempts_passkey_changes_no_password;

ALTER TYPE admin_auth_kind RENAME TO admin_auth_kind_with_keysets;

CREATE TYPE admin_auth_kind AS ENUM (
  'sign_in', 'change_password', 'confirm_totp', 'remove_totp', 'grant_permission',
  'revoke_permission', 'add_passkey', 'remove_passkey'
);

ALTER TABLE admin_user_auth_attempts
  ALTER COLUMN kind TYPE admin_auth_kind USING kind::text::admin_auth_kind;

DROP TYPE admin_auth_kind_with_keysets;

ALTER TABLE admin_user_auth_attempts
  ADD COLUMN succeeded_sign_in tautology
    GENERATED ALWAYS AS (
      CASE WHEN kind = 'sign_in' AND outcome = 'succeeded' THEN TRUE ELSE NULL END
    ) STORED,
  ADD CONSTRAINT admin_user_auth_attempts_succeeded_sign_in
    UNIQUE (id, admin_user_id, at, succeeded_sign_in),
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

ALTER TABLE admin_sessions
  ADD CONSTRAINT admin_sessions_of_its_sign_in
    FOREIGN KEY (sign_in_attempt_id, admin_user_id, created_at, sign_in_succeeded)
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_sign_in);
