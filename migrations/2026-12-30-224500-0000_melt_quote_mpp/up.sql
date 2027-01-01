ALTER TABLE melt_quotes
  ALTER COLUMN request DROP NOT NULL,
  ADD COLUMN mpp_request bolt11,
  ADD COLUMN mpp_amount_msat positive_bigint,
  ADD CONSTRAINT melt_quotes_mpp_amount CHECK (
    (request IS NOT NULL AND mpp_request IS NULL AND mpp_amount_msat IS NULL)
    OR (
      request IS NULL
      AND amountless_amount_msat IS NULL
      AND mpp_request IS NOT NULL
      AND mpp_request !~ '^ln(bcrt|tbs|bc|tb|sb)1[02-9ac-hj-np-z]+$'
      AND mpp_amount_msat IS NOT NULL
      AND unit = 'sat'
      AND (mpp_amount_msat - 1) / 1000 + 1 = amount
    )
  );
