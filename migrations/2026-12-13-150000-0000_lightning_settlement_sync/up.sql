CREATE TABLE lightning_settlement_sync (
  id tautology PRIMARY KEY,
  synced_at TIMESTAMPTZ NOT NULL,
  CONSTRAINT lightning_settlement_sync_synced_at_finite CHECK (isfinite(synced_at))
);
