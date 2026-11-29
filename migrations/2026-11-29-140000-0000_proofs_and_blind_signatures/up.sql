CREATE DOMAIN cashu_point AS BYTEA
  CONSTRAINT cashu_point_compressed_secp256k1 CHECK (
    octet_length(VALUE) = 33
    AND get_byte(VALUE, 0) IN (2, 3)
    AND substring(VALUE FROM 2 FOR 32)
      < decode('fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f', 'hex')
  );

CREATE DOMAIN cashu_scalar AS BYTEA
  CONSTRAINT cashu_scalar_nonzero_secp256k1 CHECK (
    octet_length(VALUE) = 32
    AND VALUE > decode('0000000000000000000000000000000000000000000000000000000000000000', 'hex')
    AND VALUE < decode('fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141', 'hex')
  );

CREATE TABLE proofs (
  hashed_secret cashu_point PRIMARY KEY,
  keyset_id INT NOT NULL REFERENCES keysets (id),
  amount positive_bigint NOT NULL,
  secret non_empty_text NOT NULL,
  signature cashu_point NOT NULL,
  witness non_empty_text,
  seen_at TIMESTAMPTZ NOT NULL,
  spent_at TIMESTAMPTZ,
  CONSTRAINT proofs_amount_power_of_two CHECK (
    (amount & (amount - 1)) = 0 AND amount <= 2147483648
  ),
  CONSTRAINT proofs_secret_length_max CHECK (octet_length(secret) <= 4096),
  CONSTRAINT proofs_witness_length_max CHECK (witness IS NULL OR octet_length(witness) <= 16384),
  CONSTRAINT proofs_timestamps_finite CHECK (
    isfinite(seen_at) AND (spent_at IS NULL OR isfinite(spent_at))
  ),
  CONSTRAINT proofs_spent_after_seen CHECK (spent_at IS NULL OR spent_at >= seen_at)
);

CREATE INDEX proofs_keyset_id ON proofs (keyset_id);

CREATE TABLE blind_signatures (
  blinded_message cashu_point PRIMARY KEY,
  keyset_id INT NOT NULL REFERENCES keysets (id),
  amount positive_bigint NOT NULL,
  blinded_signature cashu_point NOT NULL,
  dleq_challenge cashu_scalar NOT NULL,
  dleq_response cashu_scalar NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  CONSTRAINT blind_signatures_amount_power_of_two CHECK (
    (amount & (amount - 1)) = 0 AND amount <= 2147483648
  ),
  CONSTRAINT blind_signatures_created_at_finite CHECK (isfinite(created_at))
);

CREATE INDEX blind_signatures_keyset_id ON blind_signatures (keyset_id);
