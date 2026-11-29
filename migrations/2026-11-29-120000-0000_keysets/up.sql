CREATE DOMAIN cashu_keyset_id AS BYTEA
  CONSTRAINT cashu_keyset_id_v1_or_v2 CHECK (
    (octet_length(VALUE) = 8 AND get_byte(VALUE, 0) = 0)
    OR (octet_length(VALUE) = 33 AND get_byte(VALUE, 0) = 1)
  );

CREATE TYPE mint_unit AS ENUM ('sat');

ALTER TABLE admin_user_auth_attempts
  ADD COLUMN succeeded_for_admin tautology
    GENERATED ALWAYS AS (
      CASE WHEN outcome = 'succeeded' AND admin_user_id IS NOT NULL THEN TRUE ELSE NULL END
    ) STORED,
  ADD CONSTRAINT admin_user_auth_attempts_succeeded_for_admin
    UNIQUE (id, admin_user_id, at, succeeded_for_admin);

CREATE TABLE keysets (
  id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  keyset_id cashu_keyset_id NOT NULL CONSTRAINT keysets_keyset_id_unique UNIQUE,
  unit mint_unit NOT NULL,
  derivation_index non_negative_integer NOT NULL,
  input_fee_parts_per_thousand non_negative_integer NOT NULL,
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
  CONSTRAINT keysets_derivation_index_unique UNIQUE (unit, derivation_index),
  CONSTRAINT keysets_one_active_per_unit UNIQUE (unit, active),
  CONSTRAINT keysets_derivation_index_bounds CHECK (derivation_index < 1000),
  CONSTRAINT keysets_input_fee_bounds CHECK (input_fee_parts_per_thousand <= 100000),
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
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_for_admin),
  CONSTRAINT keysets_deactivated_by_succeeded_attempt
    FOREIGN KEY (
      deactivated_by_attempt_id, deactivated_by_admin_user_id, deactivated_at, deactivated_succeeded
    )
    REFERENCES admin_user_auth_attempts (id, admin_user_id, at, succeeded_for_admin)
);

ALTER DOMAIN admin_permission_method
  DROP CONSTRAINT admin_permission_method_of_a_permissioned_rpc;

ALTER DOMAIN admin_permission_method
  ADD CONSTRAINT admin_permission_method_of_a_permissioned_rpc CHECK (VALUE IN (
    '/serialmint.admin.v1.AdminService/GrantPermission',
    '/serialmint.admin.v1.AdminService/RevokePermission',
    '/serialmint.admin.v1.AdminService/ListPermissions',
    '/serialmint.admin.v1.AdminService/SetCronEnabled',
    '/serialmint.admin.v1.AdminService/ListCrons',
    '/serialmint.admin.v1.AdminService/RotateKeyset'
  ));

ALTER TYPE admin_auth_kind ADD VALUE 'rotate_keyset';
