const ADMINS: &str = "
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    )
    SELECT ('01a1bb07-9a00-7e5f-8a6b-00000000000' || n)::uuid, '2026-11-08 12:00:00+00',
      decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('0' || n, 32), 'hex'),
      'scaffold-7d9f8b6c4-x2k8q'
    FROM generate_series(1, 2) AS n ORDER BY n;
    INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
    SELECT id, 'issued',
      '$argon2id$v=19$m=65536,t=3,p=4$BwcHBwcHBwcHBwcHBwcHBw$'
        || 'IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo',
      created_at
    FROM admin_users";

fn at(offset: &str) -> String {
    format!("(TIMESTAMPTZ '2026-11-08 12:00:00+00' + INTERVAL '{offset}')")
}

fn attempt(by: i32, kind: &str, offset: &str) -> String {
    format!(
        "INSERT INTO admin_user_auth_attempts (
           admin_user_id, kind, method, outcome, client_address, at
         ) VALUES ({by}, '{kind}', 'password', 'succeeded', '203.0.113.7', {})",
        at(offset)
    )
}

const LAST_ATTEMPT: &str = "(SELECT max(id) FROM admin_user_auth_attempts)";

fn credential(byte: u8) -> String {
    format!("decode(repeat('{byte:02x}', 16), 'hex')")
}

fn insert(to: i32, name: &str, credential: &str, offset: &str) -> String {
    format!(
        "INSERT INTO admin_user_passkeys (
           admin_user_id, name, credential_id, public_key, counter, added_at, added_by_attempt_id
         ) VALUES (
           {to}, '{name}', {credential}, decode('a501020326', 'hex'), 0, {}, {LAST_ATTEMPT}
         )",
        at(offset)
    )
}

fn add(to: i32, name: &str, byte: u8, offset: &str) -> String {
    format!(
        "{};
         {}",
        attempt(to, "add_passkey", offset),
        insert(to, name, &credential(byte), offset)
    )
}

fn update(of: i32, name: &str, offset: &str) -> String {
    format!(
        "UPDATE admin_user_passkeys SET credential_id = NULL, public_key = NULL, removed_at = {},
           removed_by_attempt_id = {LAST_ATTEMPT}
         WHERE admin_user_id = {of} AND name = '{name}' AND removed_at IS NULL",
        at(offset)
    )
}

fn remove(of: i32, name: &str, offset: &str) -> String {
    format!(
        "{};
         {}",
        attempt(of, "remove_passkey", offset),
        update(of, name, offset)
    )
}

fn deactivate(id: i32, offset: &str) -> String {
    format!("UPDATE admin_users SET deactivated_at = {} WHERE id = {id}", at(offset))
}

fn begin(of: i32, byte: u8, ceremony: &str, offset: &str) -> String {
    format!(
        "INSERT INTO admin_passkey_challenges (challenge, admin_user_id, ceremony, created_at)
         VALUES (decode(repeat('{byte:02x}', {}), 'hex'), {of}, '{ceremony}', {})",
        webauthn::CHALLENGE_BYTES,
        at(offset)
    )
}

async fn setup(
    states: &[&str],
) -> Result<(database::testing::TestDatabase, tokio_postgres::Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(ADMINS).await?;
    for state in states {
        client.batch_execute(state).await?;
    }
    Ok((test_database, client))
}

type Refusal = (&'static str, String, tokio_postgres::error::SqlState, &'static str);

fn check(label: &'static str, statement: String, constraint: &'static str) -> Refusal {
    (label, statement, tokio_postgres::error::SqlState::CHECK_VIOLATION, constraint)
}

fn unique(label: &'static str, statement: String, constraint: &'static str) -> Refusal {
    (label, statement, tokio_postgres::error::SqlState::UNIQUE_VIOLATION, constraint)
}

async fn wrong_of(client: &tokio_postgres::Client, refusals: Vec<Refusal>) -> Vec<String> {
    let mut wrong = Vec::new();
    for (label, statement, code, constraint) in refusals {
        let ran = client.batch_execute(&statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code().clone(), error.constraint()));
        if refused_by != Some((code, Some(constraint))) {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }
    wrong
}

async fn passkeys(client: &tokio_postgres::Client) -> Result<Vec<String>, tokio_postgres::Error> {
    let select = "SELECT concat_ws(' ', admin_user_id, name,
                    CASE WHEN credential_id IS NULL THEN 'cleared' ELSE 'held' END,
                    CASE WHEN removed_at IS NULL THEN 'live' ELSE 'removed' END)
                  FROM admin_user_passkeys ORDER BY id";
    let rows = client.query(select, &[]).await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

#[tokio::test]
async fn a_passkey_is_added_live_by_a_fresh_sign_in_of_its_active_admin() {
    let (_test_database, client) = setup(&[]).await.unwrap();

    let refusals = vec![
        (
            "with an attempt that is not one",
            insert(1, "Laptop", &credential(1), "1 minute").replace(LAST_ATTEMPT, "0"),
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            "admin_user_passkeys_added_by_attempt_id_fkey",
        ),
        check(
            "with an attempt that failed",
            format!(
                "{};
                 {}",
                attempt(1, "add_passkey", "1 minute").replace("'succeeded'", "'wrong_password'"),
                insert(1, "Laptop", &credential(1), "1 minute")
            ),
            "admin_user_passkeys_added_by_its_attempt",
        ),
        check(
            "with another admin's attempt",
            format!(
                "{};
                 {}",
                attempt(2, "add_passkey", "1 minute"),
                insert(1, "Laptop", &credential(1), "1 minute")
            ),
            "admin_user_passkeys_added_by_its_attempt",
        ),
        check(
            "added removed",
            format!(
                "{};
                 INSERT INTO admin_user_passkeys (
                   admin_user_id, name, counter, added_at, removed_at
                 ) VALUES (1, 'Laptop', 0, {at}, {at})",
                attempt(1, "add_passkey", "1 minute"),
                at = at("1 minute")
            ),
            "admin_user_passkeys_added_live",
        ),
        check(
            "live with no credential",
            format!(
                "{};
                 INSERT INTO admin_user_passkeys (
                   admin_user_id, name, public_key, counter, added_at, added_by_attempt_id
                 ) VALUES (1, 'Laptop', decode('a5', 'hex'), 0, {}, {LAST_ATTEMPT})",
                attempt(1, "add_passkey", "1 minute"),
                at("1 minute")
            ),
            "admin_user_passkeys_removed_without_its_credential_id",
        ),
        check(
            "live with no public key",
            format!(
                "{};
                 INSERT INTO admin_user_passkeys (
                   admin_user_id, name, credential_id, counter, added_at, added_by_attempt_id
                 ) VALUES (1, 'Laptop', {}, 0, {}, {LAST_ATTEMPT})",
                attempt(1, "add_passkey", "1 minute"),
                credential(1),
                at("1 minute")
            ),
            "admin_user_passkeys_removed_without_its_public_key",
        ),
        check(
            "an attempt that says it added one, with none added",
            attempt(1, "add_passkey", "1 minute"),
            "admin_user_auth_attempts_succeeded_with_its_change",
        ),
    ];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&add(1, "Laptop", 1, "1 minute")).await.unwrap();
    client.batch_execute(&deactivate(2, "2 minutes")).await.unwrap();
    let later = vec![
        unique(
            "a second live one of the same name",
            add(1, "Laptop", 2, "3 minutes"),
            "admin_user_passkeys_name_unique_among_live",
        ),
        unique(
            "a credential another passkey holds",
            add(1, "Phone", 1, "3 minutes"),
            "admin_user_passkeys_credential_id_unique",
        ),
        check(
            "to a deactivated admin",
            insert(2, "Laptop", &credential(3), "3 minutes"),
            "admin_user_passkeys_of_an_active_admin",
        ),
        check(
            "with an attempt of another kind",
            format!(
                "{};
                 {}",
                remove(1, "Laptop", "3 minutes"),
                insert(1, "Phone", &credential(2), "3 minutes")
            ),
            "admin_user_passkeys_added_by_its_attempt",
        ),
        unique(
            "two by one attempt",
            format!(
                "{};
                 {}",
                add(1, "Phone", 2, "3 minutes"),
                insert(1, "Tablet", &credential(3), "3 minutes")
            ),
            "admin_user_passkeys_added_by_attempt_id_unique",
        ),
    ];
    let wrong = wrong_of(&client, later).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&add(1, "Phone", 2, "3 minutes")).await.unwrap();
    assert_eq!(passkeys(&client).await.unwrap(), ["1 Laptop held live", "1 Phone held live"]);
}

#[tokio::test]
async fn a_passkey_changes_only_as_it_is_removed_once_by_its_attempt_and_keeps_its_row() {
    let laptop = add(1, "Laptop", 1, "1 minute");
    let phone = add(1, "Phone", 2, "90 seconds");
    let (_test_database, client) = setup(&[&laptop, &phone]).await.unwrap();
    let changed = "UPDATE admin_user_passkeys SET";
    let of_it = "WHERE name = 'Laptop'";

    let refusals = vec![
        check("renamed", format!("{changed} name = 'Phone' {of_it}"), "admin_user_passkeys_fixed"),
        check(
            "moved to another admin",
            format!("{changed} admin_user_id = 2 {of_it}"),
            "admin_user_passkeys_fixed",
        ),
        check(
            "its counter moved",
            format!("{changed} counter = 1 {of_it}"),
            "admin_user_passkeys_fixed",
        ),
        check(
            "its credential swapped",
            format!("{changed} credential_id = {} {of_it}", credential(2)),
            "admin_user_passkeys_changed_only_by_removal",
        ),
        check(
            "its time changed",
            format!("{changed} added_at = added_at - INTERVAL '1 second' {of_it}"),
            "admin_user_passkeys_fixed",
        ),
        check(
            "removed with no attempt",
            update(1, "Laptop", "2 minutes").replace(LAST_ATTEMPT, "NULL"),
            "admin_user_passkeys_removed_with_its_attempt",
        ),
        check(
            "removed by the attempt that added it",
            update(1, "Laptop", "2 minutes"),
            "admin_user_passkeys_removed_by_its_attempt",
        ),
        unique(
            "two removed by one attempt",
            format!(
                "{};
                 {};
                 {}",
                attempt(1, "remove_passkey", "2 minutes"),
                update(1, "Laptop", "2 minutes"),
                update(1, "Phone", "2 minutes")
            ),
            "admin_user_passkeys_removed_by_attempt_id_unique",
        ),
        check(
            "removed with its credential",
            format!(
                "{};
                 {changed} public_key = NULL, removed_at = {},
                   removed_by_attempt_id = {LAST_ATTEMPT} {of_it}",
                attempt(1, "remove_passkey", "2 minutes"),
                at("2 minutes")
            ),
            "admin_user_passkeys_removed_without_its_credential_id",
        ),
        check(
            "removed with its public key",
            format!(
                "{};
                 {changed} credential_id = NULL, removed_at = {},
                   removed_by_attempt_id = {LAST_ATTEMPT} {of_it}",
                attempt(1, "remove_passkey", "2 minutes"),
                at("2 minutes")
            ),
            "admin_user_passkeys_removed_without_its_public_key",
        ),
        check(
            "removed before it was added",
            remove(1, "Laptop", "30 seconds"),
            "admin_user_passkeys_removed_after_added",
        ),
        check(
            "an attempt that says it removed one, with none removed",
            attempt(1, "remove_passkey", "2 minutes"),
            "admin_user_auth_attempts_succeeded_with_its_change",
        ),
        check(
            "deleted",
            format!("DELETE FROM admin_user_passkeys {of_it}"),
            "admin_user_passkeys_kept",
        ),
    ];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&remove(1, "Laptop", "2 minutes")).await.unwrap();
    let removed = vec![
        check(
            "a removed passkey restored",
            format!(
                "{changed} credential_id = {}, public_key = decode('a5', 'hex'), removed_at = NULL \
                 {of_it}",
                credential(1)
            ),
            "admin_user_passkeys_removed_fixed",
        ),
        check(
            "a removed passkey removed again",
            remove(1, "Laptop", "3 minutes").replace("AND removed_at IS NULL", ""),
            "admin_user_passkeys_removed_fixed",
        ),
        check(
            "a removed passkey deleted",
            format!("DELETE FROM admin_user_passkeys {of_it}"),
            "admin_user_passkeys_kept",
        ),
    ];
    let wrong = wrong_of(&client, removed).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&add(1, "Laptop", 1, "4 minutes")).await.unwrap();
    assert_eq!(
        passkeys(&client).await.unwrap(),
        ["1 Laptop cleared removed", "1 Phone held live", "1 Laptop held live"]
    );
}

#[tokio::test]
async fn a_deactivated_admin_s_passkeys_change_no_more_and_go_with_the_admin() {
    let laptop = add(1, "Laptop", 1, "1 minute");
    let (_test_database, client) = setup(&[&laptop, &deactivate(1, "2 minutes")]).await.unwrap();

    let refusals = vec![check(
        "a deactivated admin's passkey removed",
        update(1, "Laptop", "3 minutes"),
        "admin_users_deactivated_fixed",
    )];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let kept = "SELECT count(*) FROM admin_user_passkeys";
    assert_eq!(client.query_one(kept, &[]).await.unwrap().get::<_, i64>(0), 1);
}

#[tokio::test]
async fn a_challenge_is_of_an_admin_active_while_it_is_pending_and_is_only_ever_deleted() {
    let (_test_database, client) = setup(&[&deactivate(2, "1 minute")]).await.unwrap();

    let refusals = vec![
        check(
            "of a deactivated admin",
            begin(2, 1, "add_passkey", "2 minutes"),
            "admin_passkey_challenges_of_an_active_admin",
        ),
        check(
            "a byte short",
            begin(1, 1, "add_passkey", "2 minutes").replace(
                &format!("{})", webauthn::CHALLENGE_BYTES),
                &format!("{})", webauthn::CHALLENGE_BYTES - 1),
            ),
            "webauthn_challenge_of_32_bytes",
        ),
    ];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&begin(1, 1, "add_passkey", "2 minutes")).await.unwrap();
    client.batch_execute(&begin(1, 2, "sign_in", "2 minutes")).await.unwrap();
    let pending = vec![
        unique(
            "a second pending one of the admin's ceremony",
            begin(1, 3, "add_passkey", "3 minutes"),
            "admin_passkey_challenges_one_pending_per_admin_and_ceremony",
        ),
        check(
            "its admin deactivated",
            deactivate(1, "3 minutes"),
            "admin_users_deactivated_without_a_challenge",
        ),
    ];
    let wrong = wrong_of(&client, pending).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let changed = "UPDATE admin_passkey_challenges SET";
    let of_it = "WHERE ceremony = 'add_passkey'";
    let updates = vec![
        check(
            "for another ceremony",
            format!("{changed} ceremony = 'step_up' {of_it}"),
            "admin_passkey_challenges_fixed",
        ),
        check(
            "to another admin",
            format!("{changed} admin_user_id = 2 {of_it}"),
            "admin_passkey_challenges_fixed",
        ),
        check(
            "made younger",
            format!("{changed} created_at = created_at + INTERVAL '1 minute' {of_it}"),
            "admin_passkey_challenges_fixed",
        ),
    ];
    let wrong = wrong_of(&client, updates).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&format!("DELETE FROM admin_passkey_challenges {of_it}")).await.unwrap();
    let left = "SELECT ceremony::text FROM admin_passkey_challenges";
    assert_eq!(client.query_one(left, &[]).await.unwrap().get::<_, String>(0), "sign_in");
    client.batch_execute("DELETE FROM admin_passkey_challenges").await.unwrap();
    client.batch_execute(&deactivate(1, "4 minutes")).await.unwrap();
}

#[tokio::test]
async fn a_passkey_s_columns_hold_what_webauthn_and_its_name_allow() {
    let (_test_database, client) = setup(&[]).await.unwrap();
    let with = |column: &str, value: &str| {
        format!(
            "{};
             {}",
            attempt(1, "add_passkey", "1 minute"),
            insert(1, "Laptop", &credential(1), "1 minute").replace(
                match column {
                    "name" => "'Laptop'",
                    "credential_id" => "decode(repeat('01', 16), 'hex')",
                    "public_key" => "decode('a501020326', 'hex')",
                    _ => ", 0,",
                },
                value
            )
        )
    };
    let name_max = database::queries::admin_user_passkeys::NAME_CHARACTERS_MAX;
    let credential_max = webauthn::CREDENTIAL_ID_BYTES_MAX;
    let public_key_max = webauthn::ATTESTATION_OBJECT_BYTES_MAX;
    let bytes = |count: usize| format!("decode(repeat('01', {count}), 'hex')");

    let refusals = vec![
        check("an empty name", with("name", "''"), "non_empty_text_not_empty"),
        check(
            "a name a character past its max",
            with("name", &format!("'{}'", "é".repeat(name_max + 1))),
            "admin_passkey_name_of_at_most_64_characters",
        ),
        check(
            "an empty credential",
            with("credential_id", "''::bytea"),
            "webauthn_credential_id_of_1_to_1023_bytes",
        ),
        check(
            "a credential a byte past its max",
            with("credential_id", &bytes(credential_max + 1)),
            "webauthn_credential_id_of_1_to_1023_bytes",
        ),
        check(
            "an empty public key",
            with("public_key", "''::bytea"),
            "webauthn_public_key_within_an_attestation_object",
        ),
        check(
            "a public key a byte past an attestation object's max",
            with("public_key", &bytes(public_key_max + 1)),
            "webauthn_public_key_within_an_attestation_object",
        ),
        check("a counter below 0", with("counter", ", -1,"), "webauthn_counter_of_32_bits"),
        check("a counter of 2^32", with("counter", ", 4294967296,"), "webauthn_counter_of_32_bits"),
    ];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let widest = with("name", &format!("'{}'", "é".repeat(name_max)))
        .replace("decode(repeat('01', 16), 'hex')", &bytes(credential_max))
        .replace("decode('a501020326', 'hex')", &bytes(public_key_max))
        .replace(", 0,", ", 4294967295,");
    client.batch_execute(&widest).await.unwrap();
}
