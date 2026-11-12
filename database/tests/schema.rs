//! What the schema refuses, with no Rust type in the way: SQL written out, as `psql`, another
//! service or a later migration would send it. Each is refused for its own reason, the SQLSTATE
//! that the rule gives, so that one refused for some other reason, such as a typo, fails.

use database::{
    queries::{cron_runs::OVERDUE_AFTER, outbox::TRIES_MAX},
    testing::TestDatabase,
};
use tokio_postgres::{Client, NoTls, error::SqlState};

/// What each statement starts from: one row of each table. The sample's secret is in the shape of a
/// ciphertext of class Sensitive, id 1, with nothing that a key sealed, and its tag 32 bytes that
/// no key made. The cron's run is open, of a cron of a minute. The key checks are a ciphertext of
/// each class in the same shape, and a tag that no key made. The message is sent, and never tried.
const FIXTURES: &str = "
    INSERT INTO samples (
      public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint, positive_integer,
      positive_bigint, non_negative_smallint, non_negative_integer, non_negative_bigint, tautology,
      uuidv7, secret, secret_blind_index
    ) VALUES (
      '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00', 'a', '\\x00', 1, 1, 1, 0,
      0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b', decode(rpad('0001', 62, '0'), 'hex'),
      decode(repeat('01', 32), 'hex')
    );
    INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline) VALUES (
      'a-cron', 60000, '2026-11-08 12:00:00+00', '2026-11-08 12:00:01+00', '2026-11-08 12:01:01+00'
    );
    INSERT INTO key_checks (id, created_at, sensitive, regular, blind_index) VALUES (
      TRUE, '2026-11-08 12:00:00+00', decode(rpad('0001', 62, '0'), 'hex'),
      decode(rpad('0002', 62, '0'), 'hex'), decode(repeat('01', 32), 'hex')
    );
    INSERT INTO outbox (address, payload, created_at, attempts, available_at) VALUES (
      'a-message', '{\"n\": 1}', '2026-11-08 12:00:00+00', 0, '2026-11-08 12:00:00+00'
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
    // A note is optional, and the fixture's has none, which its class passes, as a CHECK passes on
    // NULL. One that is there is held as a secret is, to its own class.
    ("a sample's note of no bytes", "UPDATE samples SET note = ''", SqlState::CHECK_VIOLATION),
    (
        "a sample's note in the clear",
        "UPDATE samples SET note = convert_to('a note in the clear, on someone in Recife', 'UTF8')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's note of a class other than Regular",
        "UPDATE samples SET note = decode(rpad('0001', 62, '0'), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret_blind_index of 31 bytes",
        "UPDATE samples SET secret_blind_index = decode(repeat('01', 31), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret_blind_index of 33 bytes",
        "UPDATE samples SET secret_blind_index = decode(repeat('01', 33), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's positive_smallint at zero",
        "UPDATE samples SET positive_smallint = 0",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's positive_integer at zero",
        "UPDATE samples SET positive_integer = 0",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's positive_bigint at zero",
        "UPDATE samples SET positive_bigint = 0",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_negative_smallint below zero",
        "UPDATE samples SET non_negative_smallint = -1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_negative_integer below zero",
        "UPDATE samples SET non_negative_integer = -1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_negative_bigint below zero",
        "UPDATE samples SET non_negative_bigint = -1",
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
           id, public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint,
           positive_integer, positive_bigint, non_negative_smallint, non_negative_integer,
           non_negative_bigint, tautology, uuidv7, secret, secret_blind_index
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
           public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint,
           positive_integer, positive_bigint, non_negative_smallint, non_negative_integer,
           non_negative_bigint, tautology, uuidv7, secret, secret_blind_index
         ) VALUES (
           '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00', 'a', '\\x00', 1, 1,
           1, 0, 0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('02', 32), 'hex')
         )",
        SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second sample with the first's secret_blind_index",
        "INSERT INTO samples (
           public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint,
           positive_integer, positive_bigint, non_negative_smallint, non_negative_integer,
           non_negative_bigint, tautology, uuidv7, secret, secret_blind_index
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
    (
        "a cron run's outcome without finished_at",
        "UPDATE cron_runs SET outcome = 'success'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's finished_at without an outcome",
        "UPDATE cron_runs SET finished_at = started_at",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's failure without an error",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error on a success",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'success', error = 'refused'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error on an interruption",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'interrupted', error = 'refused'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error on an abandonment",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'abandoned', error = 'refused'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error while it is open",
        "UPDATE cron_runs SET error = 'refused'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's failure with an empty error",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure', error = ''",
        SqlState::CHECK_VIOLATION,
    ),
    // 513 characters, which a limit of characters would take, and 1026 bytes.
    (
        "a cron run's error longer than 1024 bytes",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure',
           error = repeat('é', 513)",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a second cron run of one id",
        "INSERT INTO cron_runs (id, key, interval_ms, slot, started_at, deadline)
         OVERRIDING SYSTEM VALUE
         SELECT id, 'another-cron', interval_ms, slot, started_at, deadline FROM cron_runs",
        SqlState::UNIQUE_VIOLATION,
    ),
    ("a cron's key in capitals", "UPDATE cron_runs SET key = 'A-Cron'", SqlState::CHECK_VIOLATION),
    ("a cron's empty key", "UPDATE cron_runs SET key = ''", SqlState::CHECK_VIOLATION),
    (
        "a cron's key of words joined by another character",
        "UPDATE cron_runs SET key = 'a_cron'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron's key that ends in a dash",
        "UPDATE cron_runs SET key = 'a-'",
        SqlState::CHECK_VIOLATION,
    ),
    ("a cron's key of two dashes", "UPDATE cron_runs SET key = 'a--b'", SqlState::CHECK_VIOLATION),
    // The pattern alone, with no limit on the length, would take it.
    (
        "a cron's key longer than 64 bytes",
        "UPDATE cron_runs SET key = repeat('a', 65)",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run that starts before its slot",
        "UPDATE cron_runs SET slot = started_at + INTERVAL '1 microsecond'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's interval of none",
        "UPDATE cron_runs SET interval_ms = 0",
        SqlState::CHECK_VIOLATION,
    ),
    // A week and a millisecond, of a slot at the epoch, which every interval starts, so that the
    // most alone refuses it.
    (
        "a cron run's interval past a week",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline) VALUES (
           'another-cron', 604800001, TIMESTAMPTZ 'epoch', TIMESTAMPTZ 'epoch',
           TIMESTAMPTZ 'epoch' + INTERVAL '1 second'
         )",
        SqlState::CHECK_VIOLATION,
    ),
    // Before the start, so that the slot alone is what is wrong.
    (
        "a cron run's slot that no interval of it starts",
        "UPDATE cron_runs SET slot = slot - INTERVAL '1 millisecond'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run that starts past its slot's interval",
        "UPDATE cron_runs SET started_at = slot + INTERVAL '1 minute',
           deadline = slot + INTERVAL '2 minutes'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run whose deadline is its start",
        "UPDATE cron_runs SET deadline = started_at",
        SqlState::CHECK_VIOLATION,
    ),
    // A microsecond past the most: a day of the session's time zone can be 25 hours.
    (
        "a cron run whose deadline is past a day after its start",
        "UPDATE cron_runs SET deadline = started_at + INTERVAL '24 hours 1 microsecond'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run whose deadline never comes",
        "UPDATE cron_runs SET deadline = 'infinity'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a second open run of one cron",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline) VALUES (
           'a-cron', 60000, '2026-11-08 12:01:00+00', '2026-11-08 12:01:01+00',
           '2026-11-08 12:02:01+00'
         )",
        SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second run of one cron's slot",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline, finished_at, outcome)
         VALUES (
           'a-cron', 60000, '2026-11-08 12:00:00+00', '2026-11-08 12:00:02+00',
           '2026-11-08 12:01:02+00', '2026-11-08 12:00:03+00', 'success'
         )",
        SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second row of key checks",
        "INSERT INTO key_checks (id, created_at, sensitive, regular, blind_index)
         SELECT TRUE, created_at, sensitive, regular, blind_index FROM key_checks",
        SqlState::UNIQUE_VIOLATION,
    ),
    ("a key checks' id false", "UPDATE key_checks SET id = FALSE", SqlState::CHECK_VIOLATION),
    (
        "a key check of Sensitive of another class",
        "UPDATE key_checks SET sensitive = regular",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check of Regular of another class",
        "UPDATE key_checks SET regular = sensitive",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check in the clear",
        "UPDATE key_checks SET sensitive = convert_to('a key check, written by hand', 'UTF8')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check's tag of 31 bytes",
        "UPDATE key_checks SET blind_index = decode(repeat('01', 31), 'hex')",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's address in capitals",
        "UPDATE outbox SET address = 'A-Message'",
        SqlState::CHECK_VIOLATION,
    ),
    ("a message's empty address", "UPDATE outbox SET address = ''", SqlState::CHECK_VIOLATION),
    (
        "a message's address of words joined by another character",
        "UPDATE outbox SET address = 'a.message'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's address longer than 64 bytes",
        "UPDATE outbox SET address = repeat('a', 65)",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's id that the code gives",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at)
         SELECT id + 1, address, payload, created_at, attempts, available_at FROM outbox",
        SqlState::GENERATED_ALWAYS,
    ),
    (
        "a message's id that an update gives",
        "UPDATE outbox SET id = id + 1",
        SqlState::GENERATED_ALWAYS,
    ),
    // Not of NOT_NULL_COLUMNS, as an update may give the id only its DEFAULT.
    (
        "a row of outbox with no id",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at)
         OVERRIDING SYSTEM VALUE
         SELECT NULL, address, payload, created_at, attempts, available_at FROM outbox",
        SqlState::NOT_NULL_VIOLATION,
    ),
    (
        "a second message of one id",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at)
         OVERRIDING SYSTEM VALUE
         SELECT id, address, payload, created_at, attempts, available_at FROM outbox",
        SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a message's attempts below zero",
        "UPDATE outbox SET attempts = -1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's claim of version 4",
        "UPDATE outbox SET attempts = 1, claim = '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's empty error",
        "UPDATE outbox SET attempts = 1, last_error = ''",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's error longer than 1024 bytes",
        "UPDATE outbox SET attempts = 1, last_error = repeat('x', 1025)",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message claimed and never tried",
        "UPDATE outbox SET claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message never tried with an error",
        "UPDATE outbox SET last_error = 'refused'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a message tried and put back with no error",
        "UPDATE outbox SET attempts = 1",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message never tried",
        "UPDATE outbox SET dead_at = created_at, last_error = 'refused'",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message with no error",
        "UPDATE outbox SET attempts = 1, dead_at = created_at",
        SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message that a claim holds",
        "UPDATE outbox SET attempts = 1, dead_at = created_at, last_error = 'refused',
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        SqlState::CHECK_VIOLATION,
    ),
];

/// What a message holds past its last try, of `TRIES_MAX`, so that the bounds of the table and of
/// the code are one: a lower `TRIES_MAX` fails these until a migration lowers the table's too.
/// Attempts past it, and a put back after it, which no claim would take and no claim's expiry
/// would bury.
fn past_the_last_try() -> impl Iterator<Item = (String, String, SqlState)> {
    let past = TRIES_MAX + 1;
    [
        (
            "a message's attempts past its tries",
            format!("UPDATE outbox SET attempts = {past}, last_error = 'refused'"),
        ),
        (
            "a message put back after its last try",
            format!("UPDATE outbox SET attempts = {TRIES_MAX}, last_error = 'refused'"),
        ),
    ]
    .into_iter()
    .map(|(label, statement)| (label.to_owned(), statement, SqlState::CHECK_VIOLATION))
}

/// Each column that can't be NULL, by its table, which a domain's column says itself, as a domain
/// lets NULL through. A sample's `archived_at` is NULL until it is archived, and its `note` where
/// it has none, a cron run's
/// `finished_at`, `outcome` and `error` until it finishes, `cron_runs_state` says, and a message's
/// `claim`, `last_error` and `dead_at` in the states that `outbox_state` names.
const NOT_NULL_COLUMNS: &[(&str, &str)] = &[
    ("samples", "public_id"),
    ("samples", "created_at"),
    ("samples", "secret"),
    ("samples", "secret_blind_index"),
    ("samples", "non_empty_text"),
    ("samples", "non_empty_bytea"),
    ("samples", "positive_smallint"),
    ("samples", "positive_integer"),
    ("samples", "positive_bigint"),
    ("samples", "non_negative_smallint"),
    ("samples", "non_negative_integer"),
    ("samples", "non_negative_bigint"),
    ("samples", "tautology"),
    ("samples", "uuidv7"),
    ("cron_runs", "key"),
    ("cron_runs", "interval_ms"),
    ("cron_runs", "slot"),
    ("cron_runs", "started_at"),
    ("cron_runs", "deadline"),
    ("key_checks", "created_at"),
    ("key_checks", "sensitive"),
    ("key_checks", "regular"),
    ("key_checks", "blind_index"),
    ("outbox", "address"),
    ("outbox", "payload"),
    ("outbox", "created_at"),
    ("outbox", "attempts"),
    ("outbox", "available_at"),
];

async fn setup() -> Result<(TestDatabase, Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(FIXTURES).await?;
    Ok((test_database, client))
}

/// All of them, each in a statement of its own, so that one let through doesn't hide the next.
#[tokio::test]
async fn refuses_each_statement_that_breaks_a_rule() {
    let (_test_database, client) = setup().await.unwrap();
    // Off, as each refuses each of these updates itself, and before NOT NULL is checked, so a NULL
    // would be refused for its reason and not the rule's.
    let triggers = "ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
                    ALTER TABLE cron_runs DISABLE TRIGGER cron_runs_finish_once;
                    ALTER TABLE key_checks DISABLE TRIGGER key_checks_fixed;
                    ALTER TABLE outbox DISABLE TRIGGER outbox_message_kept";
    client.batch_execute(triggers).await.unwrap();

    let nulls = NOT_NULL_COLUMNS.iter().map(|(table, column)| {
        let label = format!("a row of {table} with no {column}");
        (label, format!("UPDATE {table} SET {column} = NULL"), SqlState::NOT_NULL_VIOLATION)
    });
    let listed = REFUSALS.iter().map(|(label, statement, expected)| {
        ((*label).to_owned(), (*statement).to_owned(), expected.clone())
    });

    let mut wrong = Vec::new();
    for (label, statement, expected) in listed.chain(past_the_last_try()).chain(nulls) {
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
    let (_test_database, client) = setup().await.unwrap();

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

/// In turn, on the one run: what the trigger refuses while it is open, its finish, which it lets
/// through, and what it refuses after. `None` where the statement is let through.
const RUN_CHANGES: &[(&str, &str, Option<SqlState>)] = &[
    (
        "a value of an open run",
        "UPDATE cron_runs SET deadline = deadline + INTERVAL '1 second'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "an update that leaves an open run as it was",
        "UPDATE cron_runs SET deadline = deadline",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a finish that changes a value too",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'success',
           deadline = deadline + INTERVAL '1 second'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "the finish",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure', error = 'refused'",
        None,
    ),
    (
        "a finished run reopened",
        "UPDATE cron_runs SET finished_at = NULL, outcome = NULL, error = NULL",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a finished run finished again",
        "UPDATE cron_runs SET outcome = 'success', error = NULL",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a finished run's time moved",
        "UPDATE cron_runs SET finished_at = finished_at + INTERVAL '1 second'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a finished run's key",
        "UPDATE cron_runs SET key = 'another-cron'",
        Some(SqlState::CHECK_VIOLATION),
    ),
];

/// A run changes once, when it finishes, and in no other way, whoever writes it. Each refusal is
/// the trigger's own, named, so that one refused by a domain or a CHECK fails.
#[tokio::test]
async fn a_cron_run_changes_only_when_it_finishes_once() {
    let (_test_database, client) = setup().await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement, expected) in RUN_CHANGES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        let expected = expected.as_ref().map(|code| (code, Some("cron_runs_finish_once")));
        if refused_by != expected {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let select = "SELECT finished_at = started_at, outcome::text, error::text FROM cron_runs";
    let row = client.query_one(select, &[]).await.unwrap();
    let read = (row.get::<_, bool>(0), row.get::<_, String>(1), row.get::<_, String>(2));
    assert_eq!(read, (true, "failure".to_owned(), "refused".to_owned()));
}

/// In turn, on the one run: what the trigger refuses while it is open, a `DELETE` and a `TRUNCATE`,
/// its finish, and the `DELETE` that it lets through after, and the `TRUNCATE` too, of a table of
/// finished runs. `None` where the statement is let through.
const RUN_DELETES: &[(&str, &str, Option<SqlState>)] = &[
    ("an open run deleted", "DELETE FROM cron_runs", Some(SqlState::CHECK_VIOLATION)),
    ("a table with an open run truncated", "TRUNCATE cron_runs", Some(SqlState::CHECK_VIOLATION)),
    (
        "the finish, as abandoned, as a person would close one that looks stuck",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'abandoned'",
        None,
    ),
    ("a finished run deleted", "DELETE FROM cron_runs", None),
    (
        "a finished run",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline, finished_at, outcome)
         VALUES (
           'a-cron', 60000, '2026-11-08 12:00:00+00', '2026-11-08 12:00:01+00',
           '2026-11-08 12:01:01+00', '2026-11-08 12:00:02+00', 'success'
         )",
        None,
    ),
    ("a table of finished runs truncated", "TRUNCATE cron_runs", None),
];

/// A run is deleted only once it has finished, whoever deletes it, so that no slot and no key is
/// freed while a job may still run. Each refusal is the trigger's own, named, so that one refused
/// for another reason fails.
#[tokio::test]
async fn a_cron_run_is_deleted_only_once_it_has_finished() {
    let (_test_database, client) = setup().await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement, expected) in RUN_DELETES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        let expected = expected.as_ref().map(|code| (code, Some("cron_runs_delete_finished")));
        if refused_by != expected {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let count = client.query_one("SELECT count(*) FROM cron_runs", &[]).await.unwrap();
    assert_eq!(count.get::<_, i64>(0), 0);
}

/// In turn, on the one message: what the trigger refuses before it is tried, a claim, which it lets
/// through, a put back and a death, and what it refuses after. `None` where the statement is let
/// through.
const MESSAGE_CHANGES: &[(&str, &str, Option<SqlState>)] = &[
    (
        "a message's payload",
        "UPDATE outbox SET payload = '{\"n\": 2}'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's address",
        "UPDATE outbox SET address = 'another-message'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's time",
        "UPDATE outbox SET created_at = created_at + INTERVAL '1 second'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    // The sequence's next, the only id that an update may give it.
    ("a message's id", "UPDATE outbox SET id = DEFAULT", Some(SqlState::CHECK_VIOLATION)),
    (
        "a try that no claim counts",
        "UPDATE outbox SET attempts = 1, last_error = 'refused'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a claim that counts two tries",
        "UPDATE outbox SET attempts = 2, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a claim",
        "UPDATE outbox SET attempts = 1, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           available_at = available_at + INTERVAL '70 seconds'",
        None,
    ),
    (
        "a new claim that counts no try",
        "UPDATE outbox SET claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a claim that takes a try back",
        "UPDATE outbox SET attempts = 0, claim = NULL",
        Some(SqlState::CHECK_VIOLATION),
    ),
    ("a put back", "UPDATE outbox SET claim = NULL, last_error = 'refused'", None),
    ("a death", "UPDATE outbox SET dead_at = created_at", None),
    (
        "a dead message put back",
        "UPDATE outbox SET dead_at = NULL",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's error",
        "UPDATE outbox SET last_error = 'another'",
        Some(SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message claimed",
        "UPDATE outbox SET attempts = 2, dead_at = NULL,
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c'",
        Some(SqlState::CHECK_VIOLATION),
    ),
];

/// A message keeps what was sent, its tries count its claims, and a dead one changes no more,
/// whoever writes it. Each refusal is the trigger's own, named, so that one refused by a domain or
/// a CHECK fails.
#[tokio::test]
async fn a_message_keeps_what_was_sent_and_a_dead_one_changes_no_more() {
    let (_test_database, client) = setup().await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement, expected) in MESSAGE_CHANGES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        let expected = expected.as_ref().map(|code| (code, Some("outbox_message_kept")));
        if refused_by != expected {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let select = "SELECT payload::text, attempts::smallint, last_error::text, dead_at = created_at
                  FROM outbox";
    let row = client.query_one(select, &[]).await.unwrap();
    let read = (row.get::<_, String>(0), row.get::<_, i16>(1), row.get::<_, String>(2), row.get(3));
    assert_eq!(read, ("{\"n\": 1}".to_owned(), 1, "refused".to_owned(), true));
}

/// An outcome that a later migration adds, with no case of its own in `cron_runs_state`, is
/// refused, so that the migration has to say what a run of it holds.
#[tokio::test]
async fn a_cron_run_s_outcome_that_its_state_has_no_case_for_is_refused() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute("ALTER TYPE cron_outcome ADD VALUE 'skipped'").await.unwrap();

    let finish = "UPDATE cron_runs SET finished_at = started_at, outcome = 'skipped'";
    let refused = client.batch_execute(finish).await.unwrap_err();
    let refused = refused.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(refused, Some((&SqlState::CHECK_VIOLATION, Some("cron_runs_state"))));
}

/// An `interrupted` run is a pod's own end, so finished within `OVERDUE_AFTER` of its deadline:
/// one at the margin is let through, and one a microsecond past it is refused, as a person or a
/// pod that thawed from a freeze would close it, by `cron_runs_state`. Of the constant, so that
/// the SQL's own 60 s is held to it.
#[tokio::test]
async fn an_interrupted_run_finishes_within_overdue_after_of_its_deadline() {
    let (_test_database, client) = setup().await.unwrap();
    let margin = OVERDUE_AFTER.as_micros();
    let interrupt = |microseconds: u128| {
        format!(
            "UPDATE cron_runs SET outcome = 'interrupted',
               finished_at = deadline + INTERVAL '{microseconds} microseconds'"
        )
    };

    let refused = client.batch_execute(&interrupt(margin + 1)).await.unwrap_err();
    let refused = refused.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(refused, Some((&SqlState::CHECK_VIOLATION, Some("cron_runs_state"))));
    client.batch_execute(&interrupt(margin)).await.unwrap();
}

/// Every way to change the key checks once they are written, which the trigger refuses, so that no
/// boot can record other keys over the first one's.
const KEY_CHECK_CHANGES: &[(&str, &str)] = &[
    ("a key check changed", "UPDATE key_checks SET sensitive = sensitive"),
    ("the key checks deleted", "DELETE FROM key_checks"),
    ("the key checks truncated", "TRUNCATE key_checks"),
];

/// The key checks are written once, whoever writes them. Each refusal is the trigger's own, named,
/// so that one refused for another reason fails.
#[tokio::test]
async fn the_key_checks_are_written_once() {
    let (_test_database, client) = setup().await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement) in KEY_CHECK_CHANGES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        if refused_by != Some((&SqlState::CHECK_VIOLATION, Some("key_checks_fixed"))) {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let count = client.query_one("SELECT count(*) FROM key_checks", &[]).await.unwrap();
    assert_eq!(count.get::<_, i64>(0), 1);
}
