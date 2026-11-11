//! What the schema refuses, with no Rust type in the way: SQL written out, as `psql`, another
//! service or a later migration would send it. Each is refused for its own reason, the SQLSTATE
//! that the rule gives, so that one refused for some other reason, such as a typo, fails.

use db::testing::Database;
use tokio_postgres::{Client, NoTls, error::SqlState};

/// What each statement starts from: one row of each table. Its secret is in the shape of a
/// ciphertext of class Sensitive, id 1, with nothing that a key sealed, and its tag 32 bytes that
/// no key made.
const FIXTURES: &str = "
    INSERT INTO samples (
      public_id, created_at, non_empty_text, non_empty_bytea, pos_smallint, pos_int, pos_bigint,
      non_neg_smallint, non_neg_int, non_neg_bigint, tautology, uuidv7, secret, secret_bidx
    ) VALUES (
      '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00', 'a', '\\x00', 1, 1, 1, 0,
      0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b', decode(rpad('0001', 62, '0'), 'hex'),
      decode(repeat('01', 32), 'hex')
    )";

/// Each with what it breaks, and the SQLSTATE of that rule.
const REFUSALS: &[(&str, &str, SqlState)] = &[
    (
        "a sample with empty text",
        "UPDATE samples SET non_empty_text = ''",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample with no bytes",
        "UPDATE samples SET non_empty_bytea = ''",
        SqlState::CHECK_VIOLATION,
    ),
    ("a sample with no secret", "UPDATE samples SET secret = ''", SqlState::CHECK_VIOLATION),
    (
        "a sample's secret no longer than an id, a nonce and a tag",
        "UPDATE samples SET secret = decode(rpad('0001', 60, '0'), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    // Long enough to be a ciphertext, so that only the first byte refuses it.
    (
        "a sample's secret in the clear",
        "UPDATE samples SET secret = convert_to('123.456.789-09, of someone in São Paulo', 'UTF8')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret of a class other than Sensitive",
        "UPDATE samples SET secret = decode(rpad('0002', 62, '0'), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret_bidx of 31 bytes",
        "UPDATE samples SET secret_bidx = decode(repeat('01', 31), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret_bidx of 33 bytes",
        "UPDATE samples SET secret_bidx = decode(repeat('01', 33), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's pos_smallint at zero",
        "UPDATE samples SET pos_smallint = 0",
        SqlState::CHECK_VIOLATION,
    ),
    ("a sample's pos_int at zero", "UPDATE samples SET pos_int = 0", SqlState::CHECK_VIOLATION),
    (
        "a sample's pos_bigint at zero",
        "UPDATE samples SET pos_bigint = 0",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_neg_smallint below zero",
        "UPDATE samples SET non_neg_smallint = -1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_neg_int below zero",
        "UPDATE samples SET non_neg_int = -1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_neg_bigint below zero",
        "UPDATE samples SET non_neg_bigint = -1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's tautology false",
        "UPDATE samples SET tautology = FALSE",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's uuidv7 of version 4",
        "UPDATE samples SET uuidv7 = '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b'",
        SqlState::CHECK_VIOLATION,
    ),
    // Where `uuid_extract_version` is NULL, which a plain `= 7` would let through.
    (
        "a sample's uuidv7 of version 7 and Microsoft's variant",
        "UPDATE samples SET uuidv7 = '0190a1b2-c3d4-7e5f-ca6b-7c8d9e0f1a2b'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample whose id is written by hand",
        "INSERT INTO samples (
           id, public_id, created_at, non_empty_text, non_empty_bytea, pos_smallint, pos_int,
           pos_bigint, non_neg_smallint, non_neg_int, non_neg_bigint, tautology, uuidv7, secret,
           secret_bidx
         ) VALUES (
           2, '01a1bb07-9a00-7e5f-8a6b-000000000002', '2026-11-08 12:00:00+00', 'a', '\\x00', 1, 1,
           1, 0, 0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('02', 32), 'hex')
         )",
        SqlState::GENERATED_ALWAYS,
    ),
    (
        "a sample's public_id of version 4",
        "UPDATE samples SET public_id = '0190a1b2-c3d4-4e5f-8a6b-000000000001'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a second sample with the first's public_id",
        "INSERT INTO samples (
           public_id, created_at, non_empty_text, non_empty_bytea, pos_smallint, pos_int,
           pos_bigint, non_neg_smallint, non_neg_int, non_neg_bigint, tautology, uuidv7, secret,
           secret_bidx
         ) VALUES (
           '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00', 'a', '\\x00', 1, 1,
           1, 0, 0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('02', 32), 'hex')
         )",
        SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second sample with the first's secret_bidx",
        "INSERT INTO samples (
           public_id, created_at, non_empty_text, non_empty_bytea, pos_smallint, pos_int,
           pos_bigint, non_neg_smallint, non_neg_int, non_neg_bigint, tautology, uuidv7, secret,
           secret_bidx
         ) VALUES (
           '01a1bb07-9a00-7e5f-8a6b-000000000002', '2026-11-08 12:00:00+00', 'a', '\\x00', 1, 1,
           1, 0, 0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('01', 32), 'hex')
         )",
        SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a sample whose public_id is of another millisecond than its created_at",
        "UPDATE samples SET created_at = created_at + INTERVAL '1 millisecond'",
        SqlState::CHECK_VIOLATION,
    ),
];

/// Each column of `samples` that can't be NULL, which a domain's column says itself, as a domain
/// lets NULL through. `archived_at` is NULL until the sample is archived.
const NOT_NULL_COLUMNS: &[&str] = &[
    "public_id",
    "created_at",
    "secret",
    "secret_bidx",
    "non_empty_text",
    "non_empty_bytea",
    "pos_smallint",
    "pos_int",
    "pos_bigint",
    "non_neg_smallint",
    "non_neg_int",
    "non_neg_bigint",
    "tautology",
    "uuidv7",
];

async fn setup() -> Result<(Database, Client), tokio_postgres::Error> {
    let database = db::testing::database().await;
    let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(FIXTURES).await?;
    Ok((database, client))
}

/// All of them, each in a statement of its own, so that one let through doesn't hide the next.
#[tokio::test]
async fn refuses_each_statement_that_breaks_a_rule() {
    let (_database, client) = setup().await.unwrap();
    // Off, as it refuses each of these updates itself, and before NOT NULL is checked, so a NULL
    // would be refused for its reason and not the rule's.
    client.batch_execute("ALTER TABLE samples DISABLE TRIGGER samples_archive_once").await.unwrap();

    let nulls = NOT_NULL_COLUMNS.iter().map(|column| {
        let label = format!("a sample with no {column}");
        (label, format!("UPDATE samples SET {column} = NULL"), SqlState::NOT_NULL_VIOLATION)
    });
    let listed = REFUSALS.iter().map(|(label, statement, expected)| {
        ((*label).to_owned(), (*statement).to_owned(), expected.clone())
    });

    let mut wrong = Vec::new();
    for (label, statement, expected) in listed.chain(nulls) {
        match client.batch_execute(&statement).await {
            Ok(()) => wrong.push(format!("{label}: let through")),
            Err(error) if error.code() == Some(&expected) => {},
            Err(error) => wrong.push(format!("{label}: refused for another reason: {error:?}")),
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// In turn, on the one sample: what the trigger refuses before it is archived, the archive, which
/// it lets through, and what it refuses after. `None` where the statement is let through.
const CHANGES: &[(&str, &str, Option<SqlState>)] = &[
    (
        "a value of a sample that isn't archived",
        "UPDATE samples SET non_empty_text = 'b'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    // Of the same millisecond, so that samples_public_id_of_created_at would let it through.
    (
        "a sample's public_id",
        "UPDATE samples SET public_id = '01a1bb07-9a00-7e5f-8a6b-000000000009'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "an update that leaves a sample as it was",
        "UPDATE samples SET created_at = created_at",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "an archive that changes a value too",
        "UPDATE samples SET archived_at = created_at, non_empty_text = 'b'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    ("the archive", "UPDATE samples SET archived_at = created_at", None),
    (
        "an archived sample unarchived",
        "UPDATE samples SET archived_at = NULL",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "an archived sample's time moved",
        "UPDATE samples SET archived_at = archived_at + INTERVAL '1 second'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a value of an archived sample",
        "UPDATE samples SET non_empty_text = 'b'",
        Some(SqlState::CHECK_VIOLATION),
    ),
];

/// A sample changes once, when it is archived, and in no other way, whoever writes it. Each
/// refusal is the trigger's own, named, so that one refused by a domain or a CHECK fails.
#[tokio::test]
async fn a_sample_changes_only_when_it_is_archived_once() {
    let (_database, client) = setup().await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement, expected) in CHANGES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        let expected = expected.as_ref().map(|code| (code, Some("samples_archive_once")));
        if refused_by != expected {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let select = "SELECT archived_at = created_at, non_empty_text FROM samples";
    let row = client.query_one(select, &[]).await.unwrap();
    assert_eq!((row.get::<_, bool>(0), row.get::<_, String>(1)), (true, "a".to_owned()));
}
