-- The table of the outbox migration, made again, with each row copied into it under a new uuidv7
-- of the time that the message was sent, as a send made one. So a message keeps its place among
-- the others, to the millisecond, and nothing else: its old id is gone.
ALTER TABLE outbox RENAME TO outbox_serial;

ALTER INDEX outbox_pkey RENAME TO outbox_serial_pkey;

ALTER INDEX outbox_available RENAME TO outbox_serial_available;

CREATE TABLE outbox (
  id uuidv7 CONSTRAINT outbox_pkey PRIMARY KEY,
  address outbox_address NOT NULL,
  payload JSONB NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  attempts non_neg_smallint NOT NULL CONSTRAINT outbox_attempts_max CHECK (attempts <= 12),
  available_at TIMESTAMPTZ NOT NULL,
  claim uuidv7,
  last_error outbox_error,
  dead_at TIMESTAMPTZ,
  CONSTRAINT outbox_state CHECK (
    CASE
      WHEN dead_at IS NOT NULL THEN claim IS NULL AND last_error IS NOT NULL AND attempts > 0
      WHEN claim IS NOT NULL THEN attempts > 0
      WHEN attempts = 0 THEN last_error IS NULL
      WHEN attempts < 12 THEN last_error IS NOT NULL
      ELSE FALSE
    END
  )
);

COMMENT ON TABLE outbox IS
  'A message sent in a write, which a worker hands to its handler after the commit: src/outbox.rs.';

COMMENT ON COLUMN outbox.id IS 'The message''s id, which its handler takes as an idempotency key.';

COMMENT ON COLUMN outbox.attempts IS
  'The claims that the message has had, each a try of its handler.';

COMMENT ON COLUMN outbox.available_at IS
  'When a worker may claim it next: sent, backed off, or the expiry of the claim that holds it.';

COMMENT ON COLUMN outbox.claim IS 'The token of the claim that holds it, NULL when none does.';

COMMENT ON COLUMN outbox.dead_at IS 'When it ran out of tries, after which no worker claims it.';

-- uuidv7 shifts the clock by what it is given, so this is `created_at`'s time.
INSERT INTO outbox
  SELECT uuidv7(created_at - clock_timestamp()), address, payload, created_at, attempts,
         available_at, claim, last_error, dead_at
    FROM outbox_serial;

DROP TABLE outbox_serial;

CREATE INDEX outbox_available ON outbox (available_at) WHERE dead_at IS NULL;

CREATE TRIGGER outbox_message_kept BEFORE UPDATE ON outbox
  FOR EACH ROW EXECUTE FUNCTION outbox_message_kept();

CREATE TRIGGER outbox_notify AFTER INSERT ON outbox
  FOR EACH STATEMENT EXECUTE FUNCTION outbox_notify();
