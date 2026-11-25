const LAST: i16 = database::queries::outbox::Policy::DEFAULT.tries_max().cast_signed();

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
    INSERT INTO key_checks (
      id, created_at, sensitive, regular, totp, admin_log, blind_index
    ) VALUES (
      TRUE, '2026-11-08 12:00:00+00', decode(rpad('0001', 62, '0'), 'hex'),
      decode(rpad('0002', 62, '0'), 'hex'), decode(rpad('0003', 62, '0'), 'hex'),
      decode(rpad('0004', 62, '0'), 'hex'), decode(repeat('01', 32), 'hex')
    );
    INSERT INTO outbox (
      address, payload, created_at, attempts, available_at, tries_max, pause_first_ms,
      pause_max_ms, revivals
    ) VALUES (
      'a-message', '{\"n\": 1}', '2026-11-08 12:00:00+00', 0, '2026-11-08 12:00:00+00', 12, 1000,
      600000, 0
    );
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
    SELECT id, 'sign_in', 'password', 'succeeded', '203.0.113.7', '2026-11-08 12:00:00+00'
    FROM admin_users;
    INSERT INTO admin_sessions (
      admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
    )
    SELECT id, decode(repeat('03', 32), 'hex'), '2026-11-08 12:00:00+00',
      '2026-11-08 12:00:00+00', (SELECT max(id) FROM admin_user_auth_attempts)
    FROM admin_users";

const ATTEMPT: &str = "INSERT INTO admin_user_auth_attempts \
                       (admin_user_id, kind, method, outcome, client_address, at)";

const REFUSALS: &[(&str, &str, tokio_postgres::error::SqlState)] = &[
    (
        "a sample with empty text",
        "UPDATE samples SET non_empty_text = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample with no bytes",
        "UPDATE samples SET non_empty_bytea = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample with no secret",
        "UPDATE samples SET secret = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret no longer than an id, a nonce and a tag",
        "UPDATE samples SET secret = decode(rpad('0001', 60, '0'), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret in the clear",
        "UPDATE samples SET secret = convert_to('123.456.789-09, of someone in São Paulo', 'UTF8')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret of a class other than Sensitive",
        "UPDATE samples SET secret = decode(rpad('0002', 62, '0'), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's note of no bytes",
        "UPDATE samples SET note = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's note in the clear",
        "UPDATE samples SET note = convert_to('a note in the clear, on someone in Recife', 'UTF8')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's note of a class other than Regular",
        "UPDATE samples SET note = decode(rpad('0001', 62, '0'), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret_blind_index of 31 bytes",
        "UPDATE samples SET secret_blind_index = decode(repeat('01', 31), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's secret_blind_index of 33 bytes",
        "UPDATE samples SET secret_blind_index = decode(repeat('01', 33), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's positive_smallint at zero",
        "UPDATE samples SET positive_smallint = 0",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's positive_integer at zero",
        "UPDATE samples SET positive_integer = 0",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's positive_bigint at zero",
        "UPDATE samples SET positive_bigint = 0",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_negative_smallint below zero",
        "UPDATE samples SET non_negative_smallint = -1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_negative_integer below zero",
        "UPDATE samples SET non_negative_integer = -1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's non_negative_bigint below zero",
        "UPDATE samples SET non_negative_bigint = -1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's tautology false",
        "UPDATE samples SET tautology = FALSE",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's uuidv7 of version 4",
        "UPDATE samples SET uuidv7 = '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample's uuidv7 of version 7 and Microsoft's variant",
        "UPDATE samples SET uuidv7 = '0190a1b2-c3d4-7e5f-ca6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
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
        tokio_postgres::error::SqlState::GENERATED_ALWAYS,
    ),
    (
        "a sample's public_id of version 4",
        "UPDATE samples SET public_id = '0190a1b2-c3d4-4e5f-8a6b-000000000001'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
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
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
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
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a sample whose public_id is of another millisecond than its created_at",
        "UPDATE samples SET created_at = created_at + INTERVAL '1 millisecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a sample archived before it was created",
        "UPDATE samples SET archived_at = created_at - INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's outcome without finished_at",
        "UPDATE cron_runs SET outcome = 'success'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's finished_at without an outcome",
        "UPDATE cron_runs SET finished_at = started_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's failure without an error",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error on a success",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'success', error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error on an interruption",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'interrupted', error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error on an abandonment",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'abandoned', error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error while it is open",
        "UPDATE cron_runs SET error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's failure with an empty error",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure', error = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's error longer than 1024 bytes",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure',
           error = repeat('é', 513)",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a second cron run of one id",
        "INSERT INTO cron_runs (id, key, interval_ms, slot, started_at, deadline)
         OVERRIDING SYSTEM VALUE
         SELECT id, 'another-cron', interval_ms, slot, started_at, deadline FROM cron_runs",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a cron's key in capitals",
        "UPDATE cron_runs SET key = 'A-Cron'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron's empty key",
        "UPDATE cron_runs SET key = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron's key of words joined by another character",
        "UPDATE cron_runs SET key = 'a_cron'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron's key that ends in a dash",
        "UPDATE cron_runs SET key = 'a-'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron's key of two dashes",
        "UPDATE cron_runs SET key = 'a--b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron's key longer than 64 bytes",
        "UPDATE cron_runs SET key = repeat('a', 65)",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run that starts before its slot",
        "UPDATE cron_runs SET slot = started_at + INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's interval of none",
        "UPDATE cron_runs SET interval_ms = 0",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's interval past a week",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline) VALUES (
           'another-cron', 604800001, TIMESTAMPTZ 'epoch', TIMESTAMPTZ 'epoch',
           TIMESTAMPTZ 'epoch' + INTERVAL '1 second'
         )",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run's slot that no interval of it starts",
        "UPDATE cron_runs SET slot = slot - INTERVAL '1 millisecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run that starts past its slot's interval",
        "UPDATE cron_runs SET started_at = slot + INTERVAL '1 minute',
           deadline = slot + INTERVAL '2 minutes'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run whose deadline is its start",
        "UPDATE cron_runs SET deadline = started_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run whose deadline is past a day after its start",
        "UPDATE cron_runs SET deadline = started_at + INTERVAL '24 hours 1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run whose deadline never comes",
        "UPDATE cron_runs SET deadline = 'infinity'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a cron run that finishes before it starts",
        "UPDATE cron_runs SET finished_at = started_at - INTERVAL '1 microsecond',
           outcome = 'success'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a second open run of one cron",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline) VALUES (
           'a-cron', 60000, '2026-11-08 12:01:00+00', '2026-11-08 12:01:01+00',
           '2026-11-08 12:02:01+00'
         )",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second run of one cron's slot",
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline, finished_at, outcome)
         VALUES (
           'a-cron', 60000, '2026-11-08 12:00:00+00', '2026-11-08 12:00:02+00',
           '2026-11-08 12:01:02+00', '2026-11-08 12:00:03+00', 'success'
         )",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second row of key checks",
        "INSERT INTO key_checks (id, created_at, sensitive, regular, totp, admin_log, blind_index)
         SELECT TRUE, created_at, sensitive, regular, totp, admin_log, blind_index FROM key_checks",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a key checks' id false",
        "UPDATE key_checks SET id = FALSE",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check of Sensitive of another class",
        "UPDATE key_checks SET sensitive = regular",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check of Regular of another class",
        "UPDATE key_checks SET regular = sensitive",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check of Totp of another class",
        "UPDATE key_checks SET totp = regular",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check of AdminLog of another class",
        "UPDATE key_checks SET admin_log = totp",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check in the clear",
        "UPDATE key_checks SET sensitive = convert_to('a key check, written by hand', 'UTF8')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a key check's tag of 31 bytes",
        "UPDATE key_checks SET blind_index = decode(repeat('01', 31), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's address in capitals",
        "UPDATE outbox SET address = 'A-Message'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's empty address",
        "UPDATE outbox SET address = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's address of words joined by another character",
        "UPDATE outbox SET address = 'a.message'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's address longer than 64 bytes",
        "UPDATE outbox SET address = repeat('a', 65)",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's id that the code gives",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at, tries_max,
           pause_first_ms, pause_max_ms, revivals)
         SELECT id + 1, address, payload, created_at, attempts, available_at, tries_max,
         pause_first_ms, pause_max_ms, revivals FROM outbox",
        tokio_postgres::error::SqlState::GENERATED_ALWAYS,
    ),
    (
        "a message's id that an update gives",
        "UPDATE outbox SET id = id + 1",
        tokio_postgres::error::SqlState::GENERATED_ALWAYS,
    ),
    (
        "a row of outbox with no id",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at, tries_max,
           pause_first_ms, pause_max_ms, revivals)
         OVERRIDING SYSTEM VALUE
         SELECT NULL, address, payload, created_at, attempts, available_at, tries_max,
         pause_first_ms, pause_max_ms, revivals FROM outbox",
        tokio_postgres::error::SqlState::NOT_NULL_VIOLATION,
    ),
    (
        "a second message of one id",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at, tries_max,
           pause_first_ms, pause_max_ms, revivals)
         OVERRIDING SYSTEM VALUE
         SELECT id, address, payload, created_at, attempts, available_at, tries_max,
         pause_first_ms, pause_max_ms, revivals FROM outbox",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a message's attempts below zero",
        "UPDATE outbox SET attempts = -1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's claim of version 4",
        "UPDATE outbox SET attempts = 1, claim = '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's empty error",
        "UPDATE outbox SET attempts = 1, last_error = ''",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's error longer than 1024 bytes",
        "UPDATE outbox SET attempts = 1, last_error = repeat('x', 1025)",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message claimed and never tried",
        "UPDATE outbox SET claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message never tried with an error",
        "UPDATE outbox SET last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message tried and put back with no error",
        "UPDATE outbox SET attempts = 1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message never tried",
        "UPDATE outbox SET dead_at = created_at, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message with no error",
        "UPDATE outbox SET attempts = 1, dead_at = created_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message that a claim holds",
        "UPDATE outbox SET attempts = 1, dead_at = created_at, last_error = 'refused',
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message that expires as it is sent",
        "UPDATE outbox SET expires_at = created_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message never tried, due at its expiry",
        "UPDATE outbox SET created_at = created_at - INTERVAL '1 hour', expires_at = available_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message put back, due at its expiry",
        "UPDATE outbox SET created_at = created_at - INTERVAL '1 hour', expires_at = available_at,
           attempts = 1, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message with no expiry",
        "UPDATE outbox SET expired_at = created_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message that a claim holds",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second', expired_at = created_at,
           attempts = 1, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message both dead and expired",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second', expired_at = created_at,
           attempts = 1, dead_at = created_at, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message tried, with no error",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second',
           expired_at = created_at + INTERVAL '1 second', attempts = 1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message never tried, with an error",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second',
           expired_at = created_at + INTERVAL '1 second', last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message claimed at its expiry",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second', attempts = 1,
           claim = '01a1bb07-9de8-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message that expires past a week after it is sent",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '168 hours 1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message that expires past a week after it is sent, across the clocks going back",
        "SET LOCAL TimeZone = 'Europe/Berlin';
         UPDATE outbox SET created_at = '2026-10-21 12:00:00+00',
           available_at = '2026-10-21 12:00:00+00',
           expires_at = TIMESTAMPTZ '2026-10-21 12:00:00+00' + INTERVAL '168 hours 1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message of no tries",
        "UPDATE outbox SET tries_max = 0",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's first pause past its longest",
        "UPDATE outbox SET pause_first_ms = pause_max_ms + 1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's revivals below zero",
        "UPDATE outbox SET revivals = -1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a dead message before its last try",
        "UPDATE outbox SET attempts = 1, dead_at = created_at, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a revived message with no error",
        "UPDATE outbox SET revivals = 1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a revived message, expired with no error",
        "UPDATE outbox SET revivals = 1, expires_at = created_at + INTERVAL '1 second',
           expired_at = created_at + INTERVAL '1 second'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message's attempts past the tries of its own",
        "UPDATE outbox SET tries_max = 2, attempts = 3,
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message put back after the last try of its own",
        "UPDATE outbox SET tries_max = 2, attempts = 2, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an admin's email in the clear",
        "UPDATE admin_users SET email = convert_to('someone@example.com, of Recife', 'UTF8')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an admin's email of a class other than Sensitive",
        "UPDATE admin_users SET email = decode(rpad('0002', 62, '0'), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an admin's email_blind_index of 31 bytes",
        "UPDATE admin_users SET email_blind_index = decode(repeat('01', 31), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a second admin of one email",
        "INSERT INTO admin_users (
           public_id, created_at, email, email_blind_index, created_on_host
         )
         SELECT '01a1bb07-9a00-7e5f-8a6b-000000000002', created_at, email, email_blind_index,
           created_on_host
         FROM admin_users",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a password of no admin",
        "INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
         SELECT admin_user_id + 1, source, password_hash, set_at FROM admin_user_passwords",
        tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
    ),
    (
        "a second password of one admin",
        "INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
         SELECT admin_user_id, source, password_hash, set_at FROM admin_user_passwords",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a password of a source no admin has",
        "UPDATE admin_user_passwords SET source = 'guessed'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
    (
        "an admin deactivated before it was made",
        "UPDATE admin_users SET deactivated_at = created_at - INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session's token digest of 31 bytes",
        "UPDATE admin_sessions SET token_sha256 = decode(repeat('03', 31), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a second session of one token",
        "INSERT INTO admin_users (
           public_id, created_at, email, email_blind_index, created_on_host
         )
         SELECT '01a1bb07-9a00-7e5f-8a6b-000000000002', created_at, email,
           decode(repeat('02', 32), 'hex'), created_on_host
         FROM admin_users;
         INSERT INTO admin_user_auth_attempts (
           admin_user_id, kind, method, outcome, client_address, at
         )
         SELECT max(id), 'sign_in', 'password', 'succeeded', '203.0.113.7', max(created_at)
         FROM admin_users;
         INSERT INTO admin_sessions (
           admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
         )
         SELECT (SELECT max(id) FROM admin_users), token_sha256, created_at, last_seen_at,
           (SELECT max(id) FROM admin_user_auth_attempts)
         FROM admin_sessions",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a second session of one admin",
        "INSERT INTO admin_user_auth_attempts (
           admin_user_id, kind, method, outcome, client_address, at
         )
         SELECT admin_user_id, kind, method, outcome, client_address, at
         FROM admin_user_auth_attempts;
         INSERT INTO admin_sessions (
           admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
         )
         SELECT admin_user_id, decode(repeat('04', 32), 'hex'), created_at, last_seen_at,
           (SELECT max(id) FROM admin_user_auth_attempts)
         FROM admin_sessions",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
    ),
    (
        "a session of no admin, which no sign-in of an admin made",
        "INSERT INTO admin_sessions (
           admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
         )
         SELECT admin_user_id + 1, decode(repeat('04', 32), 'hex'), created_at, last_seen_at,
           sign_in_attempt_id
         FROM admin_sessions",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session of no attempt",
        "UPDATE admin_sessions SET sign_in_attempt_id = sign_in_attempt_id + 1",
        tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
    ),
    (
        "a session's token cleared while it is open",
        "UPDATE admin_sessions SET token_sha256 = NULL",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session ended with its token",
        "UPDATE admin_sessions SET ended_at = last_seen_at, ended_by = 'signed_out'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session ended for no reason",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an open session with a reason it ended",
        "UPDATE admin_sessions SET ended_by = 'signed_out'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session ended before it was last seen",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'signed_out',
           ended_at = last_seen_at - INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session idle before its 30 minutes",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'idle',
           ended_at = last_seen_at + INTERVAL '30 minutes' - INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session expired before its 8 hours",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'expired',
           ended_at = created_at + INTERVAL '8 hours' - INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session replaced once its 8 hours had passed",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'replaced',
           last_seen_at = created_at + INTERVAL '7 hours 50 minutes',
           ended_at = created_at + INTERVAL '8 hours'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session deactivated once its 8 hours had passed",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'deactivated',
           last_seen_at = created_at + INTERVAL '7 hours 50 minutes',
           ended_at = created_at + INTERVAL '8 hours'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session replaced 30 minutes idle",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'replaced',
           ended_at = last_seen_at + INTERVAL '30 minutes'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session signed out 30 minutes idle",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'signed_out',
           ended_at = last_seen_at + INTERVAL '30 minutes'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session deactivated 30 minutes idle",
        "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'deactivated',
           ended_at = last_seen_at + INTERVAL '30 minutes'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session ended for a reason no session has",
        "UPDATE admin_sessions SET ended_by = 'forgotten'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
    (
        "a session seen before it was made",
        "UPDATE admin_sessions SET last_seen_at = created_at - INTERVAL '1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a session seen 8 hours after it was made",
        "UPDATE admin_sessions SET last_seen_at = created_at + INTERVAL '8 hours'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an admin whose public id isn't of its created_at",
        "UPDATE admin_users SET created_at = created_at + INTERVAL '1 millisecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an admin's password in the clear",
        "UPDATE admin_user_passwords SET password_hash = 'hunter2'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an admin's host of a name no kernel gives",
        "UPDATE admin_users SET created_on_host = 'pod; DROP TABLE admin_users'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt of an admin and an email",
        "UPDATE admin_user_auth_attempts SET email_blind_index = decode(repeat('01', 32), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt of neither an admin nor an email",
        "UPDATE admin_user_auth_attempts SET admin_user_id = NULL, outcome = 'no_admin'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt of an email with an outcome of an admin's",
        "UPDATE admin_user_auth_attempts SET admin_user_id = NULL,
           email_blind_index = decode(repeat('01', 32), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt of an admin that found no admin",
        "UPDATE admin_user_auth_attempts SET outcome = 'no_admin'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a password change of no admin",
        "UPDATE admin_user_auth_attempts SET admin_user_id = NULL,
           email_blind_index = decode(repeat('01', 32), 'hex'), outcome = 'no_admin',
           kind = 'change_password'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a password change of a deactivated admin",
        "UPDATE admin_user_auth_attempts SET kind = 'change_password', outcome = 'deactivated'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt of an email_blind_index of 31 bytes",
        "UPDATE admin_user_auth_attempts SET admin_user_id = NULL, outcome = 'no_admin',
           email_blind_index = decode(repeat('01', 31), 'hex')",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt of no admin row",
        "INSERT INTO admin_user_auth_attempts (
           admin_user_id, kind, method, outcome, client_address, at
         )
         SELECT admin_user_id + 1, 'sign_in', 'password', 'wrong_password', client_address, at
         FROM admin_user_auth_attempts",
        tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
    ),
    (
        "an attempt's address of a network",
        "UPDATE admin_user_auth_attempts SET client_address = '203.0.113.0/24'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt's IPv6 address of a network",
        "UPDATE admin_user_auth_attempts SET client_address = '2001:db8::/64'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt's IPv4 address written as IPv6",
        "UPDATE admin_user_auth_attempts SET client_address = '::ffff:203.0.113.7'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an attempt's address that isn't one",
        "UPDATE admin_user_auth_attempts SET client_address = 'localhost'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
    (
        "an attempt of a kind no attempt has",
        "UPDATE admin_user_auth_attempts SET kind = 'guessed'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
    (
        "an attempt of a method no attempt has",
        "UPDATE admin_user_auth_attempts SET method = 'guessed'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
    (
        "an attempt of an outcome no attempt has",
        "UPDATE admin_user_auth_attempts SET outcome = 'guessed'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
];

#[tokio::test]
async fn lets_through_each_statement_at_the_edge_of_an_expiry_s_rule() {
    let (_test_database, client) = setup().await.unwrap();
    let triggers = "ALTER TABLE outbox DISABLE TRIGGER outbox_message_kept";
    client.batch_execute(triggers).await.unwrap();
    let edges = [
        (
            "a session replaced the microsecond before its 8 hours pass",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'replaced',
               last_seen_at = created_at + INTERVAL '7 hours 50 minutes',
               ended_at = created_at + INTERVAL '8 hours' - INTERVAL '1 microsecond'",
        ),
        (
            "a session signed out the microsecond before it is 30 minutes idle",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'signed_out',
               ended_at = last_seen_at + INTERVAL '30 minutes' - INTERVAL '1 microsecond'",
        ),
        (
            "a session idle once its 8 hours have passed",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'idle',
               ended_at = created_at + INTERVAL '9 hours'",
        ),
        (
            "a message claimed the millisecond before its expiry",
            "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second', attempts = 1,
               claim = '01a1bb07-9de7-7e5f-8a6b-7c8d9e0f1a2b'",
        ),
        (
            "a message that expires a week after it is sent",
            "UPDATE outbox SET expires_at = created_at + INTERVAL '168 hours'",
        ),
        (
            "a message that expires a week after it is sent, across the clocks going forward",
            "SET LOCAL TimeZone = 'Europe/Berlin';
             UPDATE outbox SET created_at = '2026-03-25 12:00:00+00',
               available_at = '2026-03-25 12:00:00+00',
               expires_at = TIMESTAMPTZ '2026-03-25 12:00:00+00' + INTERVAL '168 hours'",
        ),
    ];

    let mut wrong = Vec::new();
    for (label, statement) in edges {
        let undone = format!("BEGIN; {statement}; ROLLBACK");
        if let Err(error) = client.batch_execute(&undone).await {
            wrong.push(format!("{label}: refused: {error:?}"));
            client.batch_execute("ROLLBACK").await.unwrap();
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_refused_pause_names_the_rule_it_breaks() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute("ALTER TABLE outbox DISABLE TRIGGER outbox_message_kept").await.unwrap();
    let statement = "UPDATE outbox SET pause_first_ms = pause_max_ms + 1";
    let refused = client.batch_execute(statement).await.unwrap_err();
    let refused = refused.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(
        refused,
        Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some("outbox_pauses_ordered")))
    );
}

#[tokio::test]
async fn the_store_s_retry_bounds_are_the_outbox_s() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute("ALTER TABLE outbox DISABLE TRIGGER outbox_message_kept").await.unwrap();
    let tries = database::queries::outbox::POLICY_TRIES_MAX;
    let shortest = database::queries::outbox::PAUSE_MIN.as_millis();
    let longest = database::queries::outbox::PAUSE_MAX.as_millis();
    let kept = [
        format!("UPDATE outbox SET tries_max = {tries}"),
        format!("UPDATE outbox SET pause_first_ms = {shortest}, pause_max_ms = {shortest}"),
        format!("UPDATE outbox SET pause_first_ms = {longest}, pause_max_ms = {longest}"),
    ];
    let refused = [
        (format!("UPDATE outbox SET tries_max = {}", tries + 1), "outbox_tries_max_bounds"),
        (
            format!("UPDATE outbox SET pause_first_ms = {}", shortest - 1),
            "positive_integer_positive",
        ),
        (format!("UPDATE outbox SET pause_max_ms = {}", longest + 1), "outbox_pause_max_bounds"),
    ];

    let mut wrong = Vec::new();
    for statement in kept {
        let undone = format!("BEGIN; {statement}; ROLLBACK");
        if let Err(error) = client.batch_execute(&undone).await {
            wrong.push(format!("{statement}: refused: {error:?}"));
            client.batch_execute("ROLLBACK").await.unwrap();
        }
    }
    for (statement, constraint) in refused {
        let ran = client.batch_execute(&statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        let expected = (&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some(constraint));
        if refused_by != Some(expected) {
            wrong.push(format!("{statement}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn lets_through_each_statement_at_the_edge_of_a_retry_policy_s_rule() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute("ALTER TABLE outbox DISABLE TRIGGER outbox_message_kept").await.unwrap();
    let edges = [
        ("a message of one try", "UPDATE outbox SET tries_max = 1"),
        (
            "a message dead at the last try of its own",
            "UPDATE outbox SET tries_max = 1, attempts = 1, dead_at = created_at,
               last_error = 'refused'",
        ),
        ("a revived message that waits", "UPDATE outbox SET revivals = 1, last_error = 'refused'"),
        (
            "a revived message, expired with its error",
            "UPDATE outbox SET revivals = 1, last_error = 'refused',
               expires_at = created_at + INTERVAL '1 second',
               expired_at = created_at + INTERVAL '1 second'",
        ),
    ];

    let mut wrong = Vec::new();
    for (label, statement) in edges {
        let undone = format!("BEGIN; {statement}; ROLLBACK");
        if let Err(error) = client.batch_execute(&undone).await {
            wrong.push(format!("{label}: refused: {error:?}"));
            client.batch_execute("ROLLBACK").await.unwrap();
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const SALT: &str = "BwcHBwcHBwcHBwcHBwcHBw";
const OUTPUT: &str = "IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo";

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
    ("key_checks", "totp"),
    ("key_checks", "admin_log"),
    ("key_checks", "blind_index"),
    ("outbox", "address"),
    ("outbox", "payload"),
    ("outbox", "created_at"),
    ("outbox", "attempts"),
    ("outbox", "available_at"),
    ("outbox", "tries_max"),
    ("outbox", "pause_first_ms"),
    ("outbox", "pause_max_ms"),
    ("outbox", "revivals"),
    ("admin_users", "public_id"),
    ("admin_users", "created_at"),
    ("admin_users", "email"),
    ("admin_users", "email_blind_index"),
    ("admin_users", "created_on_host"),
    ("admin_user_passwords", "source"),
    ("admin_user_passwords", "password_hash"),
    ("admin_user_passwords", "set_at"),
    ("admin_sessions", "admin_user_id"),
    ("admin_sessions", "created_at"),
    ("admin_sessions", "last_seen_at"),
    ("admin_sessions", "sign_in_attempt_id"),
    ("admin_user_auth_attempts", "kind"),
    ("admin_user_auth_attempts", "method"),
    ("admin_user_auth_attempts", "outcome"),
    ("admin_user_auth_attempts", "client_address"),
    ("admin_user_auth_attempts", "at"),
];

async fn setup()
-> Result<(database::testing::TestDatabase, tokio_postgres::Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute(FIXTURES).await?;
    Ok((test_database, client))
}

#[tokio::test]
async fn refuses_each_statement_that_breaks_a_rule() {
    let (_test_database, client) = setup().await.unwrap();
    let triggers = "ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
                    ALTER TABLE cron_runs DISABLE TRIGGER cron_runs_finish_once;
                    ALTER TABLE key_checks DISABLE TRIGGER key_checks_fixed;
                    ALTER TABLE outbox DISABLE TRIGGER outbox_message_kept;
                    ALTER TABLE admin_users DISABLE TRIGGER admin_users_changes;
                    ALTER TABLE admin_user_passwords
                      DISABLE TRIGGER admin_user_passwords_issued_at_creation;
                    ALTER TABLE admin_user_passwords DISABLE TRIGGER admin_user_passwords_changes;
                    ALTER TABLE admin_sessions DISABLE TRIGGER admin_sessions_changes;
                    ALTER TABLE admin_user_auth_attempts
                      DISABLE TRIGGER admin_user_auth_attempts_kept";
    client.batch_execute(triggers).await.unwrap();

    let nulls = NOT_NULL_COLUMNS.iter().map(|(table, column)| {
        let label = format!("a row of {table} with no {column}");
        (
            label,
            format!("UPDATE {table} SET {column} = NULL"),
            tokio_postgres::error::SqlState::NOT_NULL_VIOLATION,
        )
    });
    let listed = REFUSALS.iter().map(|(label, statement, expected)| {
        ((*label).to_owned(), (*statement).to_owned(), expected.clone())
    });

    let past = LAST + 1;
    let past_the_last_try = [
        (
            "a message's attempts past its tries",
            format!("UPDATE outbox SET attempts = {past}, last_error = 'refused'"),
        ),
        (
            "a message put back after its last try",
            format!("UPDATE outbox SET attempts = {LAST}, last_error = 'refused'"),
        ),
    ]
    .into_iter()
    .map(|(label, statement)| {
        (label.to_owned(), statement, tokio_postgres::error::SqlState::CHECK_VIOLATION)
    });
    let short_salt = &SALT[..20];
    let short_output = &OUTPUT[..40];
    let off_salt = format!("{}x", &SALT[..SALT.len() - 1]);
    let off_output = format!("{}p", &OUTPUT[..OUTPUT.len() - 1]);
    let not_argon2id = [
        ("empty", String::new()),
        ("bcrypt", "$2b$12$R9h/cIPz0gi.URNNX3kh2OPST9/PgBkqquzi.Ss7KIUgO2t0jWMUW".to_owned()),
        ("argon2i", format!("$argon2i$v=19$m=65536,t=3,p=4${SALT}${OUTPUT}")),
        ("argon2id v16", format!("$argon2id$v=16$m=65536,t=3,p=4${SALT}${OUTPUT}")),
        ("of no version", format!("$argon2id$m=65536,t=3,p=4${SALT}${OUTPUT}")),
        ("of a zero cost", format!("$argon2id$v=19$m=0,t=3,p=4${SALT}${OUTPUT}")),
        ("of weaker parameters", format!("$argon2id$v=19$m=19456,t=2,p=1${SALT}${OUTPUT}")),
        ("of stronger parameters", format!("$argon2id$v=19$m=65536,t=4,p=4${SALT}${OUTPUT}")),
        ("of a cost Argon2 refuses", format!("$argon2id$v=19$m=1,t=1,p=1${SALT}${OUTPUT}")),
        ("of a non-canonical salt", format!("$argon2id$v=19$m=65536,t=3,p=4${off_salt}${OUTPUT}")),
        ("of a non-canonical hash", format!("$argon2id$v=19$m=65536,t=3,p=4${SALT}${off_output}")),
        ("of a short salt", format!("$argon2id$v=19$m=65536,t=3,p=4${short_salt}${OUTPUT}")),
        ("of a short hash", format!("$argon2id$v=19$m=65536,t=3,p=4${SALT}${short_output}")),
        ("padded", format!("$argon2id$v=19$m=65536,t=3,p=4${SALT}==${OUTPUT}=")),
        ("of a key id", format!("$argon2id$v=19$m=65536,t=3,p=4,keyid=AAAA${SALT}${OUTPUT}")),
        (
            "with a line after it",
            format!("$argon2id$v=19$m=65536,t=3,p=4${SALT}${OUTPUT}\nhunter2"),
        ),
    ]
    .into_iter()
    .map(|(label, text)| {
        let label = format!("an admin's password hash {label}");
        let statement = format!("UPDATE admin_user_passwords SET password_hash = E'{text}'");
        (label, statement, tokio_postgres::error::SqlState::CHECK_VIOLATION)
    });

    let mut wrong = Vec::new();
    for (label, statement, expected) in
        listed.chain(past_the_last_try).chain(not_argon2id).chain(nulls)
    {
        match client.batch_execute(&statement).await {
            Ok(()) => wrong.push(format!("{label}: let through")),
            Err(error) if error.code() == Some(&expected) => {},
            Err(error) => wrong.push(format!("{label}: refused for another reason: {error:?}")),
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const CHANGES: &[(&str, &str, Option<tokio_postgres::error::SqlState>)] = &[
    (
        "a value of a sample that isn't archived",
        "UPDATE samples SET non_empty_text = 'b'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a sample's public_id",
        "UPDATE samples SET public_id = '01a1bb07-9a00-7e5f-8a6b-000000000009'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an update that leaves a sample as it was",
        "UPDATE samples SET created_at = created_at",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an archive that changes a value too",
        "UPDATE samples SET archived_at = created_at, non_empty_text = 'b'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    ("the archive", "UPDATE samples SET archived_at = created_at", None),
    (
        "an archived sample unarchived",
        "UPDATE samples SET archived_at = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an archived sample's time moved",
        "UPDATE samples SET archived_at = archived_at + INTERVAL '1 second'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a value of an archived sample",
        "UPDATE samples SET non_empty_text = 'b'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
];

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

const RUN_CHANGES: &[(&str, &str, Option<tokio_postgres::error::SqlState>)] = &[
    (
        "a value of an open run",
        "UPDATE cron_runs SET deadline = deadline + INTERVAL '1 second'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an update that leaves an open run as it was",
        "UPDATE cron_runs SET deadline = deadline",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a finish that changes a value too",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'success',
           deadline = deadline + INTERVAL '1 second'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "the finish",
        "UPDATE cron_runs SET finished_at = started_at, outcome = 'failure', error = 'refused'",
        None,
    ),
    (
        "a finished run reopened",
        "UPDATE cron_runs SET finished_at = NULL, outcome = NULL, error = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a finished run finished again",
        "UPDATE cron_runs SET outcome = 'success', error = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a finished run's time moved",
        "UPDATE cron_runs SET finished_at = finished_at + INTERVAL '1 second'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a finished run's key",
        "UPDATE cron_runs SET key = 'another-cron'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
];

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

const RUN_DELETES: &[(&str, &str, Option<tokio_postgres::error::SqlState>)] = &[
    (
        "an open run deleted",
        "DELETE FROM cron_runs",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a table with an open run truncated",
        "TRUNCATE cron_runs",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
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

const MESSAGE_CHANGES: &[(&str, &str, Option<tokio_postgres::error::SqlState>)] = &[
    (
        "a message's payload",
        "UPDATE outbox SET payload = '{\"n\": 2}'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's address",
        "UPDATE outbox SET address = 'another-message'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's time",
        "UPDATE outbox SET created_at = created_at + INTERVAL '1 second'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's id",
        "UPDATE outbox SET id = DEFAULT",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an expiry given to a message that was sent with none",
        "UPDATE outbox SET expires_at = created_at + INTERVAL '1 hour'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's tries",
        "UPDATE outbox SET tries_max = 3",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's first pause",
        "UPDATE outbox SET pause_first_ms = 2000",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's longest pause",
        "UPDATE outbox SET pause_max_ms = 2000",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a revival of a message that isn't dead",
        "UPDATE outbox SET revivals = 1",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a try that no claim counts",
        "UPDATE outbox SET attempts = 1, last_error = 'refused'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a claim that counts two tries",
        "UPDATE outbox SET attempts = 2, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a claim",
        "UPDATE outbox SET attempts = 1, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           available_at = available_at + INTERVAL '130 seconds'",
        None,
    ),
    (
        "a new claim that counts no try",
        "UPDATE outbox SET claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a claim that takes a try back",
        "UPDATE outbox SET attempts = 0, claim = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    ("a put back", "UPDATE outbox SET claim = NULL, last_error = 'refused'", None),
    (
        "its last claim",
        "UPDATE outbox SET attempts = 2, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d'",
        None,
    ),
    ("a death", "UPDATE outbox SET dead_at = created_at, claim = NULL", None),
    (
        "a dead message put back",
        "UPDATE outbox SET dead_at = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's error",
        "UPDATE outbox SET last_error = 'another'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message claimed",
        "UPDATE outbox SET attempts = 3, dead_at = NULL,
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival that isn't counted",
        "UPDATE outbox SET dead_at = NULL, attempts = 0",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival with its tries",
        "UPDATE outbox SET dead_at = NULL, revivals = 1",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival counted twice",
        "UPDATE outbox SET dead_at = NULL, attempts = 0, revivals = 2",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival that keeps it dead",
        "UPDATE outbox SET attempts = 0, revivals = 1",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival with another error",
        "UPDATE outbox SET dead_at = NULL, attempts = 0, revivals = 1,
           last_error = 'another'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival with more tries",
        "UPDATE outbox SET dead_at = NULL, attempts = 0, revivals = 1, tries_max = 3",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival with another payload",
        "UPDATE outbox SET dead_at = NULL, attempts = 0, revivals = 1,
           payload = '{\"n\": 2}'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a dead message's revival as a claim",
        "UPDATE outbox SET dead_at = NULL, attempts = 0, revivals = 1,
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a revival",
        "UPDATE outbox SET dead_at = NULL, attempts = 0, revivals = 1,
           available_at = available_at + INTERVAL '1 hour'",
        None,
    ),
    (
        "a revival taken back",
        "UPDATE outbox SET revivals = 0",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a revived message claimed",
        "UPDATE outbox SET attempts = 1, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2f'",
        None,
    ),
];

#[tokio::test]
async fn a_message_keeps_what_was_sent_and_a_dead_one_changes_only_to_wait_again() {
    let (_test_database, client) = setup().await.unwrap();
    let two_tries = "DELETE FROM outbox;
                     INSERT INTO outbox (
                       address, payload, created_at, attempts, available_at, tries_max,
                       pause_first_ms, pause_max_ms, revivals
                     ) VALUES (
                       'a-message', '{\"n\": 1}', '2026-11-08 12:00:00+00', 0,
                       '2026-11-08 12:00:00+00', 2
                     , 1000, 600000, 0)";
    client.batch_execute(two_tries).await.unwrap();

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
    let select = "SELECT payload::text, attempts::smallint, last_error::text, dead_at IS NULL,
                    revivals::integer, tries_max::smallint,
                    available_at - created_at = INTERVAL '1 hour 130 seconds'
                  FROM outbox";
    let row = client.query_one(select, &[]).await.unwrap();
    let read = (
        row.get::<_, String>(0),
        row.get::<_, i16>(1),
        row.get::<_, String>(2),
        row.get::<_, bool>(3),
        row.get::<_, i32>(4),
        row.get::<_, i16>(5),
        row.get::<_, bool>(6),
    );
    assert_eq!(read, ("{\"n\": 1}".to_owned(), 1, "refused".to_owned(), true, 1, 2, true));
}

const EXPIRING_MESSAGE_CHANGES: &[(&str, &str, Option<tokio_postgres::error::SqlState>)] = &[
    (
        "a message's expiry moved",
        "UPDATE outbox SET expires_at = expires_at + INTERVAL '1 hour'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "a message's expiry taken away",
        "UPDATE outbox SET expires_at = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an end as expired before its expiry, of a message that no claim holds",
        "UPDATE outbox SET expired_at = expires_at - INTERVAL '1 microsecond'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    ("its end as expired", "UPDATE outbox SET expired_at = expires_at", None),
    (
        "an expired message put back",
        "UPDATE outbox SET expired_at = NULL",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an expired message's time moved",
        "UPDATE outbox SET expired_at = expired_at + INTERVAL '1 second'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an expired message claimed",
        "UPDATE outbox SET attempts = 1, expired_at = NULL,
           claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
    (
        "an expired message left dead",
        "UPDATE outbox SET expired_at = NULL, dead_at = expired_at, attempts = 1,
           last_error = 'refused'",
        Some(tokio_postgres::error::SqlState::CHECK_VIOLATION),
    ),
];

#[tokio::test]
async fn a_message_s_expiry_is_kept_and_an_expired_one_changes_no_more() {
    let (_test_database, client) = setup().await.unwrap();
    let expiring = "DELETE FROM outbox;
                    INSERT INTO outbox (
                      address, payload, created_at, attempts, available_at, expires_at, tries_max,
                      pause_first_ms, pause_max_ms, revivals
                    ) VALUES (
                      'a-message', '{\"n\": 2}', '2026-11-08 12:00:00+00', 0,
                      '2026-11-08 12:00:00+00', '2026-11-08 12:01:00+00'
                    , 12, 1000, 600000, 0)";
    client.batch_execute(expiring).await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement, expected) in EXPIRING_MESSAGE_CHANGES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        let expected = expected.as_ref().map(|code| (code, Some("outbox_message_kept")));
        if refused_by != expected {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let select = "SELECT attempts::smallint, expires_at = created_at + INTERVAL '1 minute',
                    expired_at = expires_at, dead_at IS NULL
                  FROM outbox";
    let row = client.query_one(select, &[]).await.unwrap();
    let read = (row.get::<_, i16>(0), row.get(1), row.get(2), row.get(3));
    assert_eq!(read, (0, true, true, true));
}

#[tokio::test]
async fn a_cron_run_s_outcome_that_its_state_has_no_case_for_is_refused() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute("ALTER TYPE cron_outcome ADD VALUE 'skipped'").await.unwrap();

    let finish = "UPDATE cron_runs SET finished_at = started_at, outcome = 'skipped'";
    let refused = client.batch_execute(finish).await.unwrap_err();
    let refused = refused.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(
        refused,
        Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some("cron_runs_state")))
    );
}

#[tokio::test]
async fn an_interrupted_run_finishes_within_overdue_after_of_its_deadline() {
    let (_test_database, client) = setup().await.unwrap();
    let margin = database::queries::cron_runs::OVERDUE_AFTER.as_micros();
    let interrupt = |microseconds: u128| {
        format!(
            "UPDATE cron_runs SET outcome = 'interrupted',
               finished_at = deadline + INTERVAL '{microseconds} microseconds'"
        )
    };

    let refused = client.batch_execute(&interrupt(margin + 1)).await.unwrap_err();
    let refused = refused.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(
        refused,
        Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some("cron_runs_state")))
    );
    client.batch_execute(&interrupt(margin)).await.unwrap();
}

const KEY_CHECK_CHANGES: &[(&str, &str)] = &[
    ("a key check changed", "UPDATE key_checks SET sensitive = sensitive"),
    ("the key checks deleted", "DELETE FROM key_checks"),
    ("the key checks truncated", "TRUNCATE key_checks"),
];

#[tokio::test]
async fn the_key_checks_are_written_once() {
    let (_test_database, client) = setup().await.unwrap();

    let mut wrong = Vec::new();
    for (label, statement) in KEY_CHECK_CHANGES {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        if refused_by
            != Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some("key_checks_fixed")))
        {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let count = client.query_one("SELECT count(*) FROM key_checks", &[]).await.unwrap();
    assert_eq!(count.get::<_, i64>(0), 1);
}

const ADMIN_CHANGES: &[(&str, &str)] = &[
    (
        "an admin's email changed",
        "UPDATE admin_users SET email = decode(rpad('0001', 64, '0'), 'hex')",
    ),
    (
        "an admin's email_blind_index changed",
        "UPDATE admin_users SET email_blind_index = decode(repeat('02', 32), 'hex')",
    ),
    (
        "an admin's public id changed",
        "UPDATE admin_users SET public_id = '01a1bb07-9a00-7e5f-8a6b-000000000009'",
    ),
    (
        "an admin's created_at changed",
        "UPDATE admin_users SET created_at = created_at - INTERVAL '1 microsecond'",
    ),
    ("an admin's host changed", "UPDATE admin_users SET created_on_host = 'another-pod'"),
    (
        "an admin's deactivation and email changed together",
        "UPDATE admin_users SET deactivated_at = created_at,
           email = decode(rpad('0001', 64, '0'), 'hex')",
    ),
];

async fn refused_by(
    client: &tokio_postgres::Client,
    changes: &[(&str, &str)],
    constraint: &str,
) -> Vec<String> {
    let mut wrong = Vec::new();
    for (label, statement) in changes {
        let ran = client.batch_execute(statement).await;
        let refused_by = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused_by = refused_by.map(|error| (error.code(), error.constraint()));
        if refused_by != Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some(constraint)))
        {
            wrong.push(format!("{label}: {ran:?}"));
        }
    }
    wrong
}

const OTHER_HASH: &str = "$argon2id$v=19$m=65536,t=3,p=4$CAgICAgICAgICAgICAgICA$\
                          IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo";

#[tokio::test]
async fn an_admin_changes_only_its_deactivation() {
    let (_test_database, client) = setup().await.unwrap();

    let wrong = refused_by(&client, ADMIN_CHANGES, "admin_users_fixed").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    client.batch_execute(END_SESSION).await.unwrap();
    let deactivated = "UPDATE admin_users SET deactivated_at = created_at";
    assert_eq!(client.execute(deactivated, &[]).await.unwrap(), 1);
}

const END_SESSION: &str = "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
                             ended_by = 'signed_out'";

fn attempt(kind: &str, outcome: &str, at: &str) -> String {
    format!(
        "{ATTEMPT}
         SELECT id, '{kind}', 'password', '{outcome}', '203.0.113.7', created_at + {at}
         FROM admin_users"
    )
}

fn sign_in(outcome: &str, at: &str) -> String {
    attempt("sign_in", outcome, at)
}

fn after_microseconds(microseconds: i64) -> String {
    format!("{microseconds} * INTERVAL '1 microsecond'")
}

const LOCKED_UNTIL: &str = "SELECT (extract(epoch FROM admin_users_locked_until(id) - created_at)
                              * 1000000)::int8
                            FROM admin_users";

#[tokio::test]
async fn an_attempt_is_locked_out_exactly_while_its_admin_is() {
    let (_test_database, client) = setup().await.unwrap();
    let locked = "admin_user_auth_attempts_locked_out_when_the_admin_is";
    let early = sign_in("locked_out", "INTERVAL '1 hour'");
    let wrong = refused_by(&client, &[("locked out before any failure", &early)], locked).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for second in 1..=5 {
        let failed = sign_in("wrong_password", &format!("INTERVAL '{second} seconds'"));
        client.batch_execute(&failed).await.unwrap();
    }
    let before_its_end = "INTERVAL '65 seconds' - INTERVAL '1 microsecond'";

    let during = [
        sign_in("wrong_password", before_its_end),
        sign_in("succeeded", before_its_end),
        attempt("change_password", "wrong_password", before_its_end),
        attempt("change_password", "succeeded", before_its_end),
        sign_in("locked_out", "INTERVAL '65 seconds'"),
    ];
    let labels = [
        "a wrong password counted during the lockout",
        "a sign-in that succeeds during the lockout",
        "a wrong current password counted during the lockout",
        "a password change that succeeds during the lockout",
        "locked out once the lockout ended",
    ];
    let during: Vec<(&str, &str)> =
        labels.into_iter().zip(during.iter().map(String::as_str)).collect();
    let wrong = refused_by(&client, &during, locked).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&sign_in("locked_out", before_its_end)).await.unwrap();
    let change = attempt("change_password", "locked_out", before_its_end);
    client.batch_execute(&change).await.unwrap();
    client.batch_execute(&sign_in("wrong_password", "INTERVAL '65 seconds'")).await.unwrap();
    let until = client.query_one(LOCKED_UNTIL, &[]).await.unwrap().get::<_, Option<i64>>(0);
    assert_eq!(until, Some((65 + 2 * 60) * 1_000_000));
}

#[tokio::test]
async fn a_lockout_doubles_from_a_minute_to_an_hour_at_the_eleventh_failure_and_a_success_ends_it()
{
    let (_test_database, client) = setup().await.unwrap();
    let second = 1_000_000;
    let minute = 60 * second;
    let mut at = second;

    for failed in 1..=13 {
        client.batch_execute(&sign_in("wrong_password", &after_microseconds(at))).await.unwrap();

        let until = client.query_one(LOCKED_UNTIL, &[]).await.unwrap().get::<_, Option<i64>>(0);
        let lockout = (failed >= 5).then(|| (minute << (failed - 5).min(6)).min(60 * minute));
        assert_eq!(until, lockout.map(|lockout| at + lockout), "{failed}");
        at = until.unwrap_or(at + second);
    }

    let changed = format!(
        "{};
         UPDATE admin_user_passwords SET set_at = (SELECT max(at) FROM admin_user_auth_attempts),
           password_hash = '{OTHER_HASH}', source = 'chosen'",
        attempt("change_password", "succeeded", &after_microseconds(at))
    );
    client.batch_execute(&changed).await.unwrap();
    let until = client.query_one(LOCKED_UNTIL, &[]).await.unwrap().get::<_, Option<i64>>(0);
    assert_eq!(until, None);
    for _ in 1..=4 {
        client.batch_execute(&sign_in("wrong_password", &after_microseconds(at))).await.unwrap();
    }
    let until = client.query_one(LOCKED_UNTIL, &[]).await.unwrap().get::<_, Option<i64>>(0);
    assert_eq!(until, None);
}

#[tokio::test]
async fn an_attempt_is_deactivated_exactly_when_its_admin_is() {
    let (_test_database, client) = setup().await.unwrap();
    let deactivated = "admin_user_auth_attempts_deactivated_when_the_admin_is";
    let early = sign_in("deactivated", "INTERVAL '1 second'");
    let wrong = refused_by(&client, &[("deactivated while active", &early)], deactivated).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(END_SESSION).await.unwrap();
    client.batch_execute(DEACTIVATE).await.unwrap();

    let after = [
        sign_in("wrong_password", "INTERVAL '1 second'"),
        sign_in("locked_out", "INTERVAL '1 second'"),
        sign_in("succeeded", "INTERVAL '1 second'"),
    ];
    let labels = ["a wrong password", "locked out", "a sign-in that succeeds"];
    let after: Vec<(&str, &str)> =
        labels.into_iter().zip(after.iter().map(String::as_str)).collect();
    let wrong = refused_by(&client, &after, deactivated).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&sign_in("deactivated", "INTERVAL '1 second'")).await.unwrap();
}

#[tokio::test]
async fn an_attempt_that_succeeds_opens_its_session_or_sets_its_password_at_its_time() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute(END_SESSION).await.unwrap();
    let password = |at: &str| {
        format!(
            "UPDATE admin_user_passwords SET set_at = (SELECT max(at) FROM admin_user_auth_attempts)
               + {at}, password_hash = '{OTHER_HASH}', source = 'chosen'"
        )
    };
    let changed_later = format!(
        "{}; {}",
        attempt("change_password", "succeeded", "INTERVAL '1 second'"),
        password("INTERVAL '1 microsecond'")
    );
    let sign_in_alone = sign_in("succeeded", "INTERVAL '1 second'");
    let change_alone = attempt("change_password", "succeeded", "INTERVAL '1 second'");
    let changes = [
        ("a sign-in that opens no session", &*sign_in_alone),
        ("a password change that sets no password", &*change_alone),
        ("a password change that sets it at another time", &*changed_later),
    ];

    let constraint = "admin_user_auth_attempts_succeeded_with_its_change";
    let wrong = refused_by(&client, &changes, constraint).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let password_set = format!(
        "{}; {}",
        attempt("change_password", "succeeded", "INTERVAL '1 second'"),
        password("INTERVAL '0 seconds'")
    );
    client.batch_execute(&password_set).await.unwrap();
    let opened = format!(
        "{};
         INSERT INTO admin_sessions (
           admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
         )
         SELECT admin_user_id, decode(repeat('05', 32), 'hex'), at, at, id
         FROM admin_user_auth_attempts WHERE id = (SELECT max(id) FROM admin_user_auth_attempts)",
        sign_in("succeeded", "INTERVAL '2 seconds'")
    );
    client.batch_execute(&opened).await.unwrap();
}

#[tokio::test]
async fn an_email_of_no_admin_is_one_that_no_admin_has() {
    let (_test_database, client) = setup().await.unwrap();
    let of_email = |tag: &str| {
        format!(
            "{ATTEMPT_OF_AN_EMAIL}
             VALUES (decode(repeat('{tag}', 32), 'hex'), 'sign_in', 'password', 'no_admin',
               '203.0.113.7', '2026-11-08 12:00:00+00')"
        )
    };
    let of_admin = of_email("01");

    let changes = [("an attempt of an admin's email as of no admin", &*of_admin)];
    let wrong =
        refused_by(&client, &changes, "admin_user_auth_attempts_no_admin_of_its_email").await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&of_email("02")).await.unwrap();
}

const ATTEMPT_OF_AN_EMAIL: &str = "INSERT INTO admin_user_auth_attempts (
      email_blind_index, kind, method, outcome, client_address, at
    )";

#[tokio::test]
async fn an_attempt_is_never_changed_or_deleted() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute(&sign_in("wrong_password", "INTERVAL '1 second'")).await.unwrap();

    let changes = [
        ("an outcome changed", "UPDATE admin_user_auth_attempts SET outcome = 'wrong_password'"),
        (
            "an address changed",
            "UPDATE admin_user_auth_attempts SET client_address = '198.51.100.4'",
        ),
        ("a time changed", "UPDATE admin_user_auth_attempts SET at = at + INTERVAL '1 second'"),
        (
            "an attempt that made no session deleted",
            "DELETE FROM admin_user_auth_attempts WHERE outcome = 'wrong_password'",
        ),
    ];
    let wrong = refused_by(&client, &changes, "admin_user_auth_attempts_kept").await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let count = client.query_one("SELECT count(*) FROM admin_user_auth_attempts", &[]);
    assert_eq!(count.await.unwrap().get::<_, i64>(0), 2);
}

#[tokio::test]
async fn a_session_is_made_by_one_sign_in_of_its_admin_that_succeeded_at_its_time() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute(END_SESSION).await.unwrap();
    let other = format!(
        "{OTHER_ADMIN};
         INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
         SELECT id, 'issued', '{OTHER_HASH}', created_at FROM admin_users
         WHERE id NOT IN (SELECT admin_user_id FROM admin_user_passwords)"
    );
    client.batch_execute(&other).await.unwrap();
    let session_of = |attempt: &str| {
        format!(
            "{attempt};
             INSERT INTO admin_sessions (
               admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
             )
             SELECT min(id), decode(repeat('05', 32), 'hex'), min(created_at), min(created_at),
               (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users"
        )
    };
    let one = |sql: String| sql.replace("FROM admin_users", "FROM admin_users WHERE id = 1");
    let wrong_password = session_of(&one(sign_in("wrong_password", "INTERVAL '0 seconds'")));
    let later = session_of(&one(sign_in("succeeded", "INTERVAL '1 microsecond'")));
    let of_a_password =
        session_of(&one(attempt("change_password", "succeeded", "INTERVAL '0 seconds'")));
    let others = session_of(&sign_in("succeeded", "INTERVAL '0 seconds'").replace(
        "FROM admin_users",
        "FROM admin_users WHERE id = (SELECT max(id) FROM admin_users)",
    ));
    let changes = [
        ("a session of a wrong password", &*wrong_password),
        ("a session of a sign-in at another time", &*later),
        ("a session of a password change", &*of_a_password),
        ("a session of another admin's sign-in", &*others),
    ];

    let wrong = refused_by(&client, &changes, "admin_sessions_of_its_sign_in").await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let again = "INSERT INTO admin_sessions (
                   admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
                 )
                 SELECT admin_user_id, decode(repeat('05', 32), 'hex'), created_at, created_at,
                   sign_in_attempt_id
                 FROM admin_sessions";
    let ran = client.batch_execute(again).await;
    let refused = ran.as_ref().err().and_then(|error| error.as_db_error());
    let refused = refused.map(|error| (error.code(), error.constraint()));
    assert_eq!(
        refused,
        Some((
            &tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("admin_sessions_sign_in_attempt_id_unique")
        )),
        "{ran:?}"
    );
}

const DEACTIVATE: &str = "UPDATE admin_users SET deactivated_at = created_at";

const OPEN_SESSION: &str = "INSERT INTO admin_user_auth_attempts (
       admin_user_id, kind, method, outcome, client_address, at
     )
     SELECT id, 'sign_in', 'password', 'succeeded', '203.0.113.7', created_at FROM admin_users;
     INSERT INTO admin_sessions (
       admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
     )
     SELECT id, decode(repeat('05', 32), 'hex'), created_at, created_at,
       (SELECT max(id) FROM admin_user_auth_attempts)
     FROM admin_users";

async fn connect(
    test_database: &database::testing::TestDatabase,
) -> Result<tokio_postgres::Client, tokio_postgres::Error> {
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    Ok(client)
}

async fn waits_on_a_lock<T>(
    client: &tokio_postgres::Client,
    waiting: &tokio::task::JoinHandle<T>,
) -> Result<bool, tokio_postgres::Error> {
    let waits = "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'";
    for _ in 0..1000 {
        if waiting.is_finished() {
            return Ok(false);
        }
        if client.query_one(waits, &[]).await?.get::<_, i64>(0) == 1 {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    Ok(false)
}

fn refused_as(ran: &Result<(), tokio_postgres::Error>, constraint: &str) -> bool {
    let refused = ran.as_ref().err().and_then(|error| error.as_db_error());
    refused.map(|error| (error.code(), error.constraint()))
        == Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some(constraint)))
}

#[tokio::test]
async fn an_admin_is_deactivated_only_once_its_session_has_ended() {
    let (_test_database, client) = setup().await.unwrap();

    let changes = [("an admin deactivated with its session open", DEACTIVATE)];
    let wrong = refused_by(&client, &changes, "admin_users_deactivated_without_a_session").await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(END_SESSION).await.unwrap();
    assert_eq!(client.execute(DEACTIVATE, &[]).await.unwrap(), 1);
}

#[tokio::test]
async fn a_deactivation_waits_for_a_sign_in_in_flight_and_is_refused_once_it_commits() {
    let (test_database, client) = setup().await.unwrap();
    let signing_in = connect(&test_database).await.unwrap();
    let deactivating = connect(&test_database).await.unwrap();
    let sign_in = format!("BEGIN ISOLATION LEVEL READ COMMITTED; {END_SESSION}; {OPEN_SESSION}");
    signing_in.batch_execute(&sign_in).await.unwrap();

    let deactivate = format!("BEGIN ISOLATION LEVEL READ COMMITTED; {DEACTIVATE}; COMMIT");
    let deactivated =
        tokio::spawn(async move { deactivating.batch_execute(&deactivate).await.map(drop) });
    assert!(waits_on_a_lock(&client, &deactivated).await.unwrap());
    signing_in.batch_execute("COMMIT").await.unwrap();

    let ran = deactivated.await.unwrap();
    assert!(refused_as(&ran, "admin_users_deactivated_without_a_session"), "{ran:?}");
}

#[tokio::test]
async fn a_sign_in_waits_for_a_deactivation_in_flight_and_is_refused_once_it_commits() {
    let (test_database, client) = setup().await.unwrap();
    let deactivating = connect(&test_database).await.unwrap();
    let signing_in = connect(&test_database).await.unwrap();
    let deactivate = format!("BEGIN ISOLATION LEVEL READ COMMITTED; {END_SESSION}; {DEACTIVATE}");
    deactivating.batch_execute(&deactivate).await.unwrap();

    let sign_in = format!("BEGIN ISOLATION LEVEL READ COMMITTED; {OPEN_SESSION}; COMMIT");
    let signed_in = tokio::spawn(async move { signing_in.batch_execute(&sign_in).await.map(drop) });
    assert!(waits_on_a_lock(&client, &signed_in).await.unwrap());
    deactivating.batch_execute("COMMIT").await.unwrap();

    let ran = signed_in.await.unwrap();
    assert!(refused_as(&ran, "admin_user_auth_attempts_deactivated_when_the_admin_is"), "{ran:?}");
}

const OTHER_ADMIN: &str = "INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    )
    SELECT '01a1bb07-9a00-7e5f-8a6b-000000000002', created_at, email,
      decode(repeat('02', 32), 'hex'), created_on_host
    FROM admin_users";

#[tokio::test]
async fn an_admin_is_made_with_an_issued_password_and_keeps_it() {
    let (_test_database, client) = setup().await.unwrap();
    let first = |source: &str, set_at: &str| {
        format!(
            "{OTHER_ADMIN};
             INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
             SELECT id, '{source}', '{OTHER_HASH}', {set_at} FROM admin_users
             WHERE id NOT IN (SELECT admin_user_id FROM admin_user_passwords)"
        )
    };
    let chosen = first("chosen", "created_at");
    let later = first("issued", "created_at + INTERVAL '1 microsecond'");
    let changes = [("a first password chosen", &*chosen), ("a first password set later", &*later)];

    let wrong = refused_by(&client, &changes, "admin_user_passwords_issued_at_creation").await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let changes = [("an admin made without a password", OTHER_ADMIN)];
    let wrong = refused_by(&client, &changes, "admin_users_with_a_password").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let changes = [("an admin's password deleted", "DELETE FROM admin_user_passwords")];
    let wrong = refused_by(&client, &changes, "admin_user_passwords_kept").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let made = first("issued", "created_at");
    client.batch_execute(&made).await.unwrap();
    let count = client.query_one("SELECT count(*) FROM admin_user_passwords", &[]).await.unwrap();
    assert_eq!(count.get::<_, i64>(0), 2);
}

const PASSWORD_CHANGES: &[(&str, &str)] = &[
    (
        "a new hash at the same time",
        "UPDATE admin_user_passwords SET password_hash = '$argon2id$v=19$m=65536,t=3,p=4$\
           CQkJCQkJCQkJCQkJCQkJCQ$IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo'",
    ),
    (
        "a later time with the same hash",
        "UPDATE admin_user_passwords SET set_at = set_at + INTERVAL '1 second'",
    ),
    (
        "an earlier time with a new hash",
        "UPDATE admin_user_passwords SET set_at = set_at - INTERVAL '1 second',
           password_hash = '$argon2id$v=19$m=65536,t=3,p=4$\
           CQkJCQkJCQkJCQkJCQkJCQ$IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo'",
    ),
    ("a new source at the same time", "UPDATE admin_user_passwords SET source = 'issued'"),
];

fn chosen_an_hour_in(outcome: &str) -> String {
    format!(
        "{};
         UPDATE admin_user_passwords SET set_at = set_at + INTERVAL '1 hour',
           password_hash = '{OTHER_HASH}', source = 'chosen'",
        attempt("change_password", outcome, "INTERVAL '1 hour'")
    )
}

#[tokio::test]
async fn a_password_is_chosen_only_by_a_password_change_that_succeeded_at_its_time() {
    let (_test_database, client) = setup().await.unwrap();
    let alone = format!(
        "UPDATE admin_user_passwords SET set_at = set_at + INTERVAL '1 hour',
           password_hash = '{OTHER_HASH}', source = 'chosen'"
    );
    let wrong_current = chosen_an_hour_in("wrong_password");
    let sign_in_then = format!("{}; {alone}", sign_in("wrong_password", "INTERVAL '1 hour'"));
    let changes = [
        ("a password chosen with no attempt", &*alone),
        ("a password chosen at a wrong current password", &*wrong_current),
        ("a password chosen at a sign-in", &*sign_in_then),
    ];

    let constraint = "admin_user_passwords_chosen_by_its_attempt";
    let wrong = refused_by(&client, &changes, constraint).await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    client.batch_execute(&chosen_an_hour_in("succeeded")).await.unwrap();
    let issued = "UPDATE admin_user_passwords SET set_at = set_at + INTERVAL '1 hour',
                    source = 'issued', password_hash = $1::text::argon2id_hash";
    let hash = format!("$argon2id$v=19$m=65536,t=3,p=4${SALT}${OUTPUT}");
    assert_eq!(client.execute(issued, &[&hash]).await.unwrap(), 1);
}

#[tokio::test]
async fn a_password_changes_to_a_new_hash_at_a_later_time() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute(&chosen_an_hour_in("succeeded")).await.unwrap();

    let wrong = refused_by(&client, PASSWORD_CHANGES, "admin_user_passwords_set_later").await;

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let same = "UPDATE admin_user_passwords SET password_hash = password_hash";
    assert_eq!(client.execute(same, &[]).await.unwrap(), 1);
    let issued = format!(
        "UPDATE admin_user_passwords SET set_at = set_at + INTERVAL '1 hour',
           password_hash = '$argon2id$v=19$m=65536,t=3,p=4${SALT}${OUTPUT}', source = 'issued'"
    );
    assert_eq!(client.execute(&issued, &[]).await.unwrap(), 1);
    let moved = [(
        "a password moved to another admin",
        "UPDATE admin_user_passwords SET admin_user_id = admin_user_id + 1",
    )];
    let wrong = refused_by(&client, &moved, "admin_user_passwords_fixed").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_new_hash_at_the_same_time_is_a_rehash_under_other_parameters() {
    let (_test_database, client) = setup().await.unwrap();
    client
        .batch_execute(
            "ALTER DOMAIN argon2id_hash DROP CONSTRAINT argon2id_hash_phc;
             UPDATE admin_user_passwords SET password_hash = '$argon2id$v=19$m=19456,t=2,p=1$\
               BwcHBwcHBwcHBwcHBwcHBw$IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo',
               set_at = set_at + INTERVAL '1 second'",
        )
        .await
        .unwrap();

    let rehashed = "UPDATE admin_user_passwords SET password_hash = $1::text::argon2id_hash";
    assert_eq!(client.execute(rehashed, &[&OTHER_HASH]).await.unwrap(), 1);
    let wrong = refused_by(&client, &PASSWORD_CHANGES[..1], "admin_user_passwords_set_later").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_deactivated_admin_changes_no_more() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute(END_SESSION).await.unwrap();
    assert_eq!(client.execute(DEACTIVATE, &[]).await.unwrap(), 1);

    let changes = [
        ("deactivated again", "UPDATE admin_users SET deactivated_at = NULL"),
        (
            "a new password",
            "UPDATE admin_user_passwords SET set_at = set_at + INTERVAL '1 hour',
               password_hash = '$argon2id$v=19$m=65536,t=3,p=4$\
               CAgICAgICAgICAgICAgICA$IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo'",
        ),
    ];
    let wrong = refused_by(&client, &changes, "admin_users_deactivated_fixed").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let changes = [("a sign-in that succeeds", OPEN_SESSION)];
    let deactivated = "admin_user_auth_attempts_deactivated_when_the_admin_is";
    let wrong = refused_by(&client, &changes, deactivated).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let session = "INSERT INTO admin_user_auth_attempts (
                     admin_user_id, kind, method, outcome, client_address, at
                   )
                   SELECT id, 'sign_in', 'password', 'deactivated', '203.0.113.7', created_at
                   FROM admin_users;
                   INSERT INTO admin_sessions (
                     admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
                   )
                   SELECT id, decode(repeat('05', 32), 'hex'), created_at, created_at,
                     (SELECT max(id) FROM admin_user_auth_attempts)
                   FROM admin_users";
    let changes = [("a session", session)];
    let wrong = refused_by(&client, &changes, "admin_sessions_of_an_active_admin").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_session_starts_open_after_its_admin_s_password_and_ends_once_keeping_its_row() {
    let (_test_database, client) = setup().await.unwrap();

    let before = "INSERT INTO admin_user_auth_attempts (
                    admin_user_id, kind, method, outcome, client_address, at
                  )
                  SELECT admin_user_id, 'sign_in', 'password', 'succeeded', '203.0.113.7',
                    set_at - INTERVAL '1 microsecond'
                  FROM admin_user_passwords;
                  INSERT INTO admin_sessions (
                    admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
                  )
                  SELECT admin_user_id, decode(repeat('05', 32), 'hex'),
                    set_at - INTERVAL '1 microsecond', set_at,
                    (SELECT max(id) FROM admin_user_auth_attempts)
                  FROM admin_user_passwords";
    let ended = "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
                   ended_by = 'signed_out';
                 INSERT INTO admin_sessions (
                   admin_user_id, token_sha256, created_at, last_seen_at, ended_at, ended_by,
                   sign_in_attempt_id
                 )
                 SELECT admin_user_id, NULL, created_at, last_seen_at, ended_at, ended_by,
                   sign_in_attempt_id
                 FROM admin_sessions";
    let changes = [("before the password", before), ("already ended", ended)];
    let wrong = refused_by(&client, &changes, "admin_sessions_of_an_active_admin").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let changes = [
        (
            "a token changed",
            "UPDATE admin_sessions SET token_sha256 = decode(repeat('06', 32), 'hex')",
        ),
        (
            "seen earlier",
            "UPDATE admin_sessions SET last_seen_at = last_seen_at - INTERVAL '1 microsecond'",
        ),
        ("made later", "UPDATE admin_sessions SET created_at = created_at + INTERVAL '1 second'"),
    ];
    let wrong = refused_by(&client, &changes, "admin_sessions_fixed").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let seen = "UPDATE admin_sessions SET last_seen_at = last_seen_at + INTERVAL '1 minute'";
    assert_eq!(client.execute(seen, &[]).await.unwrap(), 1);
    let idle = "UPDATE admin_sessions SET token_sha256 = NULL, ended_by = 'idle',
                  ended_at = last_seen_at + INTERVAL '30 minutes'";
    assert_eq!(client.execute(idle, &[]).await.unwrap(), 1);
    let changes = [
        ("seen once ended", seen),
        (
            "opened again",
            "UPDATE admin_sessions SET token_sha256 = decode(repeat('06', 32), 'hex'),
               ended_at = NULL, ended_by = NULL",
        ),
        ("ended again", "UPDATE admin_sessions SET ended_by = 'signed_out'"),
    ];
    let wrong = refused_by(&client, &changes, "admin_sessions_ended_fixed").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let changes = [("an ended session deleted", "DELETE FROM admin_sessions")];
    let wrong = refused_by(&client, &changes, "admin_sessions_kept").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let next = "INSERT INTO admin_user_auth_attempts (
                  admin_user_id, kind, method, outcome, client_address, at
                )
                SELECT admin_user_id, 'sign_in', 'password', 'succeeded', '203.0.113.7', ended_at
                FROM admin_sessions;
                INSERT INTO admin_sessions (
                  admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
                )
                SELECT admin_user_id, decode(repeat('03', 32), 'hex'), ended_at, ended_at,
                  (SELECT max(id) FROM admin_user_auth_attempts)
                FROM admin_sessions";
    client.batch_execute(next).await.unwrap();
    let count = client.query_one("SELECT count(*) FROM admin_sessions", &[]).await.unwrap();
    assert_eq!(count.get::<_, i64>(0), 2);
}

#[tokio::test]
async fn an_admin_is_deleted_with_its_password_only_while_no_attempt_is_its_own() {
    let (_test_database, client) = setup().await.unwrap();

    let ran = client.batch_execute("DELETE FROM admin_users").await;

    let refused = ran.as_ref().err().and_then(|error| error.as_db_error());
    let refused = refused.map(|error| (error.code(), error.constraint()));
    assert_eq!(
        refused,
        Some((
            &tokio_postgres::error::SqlState::RESTRICT_VIOLATION,
            Some("admin_user_auth_attempts_admin_user_id_fkey")
        )),
        "{ran:?}"
    );
    let other = format!(
        "{OTHER_ADMIN};
         INSERT INTO admin_user_passwords (admin_user_id, source, password_hash, set_at)
         SELECT id, 'issued', '{OTHER_HASH}', created_at FROM admin_users
         WHERE id NOT IN (SELECT admin_user_id FROM admin_user_passwords)"
    );
    client.batch_execute(&other).await.unwrap();
    let deleted = "DELETE FROM admin_users
                   WHERE id NOT IN (SELECT admin_user_id FROM admin_user_auth_attempts)";
    assert_eq!(client.execute(deleted, &[]).await.unwrap(), 1);
    let left = "SELECT (SELECT count(*) FROM admin_users)
                  + (SELECT count(*) FROM admin_user_passwords)";
    let left = client.query_one(left, &[]).await.unwrap();
    assert_eq!(left.get::<_, i64>(0), 2);
    client.batch_execute("TRUNCATE admin_users CASCADE").await.unwrap();
    let left = "SELECT (SELECT count(*) FROM admin_sessions)
                  + (SELECT count(*) FROM admin_user_auth_attempts)";
    let left = client.query_one(left, &[]).await.unwrap();
    assert_eq!(left.get::<_, i64>(0), 0);
}
