ALTER TABLE melt_quotes
  DROP CONSTRAINT melt_quotes_amountless_sat_unit,
  DROP CONSTRAINT melt_quotes_amountless_invoice,
  DROP COLUMN amountless_amount_msat;
