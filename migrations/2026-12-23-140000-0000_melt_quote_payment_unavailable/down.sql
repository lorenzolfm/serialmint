ALTER TABLE melt_quotes
  DROP CONSTRAINT melt_quotes_payment_unavailable_version_reached,
  DROP COLUMN payment_unavailable_version;
