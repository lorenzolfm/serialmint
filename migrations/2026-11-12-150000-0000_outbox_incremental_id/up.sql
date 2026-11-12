-- Each message's id from a sequence, in place of the uuidv7 that the send made: so the id that a
-- send gives back is greater than every one given before it, and ids read in the order that their
-- messages were sent. It only grows, with gaps: a send that rolls back, or an attempt that a retry
-- replaces, has taken its number all the same, as a sequence is never rolled back. Without gaps,
-- each two sends at once would fail each other to serialize, on the one counter that both write.
--
-- The table is made again, so that `id` stays its first column, and its rows are copied into it,
-- numbered in the order that they were sent, from 1, with the sequence past the last. What is
-- dead, claimed or put back stays so, under its new id. Nothing else holds a message's id: a
-- handler that keeps one, such as in a log, has one that no longer names the message.
--
-- A pod of the release before this one can't run on it, as it writes a uuid into `id`, and reads
-- one back. So it sends nothing, and the write that sends fails, until the rollout replaces it.
ALTER TABLE outbox RENAME TO outbox_uuid;

ALTER INDEX outbox_pkey RENAME TO outbox_uuid_pkey;

ALTER INDEX outbox_available RENAME TO outbox_uuid_available;

-- The outbox: a message that a write sent, in its own transaction, for a worker to hand to the
-- message's handler once that write has committed. A row is a message that no handler has finished
-- with yet, or one that ran out of tries, which stays dead: a handled message is deleted. Each time
-- is a transaction's, as the code gives it, and no column has a DEFAULT. The worker is in
-- src/outbox.rs, and the queries in db/src/queries/outbox.rs say how a row is claimed, finished
-- and put back.
CREATE TABLE outbox (
  -- The database's, from the sequence, as the send's row is written, and never the code's: an
  -- INSERT or an UPDATE that names one is refused. Each is greater than every one given before it.
  -- The handler gets it, the same each time it is handled.
  id BIGINT GENERATED ALWAYS AS IDENTITY CONSTRAINT outbox_pkey PRIMARY KEY,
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

COMMENT ON COLUMN outbox.id IS
  'The message''s id, from a sequence, so greater than every one before it: its handler gets it.';

COMMENT ON COLUMN outbox.attempts IS
  'The claims that the message has had, each a try of its handler.';

COMMENT ON COLUMN outbox.available_at IS
  'When a worker may claim it next: sent, backed off, or the expiry of the claim that holds it.';

COMMENT ON COLUMN outbox.claim IS 'The token of the claim that holds it, NULL when none does.';

COMMENT ON COLUMN outbox.dead_at IS 'When it ran out of tries, after which no worker claims it.';

-- In the order that they were sent: by their time, then by their uuidv7, which a send of the
-- release before this one made at that time. Before the triggers, so that the copy wakes nobody.
INSERT INTO outbox OVERRIDING SYSTEM VALUE
  SELECT row_number() OVER (ORDER BY created_at, id), address, payload, created_at, attempts,
         available_at, claim, last_error, dead_at
    FROM outbox_uuid;

-- The next send's id, past each copied one: 1 when nothing was copied.
SELECT setval(pg_get_serial_sequence('outbox', 'id'), count(*) + 1, FALSE) FROM outbox;

DROP TABLE outbox_uuid;

-- The messages that a worker may claim, the first due first, which a claim reads a batch of, and
-- the worker's next wake the first of, so that neither reads the table, nor the dead.
CREATE INDEX outbox_available ON outbox (available_at) WHERE dead_at IS NULL;

-- As the outbox migration's, whose functions they run, and which dropped with the old table.
CREATE TRIGGER outbox_message_kept BEFORE UPDATE ON outbox
  FOR EACH ROW EXECUTE FUNCTION outbox_message_kept();

CREATE TRIGGER outbox_notify AFTER INSERT ON outbox
  FOR EACH STATEMENT EXECUTE FUNCTION outbox_notify();
