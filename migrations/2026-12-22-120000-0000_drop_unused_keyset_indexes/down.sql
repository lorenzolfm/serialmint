CREATE INDEX proofs_keyset_id ON proofs (keyset_id);

CREATE INDEX blind_signatures_keyset_id ON blind_signatures (keyset_id);

CREATE INDEX melt_change_outputs_keyset_id ON melt_change_outputs (keyset_id);

CREATE INDEX blind_signatures_keyset_amount
  ON blind_signatures (keyset_id) INCLUDE (amount);

CREATE INDEX proofs_keyset_spent_amount
  ON proofs (keyset_id) INCLUDE (amount) WHERE spent_at IS NOT NULL;
