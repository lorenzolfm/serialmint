CREATE DOMAIN cashu_keyset_id AS BYTEA
  CONSTRAINT cashu_keyset_id_v1_or_v2 CHECK (
    (octet_length(VALUE) = 8 AND get_byte(VALUE, 0) = 0)
    OR (octet_length(VALUE) = 33 AND get_byte(VALUE, 0) = 1)
  );

CREATE DOMAIN keyset_derivation_index AS INT
  CONSTRAINT keyset_derivation_index_bounds CHECK (VALUE >= 0 AND VALUE < 1000);

CREATE DOMAIN keyset_input_fee_parts_per_thousand AS INT
  CONSTRAINT keyset_input_fee_bounds CHECK (VALUE >= 0 AND VALUE <= 100000);

CREATE TYPE mint_unit AS ENUM ('sat');

ALTER TABLE admin_sessions
  DROP CONSTRAINT admin_sessions_of_its_sign_in;

ALTER TABLE admin_user_auth_attempts
  DROP CONSTRAINT admin_user_auth_attempts_succeeded_sign_in,
  DROP COLUMN succeeded_sign_in,
  DROP CONSTRAINT admin_user_auth_attempts_fresh_sign_in_on_a_session,
  DROP CONSTRAINT admin_user_auth_attempts_confirm_totp_with_its_code,
  DROP CONSTRAINT admin_user_auth_attempts_passkey_changes_no_password;

ALTER TYPE admin_auth_kind RENAME TO admin_auth_kind_before_keysets;

CREATE TYPE admin_auth_kind AS ENUM (
  'sign_in', 'change_password', 'confirm_totp', 'remove_totp', 'grant_permission',
  'revoke_permission', 'add_passkey', 'remove_passkey', 'rotate_keyset'
);

ALTER TABLE admin_user_auth_attempts
  ALTER COLUMN kind TYPE admin_auth_kind USING kind::text::admin_auth_kind;

DROP TYPE admin_auth_kind_before_keysets;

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

ALTER TABLE admin_sessions
  ADD CONSTRAINT admin_sessions_of_its_sign_in
    FOREIGN KEY (sign_in_attempt_id, admin_user_id, created_at, sign_in_succeeded)
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_sign_in);

CREATE TABLE keysets (
  id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  keyset_id cashu_keyset_id NOT NULL CONSTRAINT keysets_keyset_id_unique UNIQUE,
  unit mint_unit NOT NULL,
  derivation_index keyset_derivation_index NOT NULL,
  input_fee_parts_per_thousand keyset_input_fee_parts_per_thousand NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  created_by_admin_user_id INT REFERENCES admin_users (id),
  created_by_attempt_id BIGINT
    CONSTRAINT keysets_created_by_attempt_id_unique UNIQUE,
  deactivated_at TIMESTAMPTZ,
  deactivated_by_admin_user_id INT REFERENCES admin_users (id),
  deactivated_by_attempt_id BIGINT
    CONSTRAINT keysets_deactivated_by_attempt_id_unique UNIQUE,
  active tautology
    GENERATED ALWAYS AS (CASE WHEN deactivated_at IS NULL THEN TRUE ELSE NULL END) STORED,
  created_succeeded tautology
    GENERATED ALWAYS AS (
      CASE WHEN created_by_attempt_id IS NOT NULL THEN TRUE ELSE NULL END
    ) STORED,
  deactivated_succeeded tautology
    GENERATED ALWAYS AS (
      CASE WHEN deactivated_by_attempt_id IS NOT NULL THEN TRUE ELSE NULL END
    ) STORED,
  previous_derivation_index keyset_derivation_index
    GENERATED ALWAYS AS (
      CASE WHEN derivation_index > 0 THEN derivation_index - 1 ELSE NULL END
    ) STORED,
  CONSTRAINT keysets_v2_id CHECK (octet_length(keyset_id) = 33 AND get_byte(keyset_id, 0) = 1),
  CONSTRAINT keysets_derivation_index_unique UNIQUE (unit, derivation_index),
  CONSTRAINT keysets_one_active_per_unit UNIQUE (unit, active),
  CONSTRAINT keysets_deactivated_rotation
    UNIQUE (unit, derivation_index, deactivated_by_attempt_id),
  CONSTRAINT keysets_timestamps_finite CHECK (
    isfinite(created_at) AND (deactivated_at IS NULL OR isfinite(deactivated_at))
  ),
  CONSTRAINT keysets_initial_without_admin CHECK (
    (derivation_index = 0) = (created_by_admin_user_id IS NULL)
  ),
  CONSTRAINT keysets_created_with_its_attempt CHECK (
    (created_by_admin_user_id IS NULL) = (created_by_attempt_id IS NULL)
  ),
  CONSTRAINT keysets_deactivated_after_created CHECK (deactivated_at >= created_at),
  CONSTRAINT keysets_deactivated_with_its_admin CHECK (
    (deactivated_at IS NULL) = (deactivated_by_admin_user_id IS NULL)
  ),
  CONSTRAINT keysets_deactivated_with_its_attempt CHECK (
    (deactivated_at IS NULL) = (deactivated_by_attempt_id IS NULL)
  ),
  CONSTRAINT keysets_distinct_attempts CHECK (created_by_attempt_id <> deactivated_by_attempt_id),
  CONSTRAINT keysets_created_by_succeeded_attempt
    FOREIGN KEY (created_by_attempt_id, created_by_admin_user_id, created_at, created_succeeded)
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_rotate_keyset),
  CONSTRAINT keysets_deactivated_by_succeeded_attempt
    FOREIGN KEY (
      deactivated_by_attempt_id, deactivated_by_admin_user_id, deactivated_at, deactivated_succeeded
    )
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_rotate_keyset),
  CONSTRAINT keysets_rotated_from_previous
    FOREIGN KEY (unit, previous_derivation_index, created_by_attempt_id)
    REFERENCES keysets (unit, derivation_index, deactivated_by_attempt_id)
);

ALTER DOMAIN admin_permission_method
  DROP CONSTRAINT admin_permission_method_of_a_permissioned_rpc;

ALTER DOMAIN admin_permission_method
  ADD CONSTRAINT admin_permission_method_of_a_permissioned_rpc CHECK (VALUE IN (
    '/cashu_mint.admin.v1.AdminService/GrantPermission',
    '/cashu_mint.admin.v1.AdminService/RevokePermission',
    '/cashu_mint.admin.v1.AdminService/ListPermissions',
    '/cashu_mint.admin.v1.AdminService/SetCronEnabled',
    '/cashu_mint.admin.v1.AdminService/ListCrons',
    '/cashu_mint.admin.v1.AdminService/RotateKeyset'
  ));
