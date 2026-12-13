ALTER TABLE melt_quotes
  ADD COLUMN amountless_amount_msat positive_bigint,
  ADD CONSTRAINT melt_quotes_amountless_invoice CHECK (
    (request ~ '^ln(bcrt|tbs|bc|tb|sb)1[02-9ac-hj-np-z]+$')
    = (amountless_amount_msat IS NOT NULL)
  ),
  ADD CONSTRAINT melt_quotes_amountless_sat_unit CHECK (
    amountless_amount_msat IS NULL
    OR CASE unit
      WHEN 'sat' THEN
        amountless_amount_msat % 1000 = 0
        AND amountless_amount_msat / 1000 = amount
      ELSE FALSE
    END
  );
