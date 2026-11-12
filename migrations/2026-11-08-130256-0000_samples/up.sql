-- One domain for each rule that db::types holds, and a table with a column of each, which a copy
-- follows and then deletes. Each lets NULL through, as a domain does, so each column says NOT NULL.
-- Each CHECK is named, so that a test can drop it and store a row that breaks it.

-- Text with at least one character: db::types::NonEmptyText. Postgres can't store a NUL in text at
-- all, so this needs no rule for one.
CREATE DOMAIN non_empty_text AS TEXT
  CONSTRAINT non_empty_text_not_empty CHECK (LENGTH(VALUE) > 0);

COMMENT ON DOMAIN non_empty_text IS 'Text with at least one character: db::types::NonEmptyText.';

-- Bytes, at least one: db::types::NonEmptyBytea. A NUL is a byte like any other here, where text
-- can't hold one.
CREATE DOMAIN non_empty_bytea AS BYTEA
  CONSTRAINT non_empty_bytea_not_empty CHECK (LENGTH(VALUE) > 0);

COMMENT ON DOMAIN non_empty_bytea IS 'Bytes, at least one: db::types::NonEmptyBytea.';

-- What seal::Ciphertext holds: db::types::SealedBytea. A key's id, two bytes, a nonce of 12, at
-- least one sealed byte and a tag of 16, so more than 30 bytes. Every id is under 256, so its first
-- byte is a NUL, and no text that Postgres converts to bytes starts with one, as text can't hold a
-- NUL: so a value written in the clear is refused. Sealed bytes and others of that shape look the
-- same here, as only a key tells them apart. SUBSTRING and not get_byte, which fails on no bytes,
-- as Postgres doesn't promise to check the length first.
CREATE DOMAIN sealed_bytea AS BYTEA CONSTRAINT sealed_bytea_sealed CHECK (
  LENGTH(VALUE) > 30 AND SUBSTRING(VALUE FROM 1 FOR 1) = '\x00'::bytea
);

COMMENT ON DOMAIN sealed_bytea IS 'What seal::Ciphertext holds, of any class.';

-- A sealed_bytea of one class, which a column of that class is of, so that its class is its type:
-- no column can leave the class out, and diesel prints each as a SQL type of its own, which
-- db::types::SealedBytea of that class and no other reads and writes. A value of another class
-- would be under a key that isn't its own, and open all the same. Each id as seal::KeyId says.
CREATE DOMAIN sealed_sensitive AS sealed_bytea CONSTRAINT sealed_sensitive_class CHECK (
  SUBSTRING(VALUE FROM 1 FOR 2) = '\x0001'::bytea
);

COMMENT ON DOMAIN sealed_sensitive IS
  'What seal::Ciphertext<Sensitive> holds, id 1: db::types::SealedBytea<seal::Sensitive>.';

CREATE DOMAIN sealed_regular AS sealed_bytea CONSTRAINT sealed_regular_class CHECK (
  SUBSTRING(VALUE FROM 1 FOR 2) = '\x0002'::bytea
);

COMMENT ON DOMAIN sealed_regular IS
  'What seal::Ciphertext<Regular> holds, id 2: db::types::SealedBytea<seal::Regular>.';

-- What a bidx tag holds, an HMAC-SHA256 of 32 bytes: db::types::Bidx. Exactly 32, so a column of
-- tags holds no short tag and no stray ciphertext, which is always longer. Tags and other bytes of
-- that length look the same here, as only the key tells them apart.
CREATE DOMAIN bidx AS BYTEA CONSTRAINT bidx_32_bytes CHECK (LENGTH(VALUE) = 32);

COMMENT ON DOMAIN bidx IS 'A blind index, an HMAC-SHA256 tag: db::types::Bidx.';

-- Above zero, at each width: db::types::PosSmallint, PosInt and PosBigint.
CREATE DOMAIN pos_smallint AS SMALLINT CONSTRAINT pos_smallint_positive CHECK (VALUE > 0);

CREATE DOMAIN pos_int AS INTEGER CONSTRAINT pos_int_positive CHECK (VALUE > 0);

CREATE DOMAIN pos_bigint AS BIGINT CONSTRAINT pos_bigint_positive CHECK (VALUE > 0);

COMMENT ON DOMAIN pos_smallint IS 'A smallint above zero: db::types::PosSmallint.';

COMMENT ON DOMAIN pos_int IS 'An integer above zero: db::types::PosInt.';

COMMENT ON DOMAIN pos_bigint IS 'A bigint above zero: db::types::PosBigint.';

-- Zero or above, at each width: db::types::NonNegSmallint, NonNegInt and NonNegBigint.
CREATE DOMAIN non_neg_smallint AS SMALLINT
  CONSTRAINT non_neg_smallint_not_negative CHECK (VALUE >= 0);

CREATE DOMAIN non_neg_int AS INTEGER CONSTRAINT non_neg_int_not_negative CHECK (VALUE >= 0);

CREATE DOMAIN non_neg_bigint AS BIGINT CONSTRAINT non_neg_bigint_not_negative CHECK (VALUE >= 0);

COMMENT ON DOMAIN non_neg_smallint IS 'A smallint of zero or above: db::types::NonNegSmallint.';

COMMENT ON DOMAIN non_neg_int IS 'An integer of zero or above: db::types::NonNegInt.';

COMMENT ON DOMAIN non_neg_bigint IS 'A bigint of zero or above: db::types::NonNegBigint.';

-- Only true, so a table whose primary key is one holds one row at most: db::types::Tautology.
CREATE DOMAIN tautology AS BOOLEAN CONSTRAINT tautology_true CHECK (VALUE);

COMMENT ON DOMAIN tautology IS 'Only true, the key of a table of one row: db::types::Tautology.';

-- A uuid of version 7, as RFC 9562 has it: db::types::Uuidv7. uuid_extract_version is NULL for a
-- uuid of another variant, and a CHECK passes on NULL, so `= 7` would let one through. IS NOT
-- DISTINCT FROM refuses it, and a NULL value too, hence the first clause, as NULL is the column's
-- to refuse.
CREATE DOMAIN uuidv7 AS UUID CONSTRAINT uuidv7_version_7 CHECK (
  VALUE IS NULL OR uuid_extract_version(VALUE) IS NOT DISTINCT FROM 7
);

COMMENT ON DOMAIN uuidv7 IS 'A uuid of version 7, of the RFC 9562 variant: db::types::Uuidv7.';

-- A sample: the example of every domain and of one feature through every layer, which a copy
-- follows and then deletes. One write makes a sample, three reads find one by its public id or by
-- its secret, or a page of them, and one state change, archive, is refused when the sample is
-- archived already. Each column after note is named for its domain, as the table is there to hold
-- one of each. Each time is the writing transaction's, as the code gives it, and no column has
-- a DEFAULT.
CREATE TABLE samples (
  id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  public_id uuidv7 NOT NULL CONSTRAINT samples_public_id_unique UNIQUE,
  created_at TIMESTAMPTZ NOT NULL,
  archived_at TIMESTAMPTZ,
  -- Under the key of sensitive data, as db::queries::samples::SecretClass says.
  secret sealed_sensitive NOT NULL,
  -- The tag of the secret, lowercased, bidx::SampleSecretLowerBidx, as
  -- db::queries::samples::SecretBidx says: what a sample is found by its secret through, as the
  -- secret's own bytes differ each time it is sealed. Unique, so two samples never hold one secret,
  -- in any case.
  secret_bidx bidx NOT NULL CONSTRAINT samples_secret_bidx_unique UNIQUE,
  -- Optional, and NULL where the client gave none, never a ciphertext of nothing. Under the key of
  -- regular data, as db::queries::samples::NoteClass says, and sealed beside the secret in one
  -- call, each with a nonce of its own.
  note sealed_regular,
  non_empty_text non_empty_text NOT NULL,
  non_empty_bytea non_empty_bytea NOT NULL,
  pos_smallint pos_smallint NOT NULL,
  pos_int pos_int NOT NULL,
  pos_bigint pos_bigint NOT NULL,
  non_neg_smallint non_neg_smallint NOT NULL,
  non_neg_int non_neg_int NOT NULL,
  non_neg_bigint non_neg_bigint NOT NULL,
  tautology tautology NOT NULL,
  uuidv7 uuidv7 NOT NULL,
  -- The public id starts with created_at's millisecond, as db::types::Uuidv7::new makes it, so a
  -- list in the order of public ids is in the order the samples were made in. Both round down: the
  -- uuid to its millisecond, and created_at, in microseconds, lies within it.
  CONSTRAINT samples_public_id_of_created_at CHECK (
    created_at >= uuid_extract_timestamp(public_id)
    AND created_at < uuid_extract_timestamp(public_id) + INTERVAL '1 millisecond'
  )
);

COMMENT ON TABLE samples IS
  'A value of each domain, the example of one feature, which a copy follows and then deletes.';

COMMENT ON COLUMN samples.public_id IS
  'What a client knows the sample by, made by the server. id never leaves the server.';

COMMENT ON COLUMN samples.archived_at IS
  'When the sample was archived, NULL until then. samples_archive_once lets it be set once.';

COMMENT ON COLUMN samples.secret IS
  'Sealed by the seal crate, of class Sensitive, and never the value: seal::Ciphertext.';

COMMENT ON COLUMN samples.note IS
  'Sealed by the seal crate, of class Regular, or NULL where there is none: seal::Ciphertext.';

COMMENT ON COLUMN samples.secret_bidx IS
  'The secret''s blind index, lowercased, for finding a sample by it: bidx::SampleSecretLowerBidx.';

-- A sample changes once: archiving it sets archived_at, and no column else, and after that nothing
-- changes it. Every column but archived_at is compared, so a column added later is held too. It
-- doesn't hold against a DELETE, a TRUNCATE, or the owner disabling it. archived_at isn't held to
-- be after created_at: the two come from two transactions, and a clock that steps back between
-- them would make a valid archive fail.
CREATE FUNCTION samples_archive_once() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.archived_at IS NULL AND NEW.archived_at IS NOT NULL
     AND to_jsonb(NEW) - 'archived_at' = to_jsonb(OLD) - 'archived_at' THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'a sample changes only when it is archived, once'
    USING ERRCODE = 'check_violation', CONSTRAINT = 'samples_archive_once';
END
$$;

CREATE TRIGGER samples_archive_once BEFORE UPDATE ON samples
  FOR EACH ROW EXECUTE FUNCTION samples_archive_once();
