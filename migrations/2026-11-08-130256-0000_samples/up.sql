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

-- Each column is named for its domain, as the table is there to hold one of each.
CREATE TABLE samples (
  id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  non_empty_text non_empty_text NOT NULL,
  non_empty_bytea non_empty_bytea NOT NULL,
  pos_smallint pos_smallint NOT NULL,
  pos_int pos_int NOT NULL,
  pos_bigint pos_bigint NOT NULL,
  non_neg_smallint non_neg_smallint NOT NULL,
  non_neg_int non_neg_int NOT NULL,
  non_neg_bigint non_neg_bigint NOT NULL,
  tautology tautology NOT NULL,
  uuidv7 uuidv7 NOT NULL
);

COMMENT ON TABLE samples IS 'A value of each domain, which a copy follows and then deletes.';
