CREATE TABLE lightning_node (
  id tautology PRIMARY KEY,
  identity_pubkey cashu_point NOT NULL,
  bound_at TIMESTAMPTZ NOT NULL,
  CONSTRAINT lightning_node_bound_at_finite CHECK (isfinite(bound_at))
);
