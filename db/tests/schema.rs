//! What the schema refuses, with no Rust type in the way: SQL written out, as `psql`, another
//! service or a later migration would send it. Each is refused for its own reason, the SQLSTATE
//! that the rule gives, so that one refused for some other reason, such as a typo, fails.

use db::testing::Database;
use tokio_postgres::{Client, NoTls, error::SqlState};

/// What each statement starts from: one row of each table.
const FIXTURES: &str = "
    INSERT INTO samples (
      non_empty_text, non_empty_bytea, pos_smallint, pos_int, pos_bigint,
      non_neg_smallint, non_neg_int, non_neg_bigint, tautology, uuidv7
    ) VALUES ('a', '\\x00', 1, 1, 1, 0, 0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b')";

/// Each with what it breaks, and the SQLSTATE of that rule.
const REFUSALS: &[(&str, &str, SqlState)] = &[
    ("a sample with empty text", "UPDATE samples SET non_empty_text = ''", SqlState::CHECK_VIOLATION),
    ("a sample with no bytes", "UPDATE samples SET non_empty_bytea = ''", SqlState::CHECK_VIOLATION),
    ("a sample's pos_smallint at zero", "UPDATE samples SET pos_smallint = 0", SqlState::CHECK_VIOLATION),
    ("a sample's pos_int at zero", "UPDATE samples SET pos_int = 0", SqlState::CHECK_VIOLATION),
    ("a sample's pos_bigint at zero", "UPDATE samples SET pos_bigint = 0", SqlState::CHECK_VIOLATION),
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
    ("a sample's tautology false", "UPDATE samples SET tautology = FALSE", SqlState::CHECK_VIOLATION),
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
           id, non_empty_text, non_empty_bytea, pos_smallint, pos_int, pos_bigint,
           non_neg_smallint, non_neg_int, non_neg_bigint, tautology, uuidv7
         ) VALUES (2, 'a', '\\x00', 1, 1, 1, 0, 0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b')",
        SqlState::GENERATED_ALWAYS,
    ),
];

/// Each column of `samples`, which can't be NULL, though its domain lets NULL through.
const SAMPLE_COLUMNS: &[&str] = &[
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

    let nulls = SAMPLE_COLUMNS.iter().map(|column| {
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
