CREATE TABLE unmatched_settled_invoices (
  payment_hash sha256 PRIMARY KEY,
  amount_paid positive_bigint NOT NULL,
  settle_index positive_bigint NOT NULL
    CONSTRAINT unmatched_settled_invoices_settle_index_unique UNIQUE,
  recorded_at TIMESTAMPTZ NOT NULL,
  CONSTRAINT unmatched_settled_invoices_recorded_at_finite CHECK (isfinite(recorded_at))
);
