CREATE FUNCTION outstanding_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(keyset_outstanding), 0)::BIGINT
    FROM (
      SELECT GREATEST(
        SUM(keyset_balance_deltas.issued_satoshis) - SUM(keyset_balance_deltas.spent_satoshis),
        0
      ) AS keyset_outstanding
      FROM keyset_balance_deltas
      INNER JOIN keysets
        ON keysets.id = keyset_balance_deltas.keyset_id
      WHERE keysets.unit = 'sat'
      GROUP BY keyset_balance_deltas.keyset_id
    ) AS per_keyset;
  $$;
