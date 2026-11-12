-- Each name that was short for a word, in full, as Tiger Style has it (#93): the integer domains
-- `pos_*` and `non_neg_*` as `positive_*` and `non_negative_*`, with `int` as `integer`, which is
-- what Postgres calls the type, and the blind index's `bidx` as `blind_index`. Each column that
-- was named for one of them follows it, and so does each constraint that its name begins. A rename
-- keeps every value and every column of the domain, so the outbox's and key_checks', which
-- migrations that only grow made, change with the rest.
--
-- And each comment that names a Rust path, which the code renamed too: the `db` crate is
-- `database`, and `bidx` is `blind_index`. The migrations before this one keep the names that
-- they had, as a database that ran them ran them so.
--
-- A pod of the release before this one can't run on it, as each statement of its names a column
-- by its old name. So it fails each read and write of a sample, and its boot fails on the key
-- checks, until the rollout replaces it.

ALTER DOMAIN pos_smallint RENAME TO positive_smallint;

ALTER DOMAIN positive_smallint
  RENAME CONSTRAINT pos_smallint_positive TO positive_smallint_positive;

ALTER DOMAIN pos_int RENAME TO positive_integer;

ALTER DOMAIN positive_integer RENAME CONSTRAINT pos_int_positive TO positive_integer_positive;

ALTER DOMAIN pos_bigint RENAME TO positive_bigint;

ALTER DOMAIN positive_bigint RENAME CONSTRAINT pos_bigint_positive TO positive_bigint_positive;

ALTER DOMAIN non_neg_smallint RENAME TO non_negative_smallint;

ALTER DOMAIN non_negative_smallint
  RENAME CONSTRAINT non_neg_smallint_not_negative TO non_negative_smallint_not_negative;

ALTER DOMAIN non_neg_int RENAME TO non_negative_integer;

ALTER DOMAIN non_negative_integer
  RENAME CONSTRAINT non_neg_int_not_negative TO non_negative_integer_not_negative;

ALTER DOMAIN non_neg_bigint RENAME TO non_negative_bigint;

ALTER DOMAIN non_negative_bigint
  RENAME CONSTRAINT non_neg_bigint_not_negative TO non_negative_bigint_not_negative;

ALTER DOMAIN bidx RENAME TO blind_index;

ALTER DOMAIN blind_index RENAME CONSTRAINT bidx_32_bytes TO blind_index_32_bytes;

ALTER TABLE samples RENAME COLUMN pos_smallint TO positive_smallint;

ALTER TABLE samples RENAME COLUMN pos_int TO positive_integer;

ALTER TABLE samples RENAME COLUMN pos_bigint TO positive_bigint;

ALTER TABLE samples RENAME COLUMN non_neg_smallint TO non_negative_smallint;

ALTER TABLE samples RENAME COLUMN non_neg_int TO non_negative_integer;

ALTER TABLE samples RENAME COLUMN non_neg_bigint TO non_negative_bigint;

ALTER TABLE samples RENAME COLUMN secret_bidx TO secret_blind_index;

ALTER TABLE key_checks RENAME COLUMN bidx TO blind_index;

-- Its index too, which the constraint names.
ALTER TABLE samples
  RENAME CONSTRAINT samples_secret_bidx_unique TO samples_secret_blind_index_unique;

COMMENT ON DOMAIN non_empty_text IS
  'Text with at least one character: database::types::NonEmptyText.';

COMMENT ON DOMAIN non_empty_bytea IS 'Bytes, at least one: database::types::NonEmptyBytea.';

COMMENT ON DOMAIN sealed_sensitive IS
  'What seal::Ciphertext<Sensitive> holds, id 1: database::types::SealedBytea<seal::Sensitive>.';

COMMENT ON DOMAIN sealed_regular IS
  'What seal::Ciphertext<Regular> holds, id 2: database::types::SealedBytea<seal::Regular>.';

COMMENT ON DOMAIN blind_index IS 'A blind index, an HMAC-SHA256 tag: database::types::BlindIndex.';

COMMENT ON DOMAIN positive_smallint IS 'A smallint above zero: database::types::PositiveSmallint.';

COMMENT ON DOMAIN positive_integer IS 'An integer above zero: database::types::PositiveInteger.';

COMMENT ON DOMAIN positive_bigint IS 'A bigint above zero: database::types::PositiveBigint.';

COMMENT ON DOMAIN non_negative_smallint IS
  'A smallint of zero or above: database::types::NonNegativeSmallint.';

COMMENT ON DOMAIN non_negative_integer IS
  'An integer of zero or above: database::types::NonNegativeInteger.';

COMMENT ON DOMAIN non_negative_bigint IS
  'A bigint of zero or above: database::types::NonNegativeBigint.';

COMMENT ON DOMAIN tautology IS
  'Only true, the key of a table of one row: database::types::Tautology.';

COMMENT ON DOMAIN uuidv7 IS
  'A uuid of version 7, of the RFC 9562 variant: database::types::Uuidv7.';

COMMENT ON COLUMN samples.secret_blind_index IS
  'The secret''s blind index, lowercased, to find it by: blind_index::SampleSecretLowerBlindIndex.';

COMMENT ON TYPE cron_outcome IS 'How a run of a cron ended: database::queries::cron_runs::Outcome.';

COMMENT ON DOMAIN cron_key IS 'What a cron is known by: database::queries::cron_runs::Key.';

COMMENT ON DOMAIN cron_error IS 'What a run failed with: database::queries::cron_runs::CronError.';

COMMENT ON DOMAIN outbox_address IS
  'Where a message is sent to: database::queries::outbox::Address.';

COMMENT ON DOMAIN outbox_error IS
  'What a message''s handler last failed with: database::queries::outbox::OutboxError.';
