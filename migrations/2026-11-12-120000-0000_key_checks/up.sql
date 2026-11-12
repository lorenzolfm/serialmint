-- What the keys were at the first boot after this migration: a fixed value sealed under each
-- class's key, and a fixed tag under BIDX_KEY. Every boot after it opens each value and makes the
-- tag again, and one whose keys don't give them back stops before it seals or tags anything, so a
-- changed key is a boot that fails, and never rows under two keys of one id that nothing tells
-- apart, nor a second sample with a secret whose first one's tag is under the old key. The boot
-- writes the row, as Postgres has no key to make it with, and the migration can't. One row, as its
-- id is a tautology. Rows written before the first boot are held to nothing here.
CREATE TABLE key_checks (
  id tautology PRIMARY KEY,
  -- When the first boot recorded the keys, at its transaction's time.
  created_at TIMESTAMPTZ NOT NULL,
  -- Under the key of sensitive data, seal::KeyId::Sensitive, whose id is 1, as samples.secret.
  sensitive sealed_bytea NOT NULL CONSTRAINT key_checks_sensitive CHECK (
    SUBSTRING(sensitive FROM 1 FOR 2) = '\x0001'::bytea
  ),
  -- Under the key of regular data, seal::KeyId::Regular, whose id is 2.
  regular sealed_bytea NOT NULL CONSTRAINT key_checks_regular CHECK (
    SUBSTRING(regular FROM 1 FOR 2) = '\x0002'::bytea
  ),
  -- bidx::KeyCheckBidx, the tag of a value that no secret is.
  bidx bidx NOT NULL
);

COMMENT ON TABLE key_checks IS
  'What the keys were at the first boot, which every boot after holds its own to: src/keys.rs.';

-- Written once. A row changed or deleted would let a boot record, or match, whatever keys it has.
-- It doesn't hold against the owner disabling it, nor against a database restored without it.
CREATE FUNCTION key_checks_fixed() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'the key checks are written once, by the first boot'
    USING ERRCODE = 'check_violation', CONSTRAINT = 'key_checks_fixed';
END
$$;

CREATE TRIGGER key_checks_fixed BEFORE UPDATE OR DELETE ON key_checks
  FOR EACH ROW EXECUTE FUNCTION key_checks_fixed();

CREATE TRIGGER key_checks_fixed_truncate BEFORE TRUNCATE ON key_checks
  FOR EACH STATEMENT EXECUTE FUNCTION key_checks_fixed();
