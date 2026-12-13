CREATE DOMAIN non_empty_bytea AS BYTEA
  CONSTRAINT non_empty_bytea_not_empty CHECK (LENGTH(VALUE) > 0);

CREATE TABLE samples (
  id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  public_id uuidv7 NOT NULL CONSTRAINT samples_public_id_unique UNIQUE,
  created_at TIMESTAMPTZ NOT NULL,
  archived_at TIMESTAMPTZ,
  secret sealed_sensitive NOT NULL,
  secret_blind_index blind_index CONSTRAINT samples_secret_bidx_not_null NOT NULL
    CONSTRAINT samples_secret_blind_index_unique UNIQUE,
  note sealed_regular,
  non_empty_text non_empty_text NOT NULL,
  non_empty_bytea non_empty_bytea NOT NULL,
  positive_smallint positive_smallint CONSTRAINT samples_pos_smallint_not_null NOT NULL,
  positive_integer positive_integer CONSTRAINT samples_pos_int_not_null NOT NULL,
  positive_bigint positive_bigint CONSTRAINT samples_pos_bigint_not_null NOT NULL,
  non_negative_smallint non_negative_smallint
    CONSTRAINT samples_non_neg_smallint_not_null NOT NULL,
  non_negative_integer non_negative_integer CONSTRAINT samples_non_neg_int_not_null NOT NULL,
  non_negative_bigint non_negative_bigint CONSTRAINT samples_non_neg_bigint_not_null NOT NULL,
  tautology tautology NOT NULL,
  uuidv7 uuidv7 NOT NULL,
  CONSTRAINT samples_public_id_of_created_at CHECK (
    created_at >= uuid_extract_timestamp(public_id)
    AND created_at < uuid_extract_timestamp(public_id) + INTERVAL '1 millisecond'
  ),
  CONSTRAINT samples_archived_after_created CHECK (archived_at >= created_at)
);

CREATE INDEX samples_archived_at ON samples (archived_at) WHERE archived_at IS NOT NULL;
