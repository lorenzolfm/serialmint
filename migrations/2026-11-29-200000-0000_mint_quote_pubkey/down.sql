DROP FUNCTION keyset_spent_satoshis(INT);

DROP FUNCTION keyset_issued_satoshis(INT);

DROP INDEX proofs_keyset_spent_amount;

DROP INDEX blind_signatures_keyset_amount;

DROP TABLE proof_state_versions;

ALTER TABLE melt_quotes
  DROP CONSTRAINT melt_quotes_request_digest_pending_or_paid,
  DROP COLUMN request_digest;

ALTER TABLE blind_signatures
  DROP CONSTRAINT blind_signatures_request_digest_not_melt,
  DROP COLUMN request_digest;

ALTER TABLE proofs
  DROP CONSTRAINT proofs_request_digest_swap_only,
  DROP COLUMN request_digest;

ALTER TABLE mint_quotes
  DROP COLUMN pubkey;
