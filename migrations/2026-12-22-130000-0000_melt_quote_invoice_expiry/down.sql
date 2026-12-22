ALTER TABLE melt_quotes
  DROP CONSTRAINT melt_quotes_invoice_expires_at_or_after_quote,
  DROP CONSTRAINT melt_quotes_invoice_expires_at_finite,
  DROP COLUMN invoice_expires_at;
