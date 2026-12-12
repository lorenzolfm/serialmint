CREATE DOMAIN payment_preimage AS BYTEA
  CONSTRAINT payment_preimage_32_bytes CHECK (octet_length(VALUE) = 32);

CREATE TABLE melt_quotes (
  id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  quote_sha256 sha256 NOT NULL CONSTRAINT melt_quotes_quote_sha256_unique UNIQUE,
  unit mint_unit NOT NULL,
  amount positive_bigint NOT NULL,
  fee_reserve non_negative_bigint NOT NULL,
  request bolt11 NOT NULL,
  payment_hash sha256 NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  expires_at TIMESTAMPTZ NOT NULL,
  pending_at TIMESTAMPTZ,
  pay_message_id positive_bigint,
  paid_at TIMESTAMPTZ,
  fee_paid non_negative_bigint,
  preimage payment_preimage,
  state_version non_negative_integer NOT NULL,
  CONSTRAINT melt_quotes_timestamps_finite CHECK (
    isfinite(created_at)
    AND isfinite(expires_at)
    AND (pending_at IS NULL OR isfinite(pending_at))
    AND (paid_at IS NULL OR isfinite(paid_at))
  ),
  CONSTRAINT melt_quotes_created_at_after_epoch CHECK (created_at >= TIMESTAMPTZ 'epoch'),
  CONSTRAINT melt_quotes_expires_after_created CHECK (expires_at > created_at),
  CONSTRAINT melt_quotes_pending_after_created CHECK (
    pending_at IS NULL OR pending_at >= created_at
  ),
  CONSTRAINT melt_quotes_paid_state CHECK (
    (paid_at IS NULL) = (fee_paid IS NULL)
    AND (paid_at IS NULL) = (preimage IS NULL)
    AND (paid_at IS NULL OR (pending_at IS NOT NULL AND paid_at >= pending_at))
  ),
  CONSTRAINT melt_quotes_pending_message CHECK (
    (pending_at IS NOT NULL AND paid_at IS NULL) = (pay_message_id IS NOT NULL)
  )
);

CREATE UNIQUE INDEX melt_quotes_active_payment_hash
  ON melt_quotes (payment_hash)
  WHERE pending_at IS NOT NULL;

CREATE INDEX melt_quotes_pending_at
  ON melt_quotes (pending_at, id)
  WHERE pending_at IS NOT NULL AND paid_at IS NULL;

CREATE INDEX melt_quotes_unpaid_expires_at
  ON melt_quotes (expires_at, id)
  WHERE pending_at IS NULL;

CREATE TABLE blinded_messages (
  blinded_message cashu_point PRIMARY KEY
);

INSERT INTO blinded_messages (blinded_message)
  SELECT blinded_message FROM blind_signatures;

CREATE TABLE melt_change_outputs (
  melt_quote_id BIGINT NOT NULL REFERENCES melt_quotes (id) ON DELETE RESTRICT,
  slot positive_smallint NOT NULL,
  blinded_message cashu_point NOT NULL
    REFERENCES blinded_messages (blinded_message) ON DELETE RESTRICT
    CONSTRAINT melt_change_outputs_blinded_message_unique UNIQUE,
  keyset_id INT NOT NULL REFERENCES keysets (id) ON DELETE RESTRICT,
  PRIMARY KEY (melt_quote_id, slot),
  CONSTRAINT melt_change_outputs_slot_bounds CHECK (slot <= 100)
);

CREATE INDEX melt_change_outputs_keyset_id ON melt_change_outputs (keyset_id);

ALTER TABLE proofs
  ADD COLUMN melt_quote_id BIGINT REFERENCES melt_quotes (id) ON DELETE RESTRICT,
  ADD CONSTRAINT proofs_spent_or_pending CHECK (
    spent_at IS NOT NULL OR melt_quote_id IS NOT NULL
  );

CREATE INDEX proofs_melt_quote_id
  ON proofs (melt_quote_id)
  WHERE melt_quote_id IS NOT NULL;

ALTER TABLE blind_signatures
  ADD COLUMN melt_quote_id BIGINT REFERENCES melt_quotes (id) ON DELETE RESTRICT,
  ADD CONSTRAINT blind_signatures_blinded_message_fkey
    FOREIGN KEY (blinded_message) REFERENCES blinded_messages (blinded_message) ON DELETE RESTRICT,
  ADD CONSTRAINT blind_signatures_at_most_one_quote CHECK (
    num_nonnulls(mint_quote_id, melt_quote_id) <= 1
  );

CREATE INDEX blind_signatures_melt_quote_id
  ON blind_signatures (melt_quote_id)
  WHERE melt_quote_id IS NOT NULL;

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
    '/cashu_mint.admin.v1.AdminService/ReviveMessage'
  ));
