CREATE DOMAIN bolt11 AS TEXT
  CONSTRAINT bolt11_format CHECK (
    VALUE ~ '^ln(bcrt|tbs|bc|tb|sb)([0-9]+[munp]?)?1[02-9ac-hj-np-z]+$'
    AND octet_length(VALUE) <= 4096
  );

CREATE TABLE mint_quotes (
  id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  quote_sha256 sha256 NOT NULL CONSTRAINT mint_quotes_quote_sha256_unique UNIQUE,
  unit mint_unit NOT NULL,
  amount positive_bigint NOT NULL,
  description non_empty_text,
  created_at TIMESTAMPTZ NOT NULL,
  expires_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL,
  request bolt11,
  payment_hash sha256 CONSTRAINT mint_quotes_payment_hash_unique UNIQUE,
  amount_paid non_negative_bigint NOT NULL,
  amount_issued non_negative_bigint NOT NULL,
  paid_at TIMESTAMPTZ,
  issued_at TIMESTAMPTZ,
  CONSTRAINT mint_quotes_description_length_max CHECK (
    description IS NULL OR octet_length(description) <= 512
  ),
  CONSTRAINT mint_quotes_timestamps_finite CHECK (
    isfinite(created_at)
    AND isfinite(expires_at)
    AND isfinite(updated_at)
    AND (paid_at IS NULL OR isfinite(paid_at))
    AND (issued_at IS NULL OR isfinite(issued_at))
  ),
  CONSTRAINT mint_quotes_timestamp_order CHECK (
    created_at >= '1970-01-01 00:00:00+00'
    AND expires_at > created_at
    AND updated_at >= created_at
    AND (paid_at IS NULL OR updated_at >= paid_at)
    AND (issued_at IS NULL OR updated_at >= issued_at)
  ),
  CONSTRAINT mint_quotes_request_and_payment_hash CHECK (
    (request IS NULL) = (payment_hash IS NULL)
  ),
  CONSTRAINT mint_quotes_amounts CHECK (
    amount_paid <= amount
    AND amount_issued <= amount_paid
  ),
  CONSTRAINT mint_quotes_paid_state CHECK (
    (paid_at IS NULL) = (amount_paid = 0)
    AND (paid_at IS NULL OR (request IS NOT NULL AND paid_at >= created_at))
  ),
  CONSTRAINT mint_quotes_issued_state CHECK (
    (issued_at IS NULL) = (amount_paid = 0 OR amount_issued < amount_paid)
    AND (issued_at IS NULL OR (paid_at IS NOT NULL AND issued_at >= paid_at))
  )
);

CREATE INDEX mint_quotes_unpaid_expires_at
  ON mint_quotes (expires_at)
  WHERE paid_at IS NULL;

CREATE TABLE lightning_cursor (
  id tautology PRIMARY KEY,
  settle_index positive_bigint NOT NULL,
  moved_at TIMESTAMPTZ NOT NULL,
  CONSTRAINT lightning_cursor_moved_at_finite CHECK (isfinite(moved_at))
);

ALTER TABLE blind_signatures
  ADD COLUMN mint_quote_id BIGINT REFERENCES mint_quotes (id);

CREATE INDEX blind_signatures_mint_quote_id
  ON blind_signatures (mint_quote_id)
  WHERE mint_quote_id IS NOT NULL;
