ALTER TABLE melt_quotes
  ALTER COLUMN request SET NOT NULL,
  DROP COLUMN mpp_request,
  DROP COLUMN mpp_amount_msat;
