ALTER TABLE melt_quotes
  ADD COLUMN payment_unavailable_version non_negative_integer,
  ADD CONSTRAINT melt_quotes_payment_unavailable_version_reached CHECK (
    payment_unavailable_version IS NULL
    OR (payment_unavailable_version > 0 AND payment_unavailable_version <= state_version)
  );
