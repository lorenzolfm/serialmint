ALTER TABLE mint_quotes
  ADD COLUMN pubkey cashu_point;

ALTER TABLE proofs
  ADD COLUMN request_digest sha256;

ALTER TABLE blind_signatures
  ADD COLUMN request_digest sha256;

ALTER TABLE melt_quotes
  ADD COLUMN request_digest sha256;

CREATE TABLE proof_state_versions (
  hashed_secret cashu_point PRIMARY KEY,
  state_version positive_bigint NOT NULL
);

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
