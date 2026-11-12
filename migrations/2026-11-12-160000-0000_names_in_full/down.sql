-- The names before the names_in_full migration, and the comments that named its Rust paths.

ALTER TABLE samples
  RENAME CONSTRAINT samples_secret_blind_index_unique TO samples_secret_bidx_unique;

ALTER TABLE key_checks RENAME COLUMN blind_index TO bidx;

ALTER TABLE samples RENAME COLUMN secret_blind_index TO secret_bidx;

ALTER TABLE samples RENAME COLUMN non_negative_bigint TO non_neg_bigint;

ALTER TABLE samples RENAME COLUMN non_negative_integer TO non_neg_int;

ALTER TABLE samples RENAME COLUMN non_negative_smallint TO non_neg_smallint;

ALTER TABLE samples RENAME COLUMN positive_bigint TO pos_bigint;

ALTER TABLE samples RENAME COLUMN positive_integer TO pos_int;

ALTER TABLE samples RENAME COLUMN positive_smallint TO pos_smallint;

ALTER DOMAIN blind_index RENAME CONSTRAINT blind_index_32_bytes TO bidx_32_bytes;

ALTER DOMAIN blind_index RENAME TO bidx;

ALTER DOMAIN non_negative_bigint
  RENAME CONSTRAINT non_negative_bigint_not_negative TO non_neg_bigint_not_negative;

ALTER DOMAIN non_negative_bigint RENAME TO non_neg_bigint;

ALTER DOMAIN non_negative_integer
  RENAME CONSTRAINT non_negative_integer_not_negative TO non_neg_int_not_negative;

ALTER DOMAIN non_negative_integer RENAME TO non_neg_int;

ALTER DOMAIN non_negative_smallint
  RENAME CONSTRAINT non_negative_smallint_not_negative TO non_neg_smallint_not_negative;

ALTER DOMAIN non_negative_smallint RENAME TO non_neg_smallint;

ALTER DOMAIN positive_bigint RENAME CONSTRAINT positive_bigint_positive TO pos_bigint_positive;

ALTER DOMAIN positive_bigint RENAME TO pos_bigint;

ALTER DOMAIN positive_integer RENAME CONSTRAINT positive_integer_positive TO pos_int_positive;

ALTER DOMAIN positive_integer RENAME TO pos_int;

ALTER DOMAIN positive_smallint
  RENAME CONSTRAINT positive_smallint_positive TO pos_smallint_positive;

ALTER DOMAIN positive_smallint RENAME TO pos_smallint;

COMMENT ON DOMAIN non_empty_text IS 'Text with at least one character: db::types::NonEmptyText.';

COMMENT ON DOMAIN non_empty_bytea IS 'Bytes, at least one: db::types::NonEmptyBytea.';

COMMENT ON DOMAIN sealed_sensitive IS
  'What seal::Ciphertext<Sensitive> holds, id 1: db::types::SealedBytea<seal::Sensitive>.';

COMMENT ON DOMAIN sealed_regular IS
  'What seal::Ciphertext<Regular> holds, id 2: db::types::SealedBytea<seal::Regular>.';

COMMENT ON DOMAIN bidx IS 'A blind index, an HMAC-SHA256 tag: db::types::Bidx.';

COMMENT ON DOMAIN pos_smallint IS 'A smallint above zero: db::types::PosSmallint.';

COMMENT ON DOMAIN pos_int IS 'An integer above zero: db::types::PosInt.';

COMMENT ON DOMAIN pos_bigint IS 'A bigint above zero: db::types::PosBigint.';

COMMENT ON DOMAIN non_neg_smallint IS 'A smallint of zero or above: db::types::NonNegSmallint.';

COMMENT ON DOMAIN non_neg_int IS 'An integer of zero or above: db::types::NonNegInt.';

COMMENT ON DOMAIN non_neg_bigint IS 'A bigint of zero or above: db::types::NonNegBigint.';

COMMENT ON DOMAIN tautology IS 'Only true, the key of a table of one row: db::types::Tautology.';

COMMENT ON DOMAIN uuidv7 IS 'A uuid of version 7, of the RFC 9562 variant: db::types::Uuidv7.';

COMMENT ON COLUMN samples.secret_bidx IS
  'The secret''s blind index, lowercased, for finding a sample by it: bidx::SampleSecretLowerBidx.';

COMMENT ON TYPE cron_outcome IS 'How a run of a cron ended: db::queries::cron_runs::Outcome.';

COMMENT ON DOMAIN cron_key IS 'What a cron is known by: db::queries::cron_runs::Key.';

COMMENT ON DOMAIN cron_error IS 'What a run failed with: db::queries::cron_runs::CronError.';

COMMENT ON DOMAIN outbox_address IS 'Where a message is sent to: db::queries::outbox::Address.';

COMMENT ON DOMAIN outbox_error IS
  'What a message''s handler last failed with: db::queries::outbox::OutboxError.';
