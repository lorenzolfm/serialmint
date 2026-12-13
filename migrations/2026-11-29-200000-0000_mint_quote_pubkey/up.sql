ALTER TABLE mint_quotes
  ADD COLUMN pubkey cashu_point;

ALTER TABLE proofs
  ADD COLUMN request_digest sha256,
  ADD CONSTRAINT proofs_request_digest_swap_only CHECK (
    request_digest IS NULL OR (spent_at IS NOT NULL AND melt_quote_id IS NULL)
  );

ALTER TABLE blind_signatures
  ADD COLUMN request_digest sha256,
  ADD CONSTRAINT blind_signatures_request_digest_not_melt CHECK (
    melt_quote_id IS NULL OR request_digest IS NULL
  );

ALTER TABLE melt_quotes
  ADD COLUMN request_digest sha256,
  ADD CONSTRAINT melt_quotes_request_digest_pending_or_paid CHECK (
    pending_at IS NOT NULL OR request_digest IS NULL
  );

CREATE TABLE proof_state_versions (
  hashed_secret cashu_point PRIMARY KEY,
  state_version positive_bigint NOT NULL,
  CONSTRAINT proof_state_versions_hashed_secret_even_y CHECK (get_byte(hashed_secret, 0) = 2)
);

INSERT INTO proof_state_versions (hashed_secret, state_version)
  SELECT hashed_secret, CASE WHEN spent_at IS NULL THEN 1 ELSE 2 END
  FROM proofs;

CREATE INDEX blind_signatures_keyset_amount
  ON blind_signatures (keyset_id) INCLUDE (amount);

CREATE INDEX proofs_keyset_spent_amount
  ON proofs (keyset_id) INCLUDE (amount) WHERE spent_at IS NOT NULL;

CREATE FUNCTION keyset_issued_satoshis(target_keyset_id INT) RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount), 0)::BIGINT
    FROM blind_signatures
    WHERE keyset_id = target_keyset_id;
  $$;

CREATE FUNCTION keyset_spent_satoshis(target_keyset_id INT) RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount), 0)::BIGINT
    FROM proofs
    WHERE keyset_id = target_keyset_id AND spent_at IS NOT NULL;
  $$;
