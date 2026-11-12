-- Where a message is sent to, which names the one handler that takes it: lowercase words, of
-- letters and digits, joined by `-`, of 64 bytes at most: db::queries::outbox::Address and
-- ADDRESS_SIZE_MAX.
CREATE DOMAIN outbox_address AS TEXT
  CONSTRAINT outbox_address_words CHECK (
    VALUE ~ '^[a-z0-9]+(-[a-z0-9]+)*$' AND octet_length(VALUE) <= 64
  );

COMMENT ON DOMAIN outbox_address IS 'Where a message is sent to: db::queries::outbox::Address.';

-- What a message's handler last failed with, of 1024 bytes at most, as the worker cuts it:
-- db::queries::outbox::OutboxError and ERROR_SIZE_MAX.
CREATE DOMAIN outbox_error AS non_empty_text
  CONSTRAINT outbox_error_size CHECK (octet_length(VALUE) <= 1024);

COMMENT ON DOMAIN outbox_error IS
  'What a message''s handler last failed with: db::queries::outbox::OutboxError.';

-- The outbox: a message that a write sent, in its own transaction, for a worker to hand to the
-- message's handler once that write has committed. A row is a message that no handler has finished
-- with yet, or one that ran out of tries, which stays dead: a handled message is deleted. Each time
-- is a transaction's, as the code gives it, and no column has a DEFAULT. The worker is in
-- src/outbox.rs, and the queries in db/src/queries/outbox.rs say how a row is claimed, finished
-- and put back.
CREATE TABLE outbox (
  -- Made by the send, at its transaction's time. The handler gets it, as the key that makes a call
  -- outside idempotent.
  id uuidv7 CONSTRAINT outbox_pkey PRIMARY KEY,
  address outbox_address NOT NULL,
  -- The message's own type, as JSON. It travels here and never in the notification, which holds
  -- 8000 bytes at most. The send holds it to 64 KiB of JSON, db::queries::outbox::PAYLOAD_SIZE_MAX,
  -- and the table doesn't, as how big a jsonb is differs from how big its text is, by more than any
  -- factor: 1e300 is 5 bytes of JSON, and 301 of jsonb's text.
  payload JSONB NOT NULL,
  created_at TIMESTAMPTZ NOT NULL,
  -- The claims that it has had. A claim counts, so a message whose handler kills its pod each time
  -- ends dead, as do the others, and doesn't take every pod down in turn for good. 12 at most,
  -- db::queries::outbox::TRIES_MAX, as a claim takes only a message with a try left, and reading a
  -- claim asserts the same.
  attempts non_neg_smallint NOT NULL CONSTRAINT outbox_attempts_max CHECK (attempts <= 12),
  -- When a worker may claim it next: as it is sent, then, after a failure, the end of its backoff,
  -- and while it is claimed, the claim's expiry, past which another worker takes it. One column for
  -- the three, so that the next to claim is the first of one index.
  available_at TIMESTAMPTZ NOT NULL,
  -- The token of the claim that holds it, new with each claim, and NULL once its worker gives it
  -- back. A worker finishes or puts back only the message that still holds its own token, so one
  -- whose claim expired, and passed to another, can't touch it.
  claim uuidv7,
  last_error outbox_error,
  -- When it ran out of tries, after which nothing claims it.
  dead_at TIMESTAMPTZ,
  -- Dead, with no claim and the error that ended it, claimed, never tried, with no error, or put
  -- back, with the error that put it back and a try left. Each case is named, and ELSE refuses what
  -- none of them is. Each case's test is of IS NULL or of attempts, which is never NULL, so a NULL
  -- can't pass the CHECK.
  --
  -- Put back on its last try, a message would be claimed by nothing, as no try is left it, and
  -- buried by nothing, as no claim of its expires, and yet be the next due, so that each worker
  -- would claim again at once, for good. After its last try a message is dead, or claimed until
  -- its claim is buried: 12, as db::queries::outbox::TRIES_MAX, which a test holds.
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

-- The messages that a worker may claim, the first due first, which a claim reads a batch of, and
-- the worker's next wake the first of, so that neither reads the table, nor the dead.
CREATE INDEX outbox_available ON outbox (available_at) WHERE dead_at IS NULL;

-- A message is what was sent, and stays so: its id, address, payload and time never change, nor
-- does a dead message at all, and its attempts count its claims: one more with each new token, and
-- none with any other change, so that no claim goes uncounted, nor a try unclaimed, and a claim's
-- token stays the newest. Every column but the claim's state is compared, so a column added later
-- is held too. It doesn't hold against a DELETE, which is how a handled message goes, a TRUNCATE,
-- or the owner disabling it.
CREATE FUNCTION outbox_message_kept() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.dead_at IS NULL
     AND NEW.attempts
       = OLD.attempts + (NEW.claim IS NOT NULL AND NEW.claim IS DISTINCT FROM OLD.claim)::int
     AND to_jsonb(NEW) - ARRAY['attempts', 'available_at', 'claim', 'last_error', 'dead_at']
       = to_jsonb(OLD) - ARRAY['attempts', 'available_at', 'claim', 'last_error', 'dead_at'] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'a message keeps what was sent, and a dead one changes no more'
    USING ERRCODE = 'check_violation', CONSTRAINT = 'outbox_message_kept';
END
$$;

CREATE TRIGGER outbox_message_kept BEFORE UPDATE ON outbox
  FOR EACH ROW EXECUTE FUNCTION outbox_message_kept();

-- The wake-up: each statement that sends a message notifies the channel `outbox`, so that no
-- caller can forget it, and a batch wakes a worker once. Postgres delivers it at the commit, drops
-- it with a rollback, and folds the identical ones of a transaction into one, so it carries no
-- payload: the worker reads the rows. A listener that wasn't listening misses it, so the worker
-- polls as well.
CREATE FUNCTION outbox_notify() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  PERFORM pg_notify('outbox', '');
  RETURN NULL;
END
$$;

CREATE TRIGGER outbox_notify AFTER INSERT ON outbox
  FOR EACH STATEMENT EXECUTE FUNCTION outbox_notify();
