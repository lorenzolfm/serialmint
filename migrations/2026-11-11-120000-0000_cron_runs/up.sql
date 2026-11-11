-- How a run of a cron ended: db::queries::cron_runs::Outcome. `failure` is an error that the job
-- returned, a panic, or its timeout. `interrupted` is a run that its own pod ended with work left:
-- a job that the stop cut short, or a slot claimed as the drain began. `abandoned` is a run that
-- another pod, or the prune, closed as overdue, as its own pod died or lost the answer to its
-- claim's COMMIT, or that a person closed, once its pod was known gone.
CREATE TYPE cron_outcome AS ENUM ('success', 'failure', 'interrupted', 'abandoned');

COMMENT ON TYPE cron_outcome IS 'How a run of a cron ended: db::queries::cron_runs::Outcome.';

-- What a cron is known by: lowercase words, of letters and digits, joined by `-`, of 64 bytes at
-- most: db::queries::cron_runs::Key and KEY_SIZE_MAX.
CREATE DOMAIN cron_key AS TEXT
  CONSTRAINT cron_key_words CHECK (
    VALUE ~ '^[a-z0-9]+(-[a-z0-9]+)*$' AND octet_length(VALUE) <= 64
  );

COMMENT ON DOMAIN cron_key IS 'What a cron is known by: db::queries::cron_runs::Key.';

-- What a run failed with, of 1024 bytes at most, as the scheduler cuts it:
-- db::queries::cron_runs::CronError and ERROR_SIZE_MAX.
CREATE DOMAIN cron_error AS non_empty_text
  CONSTRAINT cron_error_size CHECK (octet_length(VALUE) <= 1024);

COMMENT ON DOMAIN cron_error IS 'What a run failed with: db::queries::cron_runs::CronError.';

-- A run of a cron: one row for each occurrence that a pod claimed. The primary key holds each
-- occurrence, its slot, to one run, and cron_runs_one_open holds each key to one run that hasn't
-- finished, so that two pods never run one occurrence, nor two occurrences of one cron at once.
-- Each time is a transaction's, as the code gives it, and no column has a DEFAULT. The scheduler is
-- in src/cron.rs, and says how a slot is claimed.
CREATE TABLE cron_runs (
  -- What a prune deletes a batch of runs by: the primary key is of two columns, and the code names
  -- a batch by one. Unique, so that a batch of ids is as many runs.
  id BIGINT GENERATED ALWAYS AS IDENTITY CONSTRAINT cron_runs_id_unique UNIQUE,
  key cron_key NOT NULL,
  -- The cron's interval, of whole milliseconds, a week at most:
  -- db::queries::cron_runs::Interval.
  interval_ms pos_int NOT NULL CONSTRAINT cron_runs_interval_max CHECK (interval_ms <= 604800000),
  slot TIMESTAMPTZ NOT NULL,
  started_at TIMESTAMPTZ NOT NULL,
  deadline TIMESTAMPTZ NOT NULL,
  finished_at TIMESTAMPTZ,
  outcome cron_outcome,
  error cron_error,
  CONSTRAINT cron_runs_pkey PRIMARY KEY (key, slot),
  -- The slot is the start of the interval that started_at falls in, counted from the Unix epoch,
  -- so that the slot of each occurrence is one time, and a run of a slot that no interval starts
  -- can't let the occurrence run again under the slot that does. EXTRACT gives a numeric, which
  -- holds the microseconds exactly.
  CONSTRAINT cron_runs_started_in_slot CHECK (
    started_at >= slot
    AND started_at < slot + interval_ms * INTERVAL '1 millisecond'
    AND (EXTRACT(EPOCH FROM slot) * 1000) % interval_ms = 0
  ),
  -- started_at plus the cron's timeout, which is never none.
  CONSTRAINT cron_runs_deadline_after_start CHECK (deadline > started_at),
  -- Open, with neither an outcome nor an error, or finished, with an outcome, and an error exactly
  -- when the outcome is a failure. Each case is named, and ELSE refuses an outcome that a later
  -- migration adds with no case of its own here. Each case's test is of IS NULL, which is never
  -- NULL, so a NULL can't pass the CHECK. `interrupted` is a pod's own end, so finished within
  -- OVERDUE_AFTER, 60 s, of its deadline: a run past its deadline ends as its timeout's failure,
  -- and its end is written in less than the margin. A late one is refused, as a person who closes
  -- a stuck run past that as `interrupted`, or a pod that thawed from a freeze past it, would write
  -- it: such a run is `abandoned`. db/tests/schema.rs holds the 60 s to OVERDUE_AFTER.
  CONSTRAINT cron_runs_state CHECK (
    CASE
      WHEN outcome IS NULL THEN finished_at IS NULL AND error IS NULL
      WHEN outcome = 'failure' THEN finished_at IS NOT NULL AND error IS NOT NULL
      WHEN outcome = 'interrupted'
        THEN finished_at IS NOT NULL AND error IS NULL
          AND finished_at <= deadline + INTERVAL '60 seconds'
      WHEN outcome IN ('success', 'abandoned') THEN finished_at IS NOT NULL AND error IS NULL
      ELSE FALSE
    END
  )
);

COMMENT ON TABLE cron_runs IS
  'A run of a cron, one for each occurrence that a pod claimed: src/cron.rs.';

COMMENT ON COLUMN cron_runs.interval_ms IS
  'The interval of the cron that claimed the run, in milliseconds, which the slot starts one of.';

COMMENT ON COLUMN cron_runs.slot IS
  'The start of the interval that the run is the occurrence of, counted from the Unix epoch.';

COMMENT ON COLUMN cron_runs.deadline IS
  'started_at plus the cron''s timeout, past which no live pod still runs it.';

COMMENT ON COLUMN cron_runs.error IS 'What the job failed with, for a failure, and NULL otherwise.';

-- One run of a key open at most: a claim while one is open inserts nothing, so a run that outlasts
-- its interval makes the next slot skip, and the two never overlap.
CREATE UNIQUE INDEX cron_runs_one_open ON cron_runs (key) WHERE finished_at IS NULL;

-- The finished runs, oldest first, which a prune deletes in batches of, so that a batch reads the
-- runs that it deletes, and not the whole table.
CREATE INDEX cron_runs_finished ON cron_runs (finished_at) WHERE finished_at IS NOT NULL;

-- A run changes once: its end sets finished_at, outcome and error, and no column else, and after
-- that nothing changes it. Every other column is compared, so a column added later is held too. It
-- doesn't hold against a DELETE, which is how the prune removes a run, a TRUNCATE, or the owner
-- disabling it. finished_at isn't held to be after started_at: the two come from two transactions,
-- often of two pods, and a clock that steps back between them would make a valid end fail.
CREATE FUNCTION cron_runs_finish_once() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.finished_at IS NULL AND NEW.finished_at IS NOT NULL
     AND to_jsonb(NEW) - ARRAY['finished_at', 'outcome', 'error']
       = to_jsonb(OLD) - ARRAY['finished_at', 'outcome', 'error'] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'a cron run changes only when it finishes, once'
    USING ERRCODE = 'check_violation', CONSTRAINT = 'cron_runs_finish_once';
END
$$;

CREATE TRIGGER cron_runs_finish_once BEFORE UPDATE ON cron_runs
  FOR EACH ROW EXECUTE FUNCTION cron_runs_finish_once();

-- The archived samples, oldest first, which the cron `purge-archived-samples` deletes in batches
-- of, so that a batch reads the samples that it deletes, and not the whole table: under
-- SERIALIZABLE, a read of the whole table conflicts with each write to it at the time.
CREATE INDEX samples_archived_at ON samples (archived_at) WHERE archived_at IS NOT NULL;
