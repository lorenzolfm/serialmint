const ADMIN: &str = "
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    ) VALUES (
      '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00',
      decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('01', 32), 'hex'),
      'scaffold-7d9f8b6c4-x2k8q'
    );
    INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
    SELECT id, 'issued',
      '$argon2id$v=19$m=65536,t=3,p=4$BwcHBwcHBwcHBwcHBwcHBw$'
        || 'IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo',
      created_at
    FROM admin_users;
    INSERT INTO admin_user_auth_attempts (
      admin_user_id, kind, method, outcome, client_address, at
    )
    SELECT id, 'sign_in', 'password', 'succeeded', '203.0.113.7', created_at FROM admin_users;
    INSERT INTO admin_sessions (
      admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
    )
    SELECT id, decode(repeat('03', 32), 'hex'), created_at, created_at,
      (SELECT max(id) FROM admin_user_auth_attempts)
    FROM admin_users";

const SECRET: &str = "decode(rpad('0003', 100, '07'), 'hex')";

const OTHER_HASH: &str = "$argon2id$v=19$m=65536,t=3,p=4$CAgICAgICAgICAgICAgICA$\
                          IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo";

const LAST_ATTEMPT: &str = "(SELECT max(id) FROM admin_user_auth_attempts)";

fn at(offset: &str) -> String {
    format!("(TIMESTAMPTZ '2026-11-08 12:00:00+00' + INTERVAL '{offset}')")
}

fn step_of(offset: &str) -> String {
    format!("floor(extract(epoch FROM {}) / 30)::int8", at(offset))
}

fn attempt(kind: &str, method: &str, outcome: &str, offset: &str) -> String {
    format!(
        "INSERT INTO admin_user_auth_attempts (
           admin_user_id, kind, method, outcome, client_address, at
         )
         SELECT id, '{kind}', '{method}', '{outcome}', '203.0.113.7', {} FROM admin_users",
        at(offset)
    )
}

fn enrol(offset: &str) -> String {
    format!(
        "INSERT INTO admin_user_totp_enrolments (admin_user_id, secret, created_at)
         SELECT id, {SECRET}, {} FROM admin_users",
        at(offset)
    )
}

fn confirm(offset: &str, tags_from: u8) -> String {
    let at = at(offset);
    format!(
        "{};
         INSERT INTO admin_user_totps (
           admin_user_id, enrolment_id, secret, confirmed_at, last_step_at, last_step
         )
         SELECT admin_user_id, id, secret, {at}, {at}, {}
         FROM admin_user_totp_enrolments WHERE ended_at IS NULL;
         INSERT INTO admin_user_recovery_codes (admin_user_totp_id, slot, code_blind_index)
         SELECT (SELECT max(id) FROM admin_user_totps), slot,
           decode(lpad(to_hex(slot + {tags_from}), 64, '0'), 'hex')
         FROM generate_series(1, 10) AS slot;
         UPDATE admin_user_totp_enrolments SET secret = NULL, ended_at = {at},
           ended_by = 'confirmed'
         WHERE ended_at IS NULL",
        attempt("confirm_totp", "password_and_totp", "succeeded", offset),
        step_of(offset),
    )
}

fn remove(offset: &str) -> String {
    let at = at(offset);
    format!(
        "{};
         UPDATE admin_user_totps SET last_step = {}, last_step_at = {at}
         WHERE removed_at IS NULL;
         UPDATE admin_user_totps SET secret = NULL, removed_at = {at} WHERE removed_at IS NULL;
         UPDATE admin_user_recovery_codes SET code_blind_index = NULL
         WHERE code_blind_index IS NOT NULL",
        attempt("remove_totp", "password_and_totp", "succeeded", offset),
        step_of(offset),
    )
}

fn change_password_with_a_code(offset: &str, slot: i16) -> String {
    let at = at(offset);
    format!(
        "{};
         UPDATE admin_user_recovery_codes SET code_blind_index = NULL,
           used_by_attempt_id = {LAST_ATTEMPT}
         WHERE slot = {slot} AND code_blind_index IS NOT NULL;
         UPDATE admin_user_passwords SET set_at = {at}, password_hash = '{OTHER_HASH}',
           source = 'chosen'",
        attempt("change_password", "password_and_recovery_code", "succeeded", offset),
    )
}

async fn setup(
    states: &[&str],
) -> Result<(database::testing::TestDatabase, tokio_postgres::Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(ADMIN).await?;
    for state in states {
        client.batch_execute(state).await?;
    }
    Ok((test_database, client))
}

type Refusal = (&'static str, String, tokio_postgres::error::SqlState, &'static str);

fn check(label: &'static str, statement: String, constraint: &'static str) -> Refusal {
    (label, statement, tokio_postgres::error::SqlState::CHECK_VIOLATION, constraint)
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

async fn texts(
    client: &tokio_postgres::Client,
    select: &str,
) -> Result<Vec<String>, tokio_postgres::Error> {
    let rows = client.query(select, &[]).await?;
    Ok(rows.iter().map(|row| row.get(0)).collect())
}

const ENROLMENTS: &str = "SELECT concat_ws(' ', coalesce(ended_by::text, 'pending'),
                            secret IS NOT NULL)
                          FROM admin_user_totp_enrolments ORDER BY id";

const CODES: &str = "SELECT concat_ws(' ', slot, code_blind_index IS NOT NULL,
                       used_by_attempt_id IS NOT NULL)
                     FROM admin_user_recovery_codes ORDER BY slot";

#[tokio::test]
async fn an_enrolment_starts_pending_ends_once_for_its_reason_and_keeps_its_row() {
    let (_test_database, client) = setup(&[&enrol("0 seconds")]).await.unwrap();
    let pending = "UPDATE admin_user_totp_enrolments SET";
    let refusals = vec![
        check(
            "a secret of 19 bytes",
            format!(
                "{pending} ended_at = {}, ended_by = 'replaced', secret = NULL;
                 {}",
                at("1 minute"),
                enrol("1 minute").replace(SECRET, "decode(rpad('0003', 98, '07'), 'hex')")
            ),
            "admin_user_totp_enrolments_secret_of_20_bytes",
        ),
        check(
            "a secret of another class",
            format!("{pending} secret = decode(rpad('0001', 100, '07'), 'hex')"),
            "sealed_totp_class",
        ),
        check(
            "an end that keeps the secret",
            format!("{pending} ended_at = {}, ended_by = 'replaced'", at("1 minute")),
            "admin_user_totp_enrolments_ended_without_its_secret",
        ),
        check(
            "an end with no reason",
            format!("{pending} ended_at = {}, secret = NULL", at("1 minute")),
            "admin_user_totp_enrolments_ended_without_its_secret",
        ),
        check(
            "expired before 10 minutes",
            format!(
                "{pending} ended_at = {}, ended_by = 'expired', secret = NULL",
                at("10 minutes - 1 microsecond")
            ),
            "admin_user_totp_enrolments_ended_for_its_reason",
        ),
        check(
            "replaced at 10 minutes",
            format!(
                "{pending} ended_at = {}, ended_by = 'replaced', secret = NULL",
                at("10 minutes")
            ),
            "admin_user_totp_enrolments_ended_for_its_reason",
        ),
        check(
            "replaced before it was made",
            format!(
                "{pending} ended_at = {}, ended_by = 'replaced', secret = NULL",
                at("-1 microsecond")
            ),
            "admin_user_totp_enrolments_ended_for_its_reason",
        ),
        check(
            "confirmed with no TOTP",
            format!(
                "{pending} ended_at = {}, ended_by = 'confirmed', secret = NULL",
                at("1 minute")
            ),
            "admin_user_totp_enrolments_confirmed_by_its_totp",
        ),
        check(
            "a pending secret changed",
            format!("{pending} secret = decode(rpad('0003', 100, '08'), 'hex')"),
            "admin_user_totp_enrolments_fixed",
        ),
        check(
            "a pending enrolment's time changed",
            format!("{pending} created_at = created_at + INTERVAL '1 second'"),
            "admin_user_totp_enrolments_fixed",
        ),
        check(
            "an enrolment that starts ended",
            format!(
                "INSERT INTO admin_user_totp_enrolments (
                   admin_user_id, created_at, ended_at, ended_by
                 )
                 SELECT id, {}, {}, 'replaced' FROM admin_users",
                at("1 minute"),
                at("2 minutes")
            ),
            "admin_user_totp_enrolments_of_an_active_admin",
        ),
        (
            "a second pending enrolment",
            enrol("1 minute"),
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            "admin_user_totp_enrolments_one_pending_per_admin",
        ),
        check(
            "a pending enrolment deleted",
            "DELETE FROM admin_user_totp_enrolments".to_owned(),
            "admin_user_totp_enrolments_kept",
        ),
    ];

    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let replace = format!(
        "{pending} ended_at = {}, ended_by = 'replaced', secret = NULL;
         {}",
        at("10 minutes - 1 microsecond"),
        enrol("10 minutes - 1 microsecond")
    );
    client.batch_execute(&replace).await.unwrap();
    let expire = format!(
        "{pending} ended_at = {}, ended_by = 'expired', secret = NULL WHERE ended_at IS NULL",
        at("20 minutes - 1 microsecond")
    );
    client.batch_execute(&expire).await.unwrap();
    assert_eq!(texts(&client, ENROLMENTS).await.unwrap(), ["replaced f", "expired f"]);
    let ended = vec![
        check(
            "an ended enrolment ended again",
            format!("{pending} ended_by = 'replaced'"),
            "admin_user_totp_enrolments_ended_fixed",
        ),
        check(
            "an ended enrolment's secret back",
            format!("{pending} secret = {SECRET}, ended_at = NULL, ended_by = NULL"),
            "admin_user_totp_enrolments_ended_fixed",
        ),
        check(
            "an ended enrolment deleted",
            "DELETE FROM admin_user_totp_enrolments".to_owned(),
            "admin_user_totp_enrolments_kept",
        ),
    ];
    let wrong = wrong_of(&client, ended).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn an_enrolment_is_of_an_active_admin_whose_totp_is_off() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();

    let refusals = vec![check(
        "an enrolment while TOTP is on",
        enrol("2 minutes"),
        "admin_user_totp_enrolments_of_an_active_admin",
    )];
    let wrong = wrong_of(&client, refusals).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    client.batch_execute(&remove("2 minutes")).await.unwrap();
    client.batch_execute(&enrol("3 minutes")).await.unwrap();
    let deactivate = format!(
        "UPDATE admin_user_totp_enrolments SET ended_at = {}, ended_by = 'replaced', secret = NULL
         WHERE ended_at IS NULL;
         UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
           ended_by = 'signed_out';
         UPDATE admin_users SET deactivated_at = {}",
        at("4 minutes"),
        at("4 minutes")
    );
    client.batch_execute(&deactivate).await.unwrap();
    let deactivated = vec![check(
        "an enrolment of a deactivated admin",
        enrol("5 minutes"),
        "admin_user_totp_enrolments_of_an_active_admin",
    )];
    let wrong = wrong_of(&client, deactivated).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_pending_enrolment_of_a_deactivated_admin_still_expires() {
    let (_test_database, client) = setup(&[&enrol("0 seconds")]).await.unwrap();
    let deactivate = format!(
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
           ended_by = 'signed_out';
         UPDATE admin_users SET deactivated_at = {}",
        at("1 minute")
    );
    client.batch_execute(&deactivate).await.unwrap();

    let expire = format!(
        "UPDATE admin_user_totp_enrolments SET ended_at = {}, ended_by = 'expired', secret = NULL",
        at("10 minutes")
    );
    client.batch_execute(&expire).await.unwrap();

    assert_eq!(texts(&client, ENROLMENTS).await.unwrap(), ["expired f"]);
}

fn totp_of_the_pending(columns: &str, values: &str) -> String {
    format!(
        "{};
         INSERT INTO admin_user_totps (
           admin_user_id, enrolment_id, secret, confirmed_at, last_step_at, {columns}
         )
         SELECT admin_user_id, id, secret, {at}, {at}, {values}
         FROM admin_user_totp_enrolments WHERE ended_at IS NULL",
        attempt("confirm_totp", "password_and_totp", "succeeded", "1 minute"),
        at = at("1 minute"),
    )
}

#[tokio::test]
async fn a_totp_is_confirmed_whole_from_its_admin_s_pending_enrolment_within_its_life() {
    let (_test_database, client) = setup(&[&enrol("0 seconds")]).await.unwrap();
    let step = step_of("1 minute");
    let codes = "INSERT INTO admin_user_recovery_codes (admin_user_totp_id, slot, code_blind_index)
                 SELECT (SELECT max(id) FROM admin_user_totps), slot,
                   decode(lpad(to_hex(slot), 64, '0'), 'hex')
                 FROM generate_series(1, 10) AS slot";
    let end = format!(
        "UPDATE admin_user_totp_enrolments SET secret = NULL, ended_at = {},
           ended_by = 'confirmed'
         WHERE ended_at IS NULL",
        at("1 minute")
    );
    let whole = |totp: &str, codes: &str, end: &str| format!("{totp}; {codes}; {end}");
    let plain = totp_of_the_pending("last_step", &step);
    let refusals = vec![
        check(
            "a TOTP of another secret",
            format!(
                "{};
                 INSERT INTO admin_user_totps (
                   admin_user_id, enrolment_id, secret, confirmed_at, last_step_at, last_step
                 )
                 SELECT admin_user_id, id, decode(rpad('0003', 100, '08'), 'hex'), {at}, {at},
                   {step}
                 FROM admin_user_totp_enrolments",
                attempt("confirm_totp", "password_and_totp", "succeeded", "1 minute"),
                at = at("1 minute")
            ),
            "admin_user_totps_of_its_enrolment",
        ),
        check(
            "a TOTP confirmed at the enrolment's 10 minutes",
            format!(
                "{};
                 INSERT INTO admin_user_totps (
                   admin_user_id, enrolment_id, secret, confirmed_at, last_step_at, last_step
                 )
                 SELECT admin_user_id, id, secret, {at}, {at}, {}
                 FROM admin_user_totp_enrolments",
                attempt("confirm_totp", "password_and_totp", "succeeded", "10 minutes"),
                step_of("10 minutes"),
                at = at("10 minutes")
            ),
            "admin_user_totps_of_its_enrolment",
        ),
        check(
            "a TOTP's secret of 19 bytes, past the trigger",
            format!(
                "ALTER TABLE admin_user_totps DISABLE TRIGGER admin_user_totps_of_its_enrolment;
                 {}",
                totp_of_the_pending("last_step", &step).replace(
                    "SELECT admin_user_id, id, secret,",
                    "SELECT admin_user_id, id, decode(rpad('0003', 98, '07'), 'hex'),"
                )
            ),
            "admin_user_totps_secret_of_20_bytes",
        ),
        check(
            "a TOTP that starts removed",
            totp_of_the_pending("last_step, removed_at", &format!("{step}, {}", at("2 minutes"))),
            "admin_user_totps_of_its_enrolment",
        ),
        check(
            "a TOTP whose last step is before its confirmation's",
            whole(&totp_of_the_pending("last_step", &format!("{step} - 2")), codes, &end),
            "admin_user_totps_step_of_its_time",
        ),
        check(
            "a TOTP whose last step is two past its confirmation's",
            whole(&totp_of_the_pending("last_step", &format!("{step} + 2")), codes, &end),
            "admin_user_totps_step_of_its_time",
        ),
        check(
            "a TOTP whose last step is at another time than its confirmation",
            whole(
                &totp_of_the_pending("last_step", &step).replacen(
                    &format!("{at}, {at},", at = at("1 minute")),
                    &format!("{}, {},", at("1 minute"), at("1 minute 10 seconds")),
                    1,
                ),
                codes,
                &end,
            ),
            "admin_user_totps_of_its_enrolment",
        ),
        check(
            "a TOTP with 9 codes",
            whole(&plain, &codes.replace("(1, 10)", "(1, 9)"), &end),
            "admin_user_totps_confirmed_whole",
        ),
        check(
            "a TOTP whose enrolment is left pending",
            whole(&plain, codes, "SELECT 1"),
            "admin_user_totps_confirmed_whole",
        ),
        check(
            "a TOTP with no attempt that confirmed it",
            format!(
                "INSERT INTO admin_user_totps (
                   admin_user_id, enrolment_id, secret, confirmed_at, last_step_at, last_step
                 )
                 SELECT admin_user_id, id, secret, {at}, {at}, {step}
                 FROM admin_user_totp_enrolments;
                 {codes}; {end}",
                at = at("1 minute")
            ),
            "admin_user_totps_confirmed_whole",
        ),
        check(
            "a code in slot 11",
            whole(&plain, &codes.replace("(1, 10)", "(2, 11)"), &end),
            "admin_user_recovery_codes_slot_of_ten",
        ),
        check(
            "a code with no tag",
            whole(
                &plain,
                &format!(
                    "{codes};
                     INSERT INTO admin_user_recovery_codes (admin_user_totp_id, slot)
                     SELECT max(id), 0 FROM admin_user_totps"
                ),
                &end,
            ),
            "admin_user_recovery_codes_of_a_totp_on",
        ),
        (
            "two codes of one tag",
            whole(&plain, &codes.replace("to_hex(slot)", "to_hex(slot / 2)"), &end),
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            "admin_user_recovery_codes_code_blind_index_unique",
        ),
    ];

    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&whole(&plain, codes, &end)).await.unwrap();
    assert_eq!(texts(&client, ENROLMENTS).await.unwrap(), ["confirmed f"]);
    let codes = texts(&client, CODES).await.unwrap();
    assert_eq!(codes, (1..=10).map(|slot| format!("{slot} t f")).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_totp_is_confirmed_once_and_one_is_on_for_an_admin() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();
    let again = format!(
        "{};
         INSERT INTO admin_user_totps (
           admin_user_id, enrolment_id, secret, confirmed_at, last_step_at, last_step
         )
         SELECT admin_user_id, id, {SECRET}, {at}, {at}, {}
         FROM admin_user_totp_enrolments",
        attempt("sign_in", "password", "wrong_password", "2 minutes"),
        step_of("2 minutes"),
        at = at("2 minutes")
    );

    let refusals = vec![check(
        "a second TOTP of an ended enrolment",
        again,
        "admin_user_totps_of_its_enrolment",
    )];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_totp_changes_only_as_its_step_moves_forward_and_as_it_is_removed_whole() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();
    let totp = "UPDATE admin_user_totps SET";
    let refusals = vec![
        check(
            "a last step moved back",
            format!("{totp} last_step = last_step - 1"),
            "admin_user_totps_fixed",
        ),
        check(
            "a last step kept by an update",
            format!("{totp} last_step = last_step"),
            "admin_user_totps_fixed",
        ),
        check(
            "a TOTP's enrolment changed",
            format!(
                "{totp} last_step = last_step + 1, last_step_at = {}, enrolment_id = 0",
                at("2 minutes")
            ),
            "admin_user_totps_fixed",
        ),
        check(
            "a last step moved at its last time",
            format!("{totp} last_step = last_step + 1"),
            "admin_user_totps_fixed",
        ),
        check(
            "a last step's time moved with its step kept",
            format!("{totp} last_step_at = {}", at("2 minutes")),
            "admin_user_totps_fixed",
        ),
        check(
            "a last step moved at an earlier time",
            format!("{totp} last_step = last_step + 1, last_step_at = {}", at("59 seconds")),
            "admin_user_totps_fixed",
        ),
        check(
            "a last step's time before its confirmation, past the trigger",
            format!(
                "ALTER TABLE admin_user_totps DISABLE TRIGGER admin_user_totps_changes;
                 {totp} last_step_at = {}",
                at("59 seconds")
            ),
            "admin_user_totps_stepped_after_confirmed",
        ),
        check(
            "a last step two past its time",
            format!("{totp} last_step = last_step + 4, last_step_at = {}", at("2 minutes")),
            "admin_user_totps_step_of_its_time",
        ),
        check(
            "a secret replaced as its step moves",
            format!(
                "{};
                 {totp} secret = decode(rpad('0003', 100, '08'), 'hex'),
                   last_step = last_step + 1, last_step_at = {at};
                 UPDATE admin_user_passwords SET set_at = {at}, password_hash = '{OTHER_HASH}',
                   source = 'chosen'",
                attempt("change_password", "password_and_totp", "succeeded", "2 minutes"),
                at = at("2 minutes")
            ),
            "admin_user_totps_fixed",
        ),
        check(
            "a last step moved by no attempt",
            format!("{totp} last_step = last_step + 1, last_step_at = {}", at("2 minutes")),
            "admin_user_totps_stepped_by_its_attempt",
        ),
        check(
            "a password changed with a code whose step is kept",
            format!(
                "{};
                 UPDATE admin_user_passwords SET set_at = {}, password_hash = '{OTHER_HASH}',
                   source = 'chosen'",
                attempt("change_password", "password_and_totp", "succeeded", "2 minutes"),
                at("2 minutes")
            ),
            "admin_user_auth_attempts_succeeded_with_its_step",
        ),
        check(
            "a TOTP removed with its secret",
            format!("{totp} removed_at = {}", at("2 minutes")),
            "admin_user_totps_removed_without_its_secret",
        ),
        check(
            "a TOTP removed before it was confirmed",
            format!("{totp} removed_at = {}, secret = NULL", at("59 seconds")),
            "admin_user_totps_removed_after_confirmed",
        ),
        check(
            "a TOTP removed with its codes' tags",
            format!(
                "{};
                 {totp} last_step = last_step + 1, last_step_at = {at};
                 {totp} removed_at = {at}, secret = NULL",
                attempt("remove_totp", "password_and_totp", "succeeded", "2 minutes"),
                at = at("2 minutes")
            ),
            "admin_user_totps_removed_whole",
        ),
        check(
            "a TOTP removed by no attempt",
            format!(
                "{totp} removed_at = {}, secret = NULL;
                 UPDATE admin_user_recovery_codes SET code_blind_index = NULL",
                at("2 minutes")
            ),
            "admin_user_totps_removed_whole",
        ),
        check(
            "a TOTP that is on deleted",
            "DELETE FROM admin_user_totps".to_owned(),
            "admin_user_totps_kept",
        ),
    ];

    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&remove("2 minutes")).await.unwrap();
    let removed = vec![
        check(
            "a removed TOTP's step moved",
            format!("{totp} last_step = last_step + 1"),
            "admin_user_totps_removed_fixed",
        ),
        check(
            "a removed TOTP's secret back",
            format!("{totp} secret = {SECRET}, removed_at = NULL"),
            "admin_user_totps_removed_fixed",
        ),
        check(
            "a removed TOTP deleted",
            "DELETE FROM admin_user_totps".to_owned(),
            "admin_user_totps_kept",
        ),
    ];
    let wrong = wrong_of(&client, removed).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let row = "SELECT concat_ws(' ', secret IS NULL, removed_at IS NOT NULL) FROM admin_user_totps";
    assert_eq!(texts(&client, row).await.unwrap(), ["t t"]);
    let codes = texts(&client, CODES).await.unwrap();
    assert_eq!(codes, (1..=10).map(|slot| format!("{slot} f f")).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_recovery_code_is_cleared_once_as_it_is_used_or_its_totp_removed() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();
    let code = "UPDATE admin_user_recovery_codes SET";
    let refusals = vec![
        check(
            "a code used with its tag",
            format!("{code} used_by_attempt_id = {LAST_ATTEMPT} WHERE slot = 1"),
            "admin_user_recovery_codes_fixed",
        ),
        check(
            "a code used with its tag, past the trigger",
            format!(
                "ALTER TABLE admin_user_recovery_codes
                   DISABLE TRIGGER admin_user_recovery_codes_changes;
                 {code} used_by_attempt_id = {LAST_ATTEMPT} WHERE slot = 1"
            ),
            "admin_user_recovery_codes_used_without_its_tag",
        ),
        check(
            "a code's tag changed",
            format!("{code} code_blind_index = decode(repeat('ff', 32), 'hex') WHERE slot = 1"),
            "admin_user_recovery_codes_fixed",
        ),
        check(
            "a code moved to another slot",
            format!("{code} slot = 11, code_blind_index = NULL WHERE slot = 1"),
            "admin_user_recovery_codes_fixed",
        ),
        check(
            "a code cleared unused while its TOTP is on",
            format!("{code} code_blind_index = NULL WHERE slot = 1"),
            "admin_user_recovery_codes_cleared_for_its_reason",
        ),
        check(
            "a code used by an attempt with a TOTP code",
            format!(
                "{code} code_blind_index = NULL, used_by_attempt_id = {LAST_ATTEMPT} WHERE slot = 1"
            ),
            "admin_user_recovery_codes_used_by_its_attempt",
        ),
        check(
            "an attempt whose code is used by another attempt",
            change_password_with_a_code("2 minutes", 1).replacen(
                &format!("used_by_attempt_id = {LAST_ATTEMPT}"),
                "used_by_attempt_id = (SELECT min(id) FROM admin_user_auth_attempts)",
                1,
            ),
            "admin_user_auth_attempts_succeeded_with_its_recovery_code",
        ),
        check(
            "a code used after its TOTP was removed, in the removal's transaction",
            format!(
                "{};
                 UPDATE admin_user_totps SET secret = NULL, removed_at = {};
                 {code} code_blind_index = NULL, used_by_attempt_id = {LAST_ATTEMPT}
                 WHERE slot = 2",
                attempt("remove_totp", "password_and_recovery_code", "succeeded", "2 minutes"),
                at("2 minutes")
            ),
            "admin_user_recovery_codes_cleared_for_its_reason",
        ),
        (
            "two codes used by one attempt",
            change_password_with_a_code("2 minutes", 1).replacen(
                "slot = 1 AND",
                "slot IN (1, 2) AND",
                1,
            ),
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            "admin_user_recovery_codes_used_by_attempt_id_unique",
        ),
        check(
            "an unused code deleted",
            "DELETE FROM admin_user_recovery_codes WHERE slot = 1".to_owned(),
            "admin_user_recovery_codes_kept",
        ),
    ];

    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&change_password_with_a_code("2 minutes", 1)).await.unwrap();
    let used = vec![
        check(
            "a used code used again",
            format!("{code} used_by_attempt_id = {LAST_ATTEMPT} WHERE slot = 1"),
            "admin_user_recovery_codes_cleared_fixed",
        ),
        check(
            "a used code's tag back",
            format!(
                "{code} code_blind_index = decode(repeat('ff', 32), 'hex'),
                   used_by_attempt_id = NULL
                 WHERE slot = 1"
            ),
            "admin_user_recovery_codes_cleared_fixed",
        ),
    ];
    let wrong = wrong_of(&client, used).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&remove("3 minutes")).await.unwrap();
    let removed = vec![check(
        "a cleared code used after its TOTP was removed",
        format!("{code} used_by_attempt_id = {LAST_ATTEMPT} WHERE slot = 2"),
        "admin_user_recovery_codes_cleared_fixed",
    )];
    let wrong = wrong_of(&client, removed).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let codes = texts(&client, CODES).await.unwrap();
    let mut expected = vec!["1 f t".to_owned()];
    expected.extend((2..=10).map(|slot| format!("{slot} f f")));
    assert_eq!(codes, expected);
}

#[tokio::test]
async fn a_recovery_code_used_to_remove_its_totp_is_used_and_the_rest_cleared() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();
    let at = at("2 minutes");
    let removed_with_a_code = format!(
        "{};
         UPDATE admin_user_recovery_codes SET code_blind_index = NULL,
           used_by_attempt_id = {LAST_ATTEMPT}
         WHERE slot = 3;
         UPDATE admin_user_totps SET secret = NULL, removed_at = {at};
         UPDATE admin_user_recovery_codes SET code_blind_index = NULL
         WHERE code_blind_index IS NOT NULL",
        attempt("remove_totp", "password_and_recovery_code", "succeeded", "2 minutes")
    );

    client.batch_execute(&removed_with_a_code).await.unwrap();

    let used =
        "SELECT slot::int4 FROM admin_user_recovery_codes WHERE used_by_attempt_id IS NOT NULL";
    let rows = client.query(used, &[]).await.unwrap();
    assert_eq!(rows.iter().map(|row| row.get::<_, i32>(0)).collect::<Vec<_>>(), [3]);
}

#[tokio::test]
async fn a_deactivated_admin_s_totp_and_codes_change_no_more() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();
    let deactivate = format!(
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
           ended_by = 'signed_out';
         UPDATE admin_users SET deactivated_at = {}",
        at("2 minutes")
    );
    client.batch_execute(&deactivate).await.unwrap();

    let refusals = vec![
        check(
            "a deactivated admin's step moved",
            "UPDATE admin_user_totps SET last_step = last_step + 1".to_owned(),
            "admin_users_deactivated_fixed",
        ),
        check(
            "a deactivated admin's code used",
            format!(
                "UPDATE admin_user_recovery_codes SET code_blind_index = NULL,
                   used_by_attempt_id = {LAST_ATTEMPT}
                 WHERE slot = 1"
            ),
            "admin_users_deactivated_fixed",
        ),
    ];
    let wrong = wrong_of(&client, refusals).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn an_attempt_asks_for_a_second_factor_exactly_when_its_admin_s_totp_is_on() {
    let (_test_database, client) = setup(&[]).await.unwrap();
    let when = "admin_user_auth_attempts_second_factor_when_the_totp_is_on";
    let off = vec![
        check(
            "a missing second factor while TOTP is off",
            attempt("sign_in", "password", "missing_second_factor", "1 minute"),
            when,
        ),
        check(
            "a TOTP removed while it is off",
            attempt("remove_totp", "password_and_totp", "wrong_password", "1 minute"),
            when,
        ),
        check(
            "a sign-in with a code that succeeds while TOTP is off",
            attempt("sign_in", "password_and_totp", "succeeded", "1 minute"),
            when,
        ),
        check(
            "a wrong second factor of a password alone",
            attempt("sign_in", "password", "wrong_second_factor", "1 minute"),
            "admin_user_auth_attempts_second_factor_of_its_method",
        ),
        check(
            "a TOTP confirmed with a password alone",
            attempt("confirm_totp", "password", "wrong_password", "1 minute"),
            "admin_user_auth_attempts_confirm_totp_with_its_code",
        ),
        check(
            "a TOTP confirmed with a recovery code",
            attempt("confirm_totp", "password_and_recovery_code", "wrong_password", "1 minute"),
            "admin_user_auth_attempts_confirm_totp_with_its_code",
        ),
        check(
            "a fresh sign-in of no admin",
            "INSERT INTO admin_user_auth_attempts (
               email_blind_index, kind, method, outcome, client_address, at
             ) VALUES (
               decode(repeat('02', 32), 'hex'), 'change_password', 'password', 'no_admin',
               '203.0.113.7', '2026-11-08 12:01:00+00'
             )"
            .to_owned(),
            "admin_user_auth_attempts_fresh_sign_in_on_a_session",
        ),
        check(
            "a TOTP confirmed that turned nothing on",
            attempt("confirm_totp", "password_and_totp", "succeeded", "1 minute"),
            "admin_user_auth_attempts_succeeded_with_its_change",
        ),
    ];

    let wrong = wrong_of(&client, off).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for allowed in [
        attempt("sign_in", "password_and_totp", "wrong_second_factor", "1 minute"),
        attempt("sign_in", "password_and_recovery_code", "wrong_second_factor", "1 minute"),
        attempt("change_password", "password_and_totp", "wrong_password", "1 minute"),
        attempt("confirm_totp", "password_and_totp", "wrong_second_factor", "1 minute"),
    ] {
        client.batch_execute(&allowed).await.unwrap();
    }
    client.batch_execute(&enrol("2 minutes")).await.unwrap();
    client.batch_execute(&confirm("3 minutes", 0)).await.unwrap();
    let on = vec![
        check(
            "a missing second factor of a code",
            attempt("sign_in", "password_and_totp", "missing_second_factor", "4 minutes"),
            "admin_user_auth_attempts_second_factor_of_its_method",
        ),
        check(
            "a TOTP confirmed while it is on",
            attempt("confirm_totp", "password_and_totp", "wrong_password", "4 minutes"),
            when,
        ),
        check(
            "a password change on a password alone while TOTP is on",
            format!(
                "{};
                 UPDATE admin_user_passwords SET set_at = {}, password_hash = '{OTHER_HASH}',
                   source = 'chosen'",
                attempt("change_password", "password", "succeeded", "4 minutes"),
                at("4 minutes")
            ),
            when,
        ),
        check(
            "a TOTP removed that is still on",
            attempt("remove_totp", "password_and_totp", "succeeded", "4 minutes"),
            "admin_user_auth_attempts_succeeded_with_its_change",
        ),
        check(
            "a success with a recovery code that is unused",
            format!(
                "{};
                 UPDATE admin_user_passwords SET set_at = {}, password_hash = '{OTHER_HASH}',
                   source = 'chosen'",
                attempt("change_password", "password_and_recovery_code", "succeeded", "4 minutes"),
                at("4 minutes")
            ),
            "admin_user_auth_attempts_succeeded_with_its_recovery_code",
        ),
    ];
    let wrong = wrong_of(&client, on).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for allowed in [
        attempt("sign_in", "password", "missing_second_factor", "4 minutes"),
        attempt("remove_totp", "password_and_totp", "wrong_second_factor", "4 minutes"),
    ] {
        client.batch_execute(&allowed).await.unwrap();
    }
}

const LOCKED_UNTIL: &str = "SELECT (extract(epoch FROM admin_users_locked_until(id) - created_at)
                              * 1000000)::int8
                            FROM admin_users";

#[tokio::test]
async fn a_wrong_or_missing_second_factor_counts_towards_the_lockout() {
    let (_test_database, client) =
        setup(&[&enrol("0 seconds"), &confirm("1 minute", 0)]).await.unwrap();
    let failures = [
        attempt("sign_in", "password_and_totp", "wrong_second_factor", "2 minutes"),
        attempt("sign_in", "password", "missing_second_factor", "2 minutes"),
        attempt(
            "change_password",
            "password_and_recovery_code",
            "wrong_second_factor",
            "2 minutes",
        ),
        attempt("remove_totp", "password", "missing_second_factor", "2 minutes"),
    ];
    for failure in &failures {
        client.batch_execute(failure).await.unwrap();
        let until = client.query_one(LOCKED_UNTIL, &[]).await.unwrap();
        assert_eq!(until.get::<_, Option<i64>>(0), None);
    }

    client
        .batch_execute(&attempt("sign_in", "password", "wrong_password", "2 minutes"))
        .await
        .unwrap();

    let until = client.query_one(LOCKED_UNTIL, &[]).await.unwrap();
    assert_eq!(until.get::<_, Option<i64>>(0), Some(3 * 60 * 1_000_000));
    let locked = vec![check(
        "a wrong second factor counted during the lockout",
        attempt("sign_in", "password_and_totp", "wrong_second_factor", "3 minutes - 1 microsecond"),
        "admin_user_auth_attempts_locked_out_when_the_admin_is",
    )];
    let wrong = wrong_of(&client, locked).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
