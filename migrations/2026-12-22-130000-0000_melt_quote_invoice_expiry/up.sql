ALTER TABLE melt_quotes
  ADD COLUMN invoice_expires_at TIMESTAMPTZ,
  ADD CONSTRAINT melt_quotes_invoice_expires_at_finite CHECK (
    invoice_expires_at IS NULL OR isfinite(invoice_expires_at)
  );
