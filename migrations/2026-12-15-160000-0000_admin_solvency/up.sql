CREATE INDEX mint_quotes_paid_unminted_sat
  ON mint_quotes (id) INCLUDE (amount_paid, amount_issued)
  WHERE unit = 'sat' AND amount_paid > amount_issued;

CREATE INDEX melt_quotes_pending_unpaid_sat
  ON melt_quotes (id) INCLUDE (amount, fee_reserve)
  WHERE unit = 'sat' AND pending_at IS NOT NULL AND paid_at IS NULL;

CREATE FUNCTION paid_unminted_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount_paid - amount_issued), 0)::BIGINT
    FROM mint_quotes
    WHERE unit = 'sat' AND amount_paid > amount_issued;
  $$;

CREATE FUNCTION pending_melt_amount_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(amount), 0)::BIGINT
    FROM melt_quotes
    WHERE unit = 'sat' AND pending_at IS NOT NULL AND paid_at IS NULL;
  $$;

CREATE FUNCTION pending_melt_fee_reserve_satoshis() RETURNS BIGINT
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT COALESCE(SUM(fee_reserve), 0)::BIGINT
    FROM melt_quotes
    WHERE unit = 'sat' AND pending_at IS NOT NULL AND paid_at IS NULL;
  $$;
