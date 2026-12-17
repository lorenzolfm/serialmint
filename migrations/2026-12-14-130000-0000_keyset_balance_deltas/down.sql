CREATE OR REPLACE FUNCTION keyset_issued_satoshis(target_keyset_id INT) RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount), 0)::BIGINT
    FROM blind_signatures
    WHERE keyset_id = target_keyset_id;
  $$;

CREATE OR REPLACE FUNCTION keyset_spent_satoshis(target_keyset_id INT) RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount), 0)::BIGINT
    FROM proofs
    WHERE keyset_id = target_keyset_id AND spent_at IS NOT NULL;
  $$;

DROP FUNCTION compact_keyset_balance_deltas(INT);

DROP TRIGGER blind_signatures_kept_truncate ON blind_signatures;
DROP TRIGGER blind_signatures_kept ON blind_signatures;
DROP TRIGGER blind_signatures_accumulate_issued ON blind_signatures;

DROP TRIGGER proofs_spent_kept_truncate ON proofs;
DROP TRIGGER proofs_spent_kept_delete ON proofs;
DROP TRIGGER proofs_spent_kept_update ON proofs;
DROP TRIGGER proofs_accumulate_spent_update ON proofs;
DROP TRIGGER proofs_accumulate_spent_insert ON proofs;

DROP FUNCTION proofs_spent_kept();
DROP FUNCTION blind_signatures_kept();
DROP FUNCTION accumulate_proofs_spent_update();
DROP FUNCTION accumulate_proofs_spent_insert();
DROP FUNCTION accumulate_blind_signatures_issued();

DROP TABLE keyset_balance_deltas;
