LOCK TABLE proofs, blind_signatures IN SHARE ROW EXCLUSIVE MODE;

CREATE TABLE keyset_balance_deltas (
  id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  keyset_id INT NOT NULL REFERENCES keysets (id),
  issued_satoshis non_negative_bigint NOT NULL,
  spent_satoshis non_negative_bigint NOT NULL,
  CONSTRAINT keyset_balance_deltas_nonzero CHECK (
    issued_satoshis > 0 OR spent_satoshis > 0
  )
);

CREATE FUNCTION accumulate_blind_signatures_issued() RETURNS TRIGGER
  LANGUAGE plpgsql AS $$
  BEGIN
    INSERT INTO keyset_balance_deltas (
      keyset_id, issued_satoshis, spent_satoshis
    )
    SELECT
      keyset_id,
      SUM(amount)::BIGINT AS issued_satoshis,
      0::BIGINT AS spent_satoshis
    FROM inserted
    GROUP BY keyset_id;
    RETURN NULL;
  END;
  $$;

CREATE FUNCTION accumulate_proofs_spent_insert() RETURNS TRIGGER
  LANGUAGE plpgsql AS $$
  BEGIN
    INSERT INTO keyset_balance_deltas (
      keyset_id, issued_satoshis, spent_satoshis
    )
    SELECT
      keyset_id,
      0::BIGINT AS issued_satoshis,
      SUM(amount)::BIGINT AS spent_satoshis
    FROM inserted
    WHERE spent_at IS NOT NULL
    GROUP BY keyset_id;
    RETURN NULL;
  END;
  $$;

CREATE FUNCTION accumulate_proofs_spent_update() RETURNS TRIGGER
  LANGUAGE plpgsql AS $$
  BEGIN
    INSERT INTO keyset_balance_deltas (
      keyset_id, issued_satoshis, spent_satoshis
    )
    SELECT
      new_rows.keyset_id,
      0::BIGINT AS issued_satoshis,
      SUM(new_rows.amount)::BIGINT AS spent_satoshis
    FROM new_rows
    JOIN old_rows ON old_rows.hashed_secret = new_rows.hashed_secret
    WHERE old_rows.spent_at IS NULL
      AND new_rows.spent_at IS NOT NULL
    GROUP BY new_rows.keyset_id;
    RETURN NULL;
  END;
  $$;

CREATE FUNCTION blind_signatures_kept() RETURNS TRIGGER
  LANGUAGE plpgsql AS $$
  BEGIN
    IF TG_OP = 'TRUNCATE' AND NOT EXISTS (SELECT FROM blind_signatures) THEN
      RETURN NULL;
    END IF;
    RAISE EXCEPTION 'a blind signature is never changed or deleted'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'blind_signatures_kept';
  END;
  $$;

CREATE FUNCTION proofs_spent_kept() RETURNS TRIGGER
  LANGUAGE plpgsql AS $$
  BEGIN
    IF TG_OP = 'TRUNCATE'
      AND NOT EXISTS (SELECT FROM proofs WHERE spent_at IS NOT NULL)
    THEN
      RETURN NULL;
    END IF;
    RAISE EXCEPTION 'a spent proof or proof hashed_secret is never changed or deleted'
      USING ERRCODE = 'check_violation', CONSTRAINT = 'proofs_spent_kept';
  END;
  $$;

CREATE TRIGGER proofs_accumulate_spent_insert
  AFTER INSERT ON proofs
  REFERENCING NEW TABLE AS inserted
  FOR EACH STATEMENT
  EXECUTE FUNCTION accumulate_proofs_spent_insert();

CREATE TRIGGER proofs_accumulate_spent_update
  AFTER UPDATE ON proofs
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION accumulate_proofs_spent_update();

CREATE TRIGGER proofs_spent_kept_update
  AFTER UPDATE ON proofs
  FOR EACH ROW
  WHEN (OLD.spent_at IS NOT NULL OR NEW.hashed_secret IS DISTINCT FROM OLD.hashed_secret)
  EXECUTE FUNCTION proofs_spent_kept();

CREATE TRIGGER proofs_spent_kept_delete
  AFTER DELETE ON proofs
  FOR EACH ROW
  WHEN (OLD.spent_at IS NOT NULL)
  EXECUTE FUNCTION proofs_spent_kept();

CREATE TRIGGER proofs_spent_kept_truncate
  BEFORE TRUNCATE ON proofs
  FOR EACH STATEMENT
  EXECUTE FUNCTION proofs_spent_kept();

CREATE TRIGGER blind_signatures_accumulate_issued
  AFTER INSERT ON blind_signatures
  REFERENCING NEW TABLE AS inserted
  FOR EACH STATEMENT
  EXECUTE FUNCTION accumulate_blind_signatures_issued();

CREATE TRIGGER blind_signatures_kept
  AFTER UPDATE OR DELETE ON blind_signatures
  FOR EACH ROW
  EXECUTE FUNCTION blind_signatures_kept();

CREATE TRIGGER blind_signatures_kept_truncate
  BEFORE TRUNCATE ON blind_signatures
  FOR EACH STATEMENT
  EXECUTE FUNCTION blind_signatures_kept();

INSERT INTO keyset_balance_deltas (
  keyset_id, issued_satoshis, spent_satoshis
)
SELECT
  keyset_id,
  SUM(issued_satoshis)::BIGINT AS issued_satoshis,
  SUM(spent_satoshis)::BIGINT AS spent_satoshis
FROM (
  SELECT
    keyset_id,
    SUM(amount)::BIGINT AS issued_satoshis,
    0::BIGINT AS spent_satoshis
  FROM blind_signatures
  GROUP BY keyset_id
  UNION ALL
  SELECT
    keyset_id,
    0::BIGINT AS issued_satoshis,
    SUM(amount)::BIGINT AS spent_satoshis
  FROM proofs
  WHERE spent_at IS NOT NULL
  GROUP BY keyset_id
) AS totals
GROUP BY keyset_id;

CREATE INDEX keyset_balance_deltas_keyset_id_idx
  ON keyset_balance_deltas (keyset_id, id)
  INCLUDE (issued_satoshis, spent_satoshis);

CREATE FUNCTION compact_keyset_balance_deltas(batch_limit INT)
  RETURNS non_negative_bigint
  LANGUAGE plpgsql VOLATILE STRICT AS $$
  DECLARE
    compacted_keysets BIGINT;
  BEGIN
    IF batch_limit < 2 THEN
      RAISE EXCEPTION 'compact_keyset_balance_deltas requires batch_limit >= 2'
        USING ERRCODE = 'check_violation',
          CONSTRAINT = 'compact_keyset_balance_deltas_batch_limit';
    END IF;
    WITH candidates AS (
      SELECT d.id, d.keyset_id
      FROM keysets AS k
      CROSS JOIN LATERAL (
        SELECT id, keyset_id
        FROM keyset_balance_deltas
        WHERE keyset_id = k.id
        ORDER BY id
        LIMIT batch_limit
      ) AS d
      WHERE EXISTS (
        SELECT 1
        FROM keyset_balance_deltas
        WHERE keyset_id = k.id
        OFFSET 1
        LIMIT 1
      )
      ORDER BY k.id, d.id
      LIMIT batch_limit
    ),
    batch_keysets AS (
      SELECT keyset_id
      FROM candidates
      GROUP BY keyset_id
      HAVING COUNT(*) > 1
    ),
    deleted AS (
      DELETE FROM keyset_balance_deltas
      WHERE id IN (
        SELECT id
        FROM candidates
        WHERE keyset_id IN (SELECT keyset_id FROM batch_keysets)
      )
      RETURNING keyset_id, issued_satoshis, spent_satoshis
    ),
    compacted AS (
      INSERT INTO keyset_balance_deltas (
        keyset_id, issued_satoshis, spent_satoshis
      )
      SELECT
        keyset_id,
        SUM(issued_satoshis)::BIGINT,
        SUM(spent_satoshis)::BIGINT
      FROM deleted
      GROUP BY keyset_id
      RETURNING id
    )
    SELECT COUNT(*)::BIGINT INTO compacted_keysets FROM compacted;
    RETURN compacted_keysets;
  END;
  $$;

CREATE OR REPLACE FUNCTION keyset_issued_satoshis(target_keyset_id INT) RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(issued_satoshis), 0)::BIGINT
    FROM keyset_balance_deltas
    WHERE keyset_id = target_keyset_id;
  $$;

CREATE OR REPLACE FUNCTION keyset_spent_satoshis(target_keyset_id INT) RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(spent_satoshis), 0)::BIGINT
    FROM keyset_balance_deltas
    WHERE keyset_id = target_keyset_id;
  $$;
