const LAST: i16 = database::queries::outbox::Policy::DEFAULT.tries_max().cast_signed();

const FIXTURES: &str = "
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
      pause_max_ms, revivals, kind, concurrency
    ) VALUES (
      'a-message', '{\"n\": 1}', '2026-11-08 12:00:00+00', 0, '2026-11-08 12:00:00+00', 12, 1000,
      600000, 0, 'lasting', 'concurrent'
    );
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    ) VALUES (
      '01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00',
      decode(rpad('0001', 62, '0'), 'hex'), decode(repeat('01', 32), 'hex'),
      'serialmint-7d9f8b6c4-x2k8q'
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
           pause_first_ms, pause_max_ms, revivals, kind, concurrency)
         SELECT id + 1, address, payload, created_at, attempts, available_at, tries_max,
         pause_first_ms, pause_max_ms, revivals, kind, concurrency FROM outbox",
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
           pause_first_ms, pause_max_ms, revivals, kind, concurrency)
         OVERRIDING SYSTEM VALUE
         SELECT NULL, address, payload, created_at, attempts, available_at, tries_max,
         pause_first_ms, pause_max_ms, revivals, kind, concurrency FROM outbox",
        tokio_postgres::error::SqlState::NOT_NULL_VIOLATION,
    ),
    (
        "a second message of one id",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at, tries_max,
           pause_first_ms, pause_max_ms, revivals, kind, concurrency)
         OVERRIDING SYSTEM VALUE
         SELECT id, address, payload, created_at, attempts, available_at, tries_max,
         pause_first_ms, pause_max_ms, revivals, kind, concurrency FROM outbox",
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
        "UPDATE outbox SET kind = 'expiring', expires_at = created_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message never tried, due at its expiry",
        "UPDATE outbox SET created_at = created_at - INTERVAL '1 hour',
           kind = 'expiring', expires_at = available_at",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message put back, due at its expiry",
        "UPDATE outbox SET created_at = created_at - INTERVAL '1 hour',
           kind = 'expiring', expires_at = available_at,
           attempts = 1, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message that a claim holds",
        "UPDATE outbox SET kind = 'expiring',
           expires_at = created_at + INTERVAL '1 second', expired_at = created_at,
           attempts = 1, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message both dead and expired",
        "UPDATE outbox SET kind = 'expiring',
           expires_at = created_at + INTERVAL '1 second', expired_at = created_at,
           attempts = 1, dead_at = created_at, last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message tried, with no error",
        "UPDATE outbox SET kind = 'expiring', expires_at = created_at + INTERVAL '1 second',
           expired_at = created_at + INTERVAL '1 second', attempts = 1",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "an expired message never tried, with an error",
        "UPDATE outbox SET kind = 'expiring', expires_at = created_at + INTERVAL '1 second',
           expired_at = created_at + INTERVAL '1 second', last_error = 'refused'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message claimed at its expiry",
        "UPDATE outbox SET kind = 'expiring',
           expires_at = created_at + INTERVAL '1 second', attempts = 1,
           claim = '01a1bb07-9de8-7e5f-8a6b-7c8d9e0f1a2b'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message that expires past a week after it is sent",
        "UPDATE outbox SET kind = 'expiring',
           expires_at = created_at + INTERVAL '168 hours 1 microsecond'",
        tokio_postgres::error::SqlState::CHECK_VIOLATION,
    ),
    (
        "a message that expires past a week after it is sent, across the clocks going back",
        "SET LOCAL TimeZone = 'Europe/Berlin';
         UPDATE outbox SET created_at = '2026-10-21 12:00:00+00',
           available_at = '2026-10-21 12:00:00+00',
           kind = 'expiring',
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
        "UPDATE outbox SET revivals = 1,
           kind = 'expiring', expires_at = created_at + INTERVAL '1 second',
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
        "a message of a concurrency the outbox doesn't know",
        "UPDATE outbox SET concurrency = 'parallel'",
        tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
    ),
    (
        "a second claimed message of a serial address",
        "UPDATE outbox SET attempts = 1, claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b',
           concurrency = 'serial';
         INSERT INTO outbox (
           address, payload, created_at, attempts, available_at, claim, tries_max, pause_first_ms,
           pause_max_ms, revivals, kind, concurrency
         ) SELECT address, payload, created_at, 1, available_at,
             '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c', tries_max, pause_first_ms, pause_max_ms,
             revivals, kind, 'serial'
           FROM outbox",
        tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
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
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second', attempts = 1,
               claim = '01a1bb07-9de7-7e5f-8a6b-7c8d9e0f1a2b'",
        ),
        (
            "a message that expires a week after it is sent",
            "UPDATE outbox SET kind = 'expiring', expires_at = created_at + INTERVAL '168 hours'",
        ),
        (
            "a message that expires a week after it is sent, across the clocks going forward",
            "SET LOCAL TimeZone = 'Europe/Berlin';
             UPDATE outbox SET created_at = '2026-03-25 12:00:00+00',
               available_at = '2026-03-25 12:00:00+00',
               kind = 'expiring',
               expires_at = TIMESTAMPTZ '2026-03-25 12:00:00+00' + INTERVAL '168 hours'",
        ),
        (
            "an expiring message dead the microsecond before its expiry",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second',
               attempts = 12, last_error = 'refused',
               dead_at = created_at + INTERVAL '1 second' - INTERVAL '1 microsecond'",
        ),
        (
            "a message whose non-last try fails and expires before its expiry",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '2 seconds',
               attempts = 1, last_error = 'refused', expired_at = created_at",
        ),
        (
            "a message whose last try fails at its expiry",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second',
               attempts = 12, last_error = 'refused',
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

#[tokio::test]
async fn a_refused_pause_names_the_rule_it_breaks() {
    let (_test_database, client) = setup().await.unwrap();
    let statement = "UPDATE outbox SET pause_first_ms = pause_max_ms + 1";
    let refused = client.batch_execute(statement).await.unwrap_err();
    let refused = refused.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(
        refused,
        Some((&tokio_postgres::error::SqlState::CHECK_VIOLATION, Some("outbox_pauses_ordered")))
    );
}

#[tokio::test]
async fn a_message_whose_kind_and_expiry_disagree_is_refused_by_the_rule_that_ties_them() {
    let (_test_database, client) = setup().await.unwrap();
    let disagreeing = [
        (
            "a lasting message with an expiry",
            "UPDATE outbox SET expires_at = created_at + INTERVAL '1 second'",
        ),
        ("an expiring message with no expiry", "UPDATE outbox SET kind = 'expiring'"),
    ];
    let mut wrong = refused_by(&client, &disagreeing, "outbox_expiry_of_its_kind").await;
    let expired = [
        ("an expired lasting message", "UPDATE outbox SET expired_at = created_at"),
        (
            "an expiring message dead at its expiry",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second',
               attempts = 12, last_error = 'refused',
               dead_at = created_at + INTERVAL '1 second'",
        ),
        (
            "an unattempted message expired before its expiry",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second',
               expired_at = created_at + INTERVAL '1 second' - INTERVAL '1 microsecond'",
        ),
        (
            "a last try expired before its expiry",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second',
               attempts = 12, last_error = 'refused',
               expired_at = created_at + INTERVAL '1 second' - INTERVAL '1 microsecond'",
        ),
        (
            "a first claim with an error",
            "UPDATE outbox SET attempts = 1, last_error = 'refused',
               claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        ),
        (
            "a revived claim with no error",
            "UPDATE outbox SET attempts = 1, revivals = 1,
               claim = '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b'",
        ),
    ];
    wrong.extend(refused_by(&client, &expired, "outbox_state").await);
    let ttl = [
        (
            "an expiry short of a second",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '999 milliseconds'",
        ),
        (
            "an expiry of part of a second",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second 500 milliseconds'",
        ),
    ];
    wrong.extend(refused_by(&client, &ttl, "outbox_expires_after_sent").await);
    let ordered = [
        (
            "a message available before it was sent",
            "UPDATE outbox SET available_at = created_at - INTERVAL '1 microsecond'",
        ),
        (
            "a message dead before it was sent",
            "UPDATE outbox SET attempts = 12, last_error = 'refused',
               dead_at = created_at - INTERVAL '1 microsecond'",
        ),
        (
            "a message expired before it was sent",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second',
               attempts = 1, last_error = 'refused',
               expired_at = created_at - INTERVAL '1 microsecond'",
        ),
        (
            "a message with infinite created_at",
            "UPDATE outbox SET created_at = 'infinity', available_at = 'infinity'",
        ),
        ("a message with infinite available_at", "UPDATE outbox SET available_at = 'infinity'"),
        (
            "a message with infinite dead_at",
            "UPDATE outbox SET attempts = 12, last_error = 'refused', dead_at = 'infinity'",
        ),
        (
            "a message with infinite expired_at",
            "UPDATE outbox SET kind = 'expiring',
               expires_at = created_at + INTERVAL '1 second', expired_at = 'infinity'",
        ),
    ];
    wrong.extend(refused_by(&client, &ordered, "outbox_timestamps_ordered").await);
    let id = [(
        "a message with a zero id",
        "INSERT INTO outbox (id, address, payload, created_at, attempts, available_at, tries_max,
           pause_first_ms, pause_max_ms, revivals, kind, concurrency)
         OVERRIDING SYSTEM VALUE
         SELECT 0, address, payload, created_at, attempts, available_at, tries_max,
           pause_first_ms, pause_max_ms, revivals, kind, concurrency FROM outbox",
    )];
    wrong.extend(refused_by(&client, &id, "outbox_id_positive").await);
    let unnamed = client.batch_execute("UPDATE outbox SET kind = 'forever'").await.unwrap_err();
    let unnamed = unnamed.as_db_error().map(tokio_postgres::error::DbError::code);
    assert_eq!(unnamed, Some(&tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn the_store_s_retry_bounds_are_the_outbox_s() {
    let (_test_database, client) = setup().await.unwrap();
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
               kind = 'expiring', expires_at = created_at + INTERVAL '1 second',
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
    ("outbox", "kind"),
    ("outbox", "concurrency"),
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
    let triggers = "ALTER TABLE key_checks DISABLE TRIGGER key_checks_fixed;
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

const OTHER_ADMIN: &str = "INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    )
    SELECT '01a1bb07-9a00-7e5f-8a6b-000000000002', created_at, email,
      decode(repeat('02', 32), 'hex'), created_on_host
    FROM admin_users";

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

#[tokio::test]
async fn an_open_session_is_of_an_active_admin_and_its_succeeded_sign_in() {
    let (_test_database, client) = setup().await.unwrap();
    client.batch_execute(OTHER_ADMIN).await.unwrap();
    let other_sign_in = "
        INSERT INTO admin_user_auth_attempts (
          admin_user_id, kind, method, outcome, client_address, at
        )
        SELECT max(id), 'sign_in', 'password', 'succeeded', '203.0.113.7', max(created_at)
        FROM admin_users;
        INSERT INTO admin_user_auth_attempts (
          admin_user_id, kind, method, outcome, client_address, at
        )
        SELECT min(id), 'sign_in', 'password', 'wrong_password', '203.0.113.7', min(created_at)
        FROM admin_users;
        INSERT INTO admin_user_auth_attempts (
          admin_user_id, kind, method, outcome, client_address, at
        )
        SELECT min(id), 'change_password', 'password', 'succeeded', '203.0.113.7', min(created_at)
        FROM admin_users;
        UPDATE admin_users SET deactivated_at = created_at
        WHERE id = (SELECT max(id) FROM admin_users)";
    client.batch_execute(other_sign_in).await.unwrap();

    let refusals = [
        (
            "an admin deactivated while its session is open",
            "UPDATE admin_users SET deactivated_at = created_at
             WHERE id = (SELECT min(id) FROM admin_users)",
            "admin_sessions_open_of_an_active_admin",
        ),
        (
            "a session opened for a deactivated admin",
            "INSERT INTO admin_sessions (
               admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
             )
             SELECT id, decode(repeat('04', 32), 'hex'), created_at, created_at,
               (SELECT id FROM admin_user_auth_attempts
                WHERE admin_user_id = admin_users.id AND kind = 'sign_in' AND outcome = 'succeeded')
             FROM admin_users WHERE id = (SELECT max(id) FROM admin_users)",
            "admin_sessions_open_of_an_active_admin",
        ),
        (
            "a session of another admin's succeeded sign-in",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
               ended_by = 'signed_out';
             INSERT INTO admin_sessions (
               admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
             )
             SELECT min(id), decode(repeat('05', 32), 'hex'), min(created_at), min(created_at),
               (SELECT id FROM admin_user_auth_attempts
                WHERE admin_user_id = (SELECT max(id) FROM admin_users)
                  AND kind = 'sign_in' AND outcome = 'succeeded')
             FROM admin_users",
            "admin_sessions_of_its_sign_in",
        ),
        (
            "a session of a failed sign-in",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
               ended_by = 'signed_out';
             INSERT INTO admin_sessions (
               admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
             )
             SELECT min(id), decode(repeat('06', 32), 'hex'), min(created_at), min(created_at),
               (SELECT id FROM admin_user_auth_attempts WHERE outcome = 'wrong_password')
             FROM admin_users",
            "admin_sessions_of_its_sign_in",
        ),
        (
            "a session of a password change",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
               ended_by = 'signed_out';
             INSERT INTO admin_sessions (
               admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
             )
             SELECT min(id), decode(repeat('07', 32), 'hex'), min(created_at), min(created_at),
               (SELECT id FROM admin_user_auth_attempts WHERE kind = 'change_password')
             FROM admin_users",
            "admin_sessions_of_its_sign_in",
        ),
        (
            "a session made at another time than its sign-in",
            "UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
               ended_by = 'signed_out';
             INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT min(id), 'sign_in', 'password', 'succeeded', '203.0.113.7', min(created_at)
             FROM admin_users;
             INSERT INTO admin_sessions (
               admin_user_id, token_sha256, created_at, last_seen_at, sign_in_attempt_id
             )
             SELECT min(id), decode(repeat('08', 32), 'hex'),
               min(created_at) + INTERVAL '1 second', min(created_at) + INTERVAL '1 second',
               (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            "admin_sessions_of_its_sign_in",
        ),
    ];

    let mut wrong = Vec::new();
    for (label, statement, constraint) in refusals {
        let ran = client.batch_execute(&format!("BEGIN; {statement}; ROLLBACK")).await;
        let refused = ran.as_ref().err().and_then(|error| error.as_db_error());
        let refused = refused.map(|error| (error.code(), error.constraint()));
        let expected = (&tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION, Some(constraint));
        if refused != Some(expected) {
            wrong.push(format!("{label}: {ran:?}"));
        }
        client.batch_execute("ROLLBACK").await.unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let end_and_deactivate = "
        UPDATE admin_sessions SET token_sha256 = NULL, ended_at = last_seen_at,
          ended_by = 'deactivated';
        UPDATE admin_users SET deactivated_at = created_at
        WHERE id = (SELECT min(id) FROM admin_users)";
    client.batch_execute(end_and_deactivate).await.unwrap();
    let reopened = client
        .batch_execute(
            "UPDATE admin_sessions SET token_sha256 = decode(repeat('09', 32), 'hex'),
               ended_at = NULL, ended_by = NULL",
        )
        .await
        .unwrap_err();
    let reopened = reopened.as_db_error().map(|error| (error.code(), error.constraint()));
    assert_eq!(
        reopened,
        Some((
            &tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("admin_sessions_open_of_an_active_admin")
        ))
    );
}

#[tokio::test]
async fn mint_unit_all_names_every_label_of_the_mint_unit_enum() {
    let (_test_database, client) = setup().await.unwrap();
    let rows = client.query("SELECT unnest(enum_range(NULL::mint_unit))::text", &[]).await.unwrap();
    let labels: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    let all: Vec<&str> =
        database::queries::keysets::MintUnit::ALL.iter().map(|unit| unit.as_str()).collect();
    assert_eq!(labels, all);
}

#[tokio::test]
async fn keysets_enforce_one_active_per_unit_and_provenance() {
    let (_test_database, client) = setup().await.unwrap();

    let initial = "
        INSERT INTO keysets (
          keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at
        ) VALUES (
          decode('01' || repeat('aa', 32), 'hex'), 'sat', 0, 0, '2026-11-29 12:00:00+00'
        )";
    client.batch_execute(initial).await.unwrap();

    let mut wrong = Vec::new();
    for column in
        ["keyset_id", "unit", "derivation_index", "input_fee_parts_per_thousand", "created_at"]
    {
        let statement = format!("BEGIN; UPDATE keysets SET {column} = NULL; ROLLBACK");
        let ran = client.batch_execute(&statement).await;
        let refused = ran
            .as_ref()
            .err()
            .and_then(|error| error.as_db_error())
            .map(tokio_postgres::error::DbError::code);
        if refused != Some(&tokio_postgres::error::SqlState::NOT_NULL_VIOLATION) {
            wrong.push(format!("keysets.{column} NOT NULL: got {ran:?}"));
        }
        client.batch_execute("ROLLBACK").await.unwrap();
    }

    let derivation_index_past_max = format!(
        "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('bb', 32), 'hex'), 'sat', {past_max}, 0,
               '2026-11-29 12:01:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
        past_max = database::queries::keysets::DERIVATION_INDEX_MAX + 1,
    );
    let input_fee_past_max = format!(
        "UPDATE keysets SET input_fee_parts_per_thousand = {past_max}",
        past_max = database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX + 1,
    );
    let refusals = [
        (
            "a second active keyset for the same unit",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('bb', 32), 'hex'), 'sat', 1, 100,
               '2026-11-29 12:01:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("keysets_one_active_per_unit"),
        ),
        (
            "a duplicate keyset_id after deactivation",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('aa', 32), 'hex'), 'sat', 1, 0,
               '2026-11-29 12:01:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("keysets_keyset_id_unique"),
        ),
        (
            "a duplicate derivation_index for the same unit",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at
             ) VALUES (
               decode('01' || repeat('cc', 32), 'hex'), 'sat', 0, 0, '2026-11-29 12:01:00+00'
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("keysets_derivation_index_unique"),
        ),
        (
            "a derivation_index at the cap",
            derivation_index_past_max.as_str(),
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keyset_derivation_index_bounds"),
        ),
        (
            "a negative derivation_index",
            "UPDATE keysets SET derivation_index = -1",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keyset_derivation_index_bounds"),
        ),
        (
            "a fee above the cap",
            input_fee_past_max.as_str(),
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keyset_input_fee_bounds"),
        ),
        (
            "a negative fee",
            "UPDATE keysets SET input_fee_parts_per_thousand = -1",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keyset_input_fee_bounds"),
        ),
        (
            "a v1 keyset id",
            "UPDATE keysets SET keyset_id = decode('00' || repeat('aa', 7), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_v2_id"),
        ),
        (
            "an infinite created_at",
            "UPDATE keysets SET created_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_timestamps_finite"),
        ),
        (
            "an initial keyset with an admin creator",
            "UPDATE keysets SET created_by_admin_user_id = (SELECT min(id) FROM admin_users),
               created_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_initial_without_admin"),
        ),
        (
            "a non-initial keyset without an admin creator",
            "UPDATE keysets SET derivation_index = 1",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_initial_without_admin"),
        ),
        (
            "a keyset created with admin but no attempt",
            "UPDATE keysets SET derivation_index = 1,
               created_by_admin_user_id = (SELECT min(id) FROM admin_users)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_created_with_its_attempt"),
        ),
        (
            "a keyset deactivated before creation",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 11:59:59+00'
             FROM admin_users;
             UPDATE keysets SET deactivated_at = '2026-11-29 11:59:59+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_deactivated_after_created"),
        ),
        (
            "a keyset deactivated without admin provenance",
            "UPDATE keysets SET deactivated_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_deactivated_with_its_admin"),
        ),
        (
            "a keyset deactivated with admin but no attempt",
            "UPDATE keysets SET deactivated_at = created_at,
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_deactivated_with_its_attempt"),
        ),
        (
            "a keyset referencing a failed attempt for creation",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'wrong_password', '203.0.113.7',
               '2026-11-29 12:02:00+00'
             FROM admin_users;
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('dd', 32), 'hex'), 'sat', 1, 0,
               '2026-11-29 12:02:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_created_by_succeeded_attempt"),
        ),
        (
            "a keyset referencing a failed attempt for deactivation",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'wrong_password', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts)",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_deactivated_by_succeeded_attempt"),
        ),
        (
            "a keyset created and deactivated by the same attempt",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:02:00+00'
             FROM admin_users;
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id,
               deactivated_at, deactivated_by_admin_user_id, deactivated_by_attempt_id
             )
             SELECT decode('01' || repeat('ee', 32), 'hex'), 'sat', 1, 0,
               '2026-11-29 12:02:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts),
               '2026-11-29 12:02:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("keysets_distinct_attempts"),
        ),
        (
            "a keyset with an unsupported unit",
            "UPDATE keysets SET unit = 'usd'",
            tokio_postgres::error::SqlState::INVALID_TEXT_REPRESENTATION,
            None,
        ),
        (
            "a keyset deactivated by a succeeded sign_in attempt",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'sign_in', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts)",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_deactivated_by_succeeded_attempt"),
        ),
        (
            "a keyset created by a succeeded sign_in attempt",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'sign_in', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:02:00+00'
             FROM admin_users;
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('dd', 32), 'hex'), 'sat', 1, 0,
               '2026-11-29 12:02:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_created_by_succeeded_attempt"),
        ),
        (
            "a rotated keyset skipping a derivation index",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('bb', 32), 'hex'), 'sat', 2, 0,
               '2026-11-29 12:01:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_rotated_from_previous"),
        ),
        (
            "a rotated keyset created by a different attempt than its predecessor deactivation",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:02:00+00'
             FROM admin_users;
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('bb', 32), 'hex'), 'sat', 1, 0,
               '2026-11-29 12:02:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_rotated_from_previous"),
        ),
        (
            "reactivating a superseded keyset",
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:01:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:01:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts);
             INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
               created_by_admin_user_id, created_by_attempt_id
             )
             SELECT decode('01' || repeat('bb', 32), 'hex'), 'sat', 1, 0,
               '2026-11-29 12:01:00+00', id, (SELECT max(id) FROM admin_user_auth_attempts)
             FROM admin_users;
             INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             )
             SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
               '2026-11-29 12:02:00+00'
             FROM admin_users;
             UPDATE keysets SET
               deactivated_at = '2026-11-29 12:02:00+00',
               deactivated_by_admin_user_id = (SELECT min(id) FROM admin_users),
               deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts)
             WHERE derivation_index = 1;
             UPDATE keysets SET
               deactivated_at = NULL,
               deactivated_by_admin_user_id = NULL,
               deactivated_by_attempt_id = NULL
             WHERE derivation_index = 0",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("keysets_rotated_from_previous"),
        ),
    ];

    for (label, statement, expected_state, expected_constraint) in refusals {
        let ran = client.batch_execute(&format!("BEGIN; {statement}; ROLLBACK")).await;
        let refused = ran
            .as_ref()
            .err()
            .and_then(|error| error.as_db_error())
            .map(|error| (error.code(), error.constraint()));
        if refused != Some((&expected_state, expected_constraint)) {
            wrong.push(format!(
                "{label}: expected ({expected_state:?}, {expected_constraint:?}), got {ran:?}"
            ));
        }
        client.batch_execute("ROLLBACK").await.unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn proofs_and_blind_signatures_enforce_amount_length_and_timestamp_bounds() {
    let (_test_database, client) = setup().await.unwrap();

    client
        .batch_execute(
            "INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at
             ) VALUES (
               decode('01' || repeat('aa', 32), 'hex'), 'sat', 0, 0, '2026-11-29 12:00:00+00'
             );
             INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
             ) VALUES (
               decode('02' || repeat('11', 32), 'hex'),
               (SELECT id FROM keysets LIMIT 1),
               8,
               'secret-1',
               decode('03' || repeat('22', 32), 'hex'),
               '2026-11-29 12:01:00+00',
               '2026-11-29 12:01:00+00'
             );
             INSERT INTO blinded_messages (blinded_message) VALUES (
               decode('02' || repeat('33', 32), 'hex')
             );
             INSERT INTO blind_signatures (
               blinded_message, keyset_id, amount, blinded_signature,
               dleq_challenge, dleq_response, created_at
             ) VALUES (
               decode('02' || repeat('33', 32), 'hex'),
               (SELECT id FROM keysets LIMIT 1),
               8,
               decode('03' || repeat('44', 32), 'hex'),
               decode(repeat('55', 32), 'hex'),
               decode(repeat('66', 32), 'hex'),
               '2026-11-29 12:01:00+00'
             )",
        )
        .await
        .unwrap();

    let refusals = [
        (
            "proof with odd-y hashed_secret",
            "UPDATE proofs SET hashed_secret = decode('03' || repeat('11', 32), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("proofs_hashed_secret_even_y"),
        ),
        (
            "proof with non-power-of-two amount",
            "UPDATE proofs SET amount = 3",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_denomination_power_of_two"),
        ),
        (
            "proof with amount past 2^31",
            "UPDATE proofs SET amount = 4294967296",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_denomination_power_of_two"),
        ),
        (
            "proof with secret past 4096 bytes",
            "UPDATE proofs SET secret = repeat('a', 4097)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_proof_secret_length_max"),
        ),
        (
            "proof with witness past 16384 bytes",
            "UPDATE proofs SET witness = repeat('a', 16385)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_proof_witness_length_max"),
        ),
        (
            "proof with infinite seen_at",
            "UPDATE proofs SET seen_at = '-infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("proofs_timestamps_finite"),
        ),
        (
            "proof with infinite spent_at",
            "UPDATE proofs SET spent_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("proofs_timestamps_finite"),
        ),
        (
            "proof spent before seen",
            "UPDATE proofs SET spent_at = seen_at - INTERVAL '1 microsecond'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("proofs_spent_after_seen"),
        ),
        (
            "blind signature with non-power-of-two amount",
            "UPDATE blind_signatures SET amount = 6",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_denomination_power_of_two"),
        ),
        (
            "blind signature with amount past 2^31",
            "UPDATE blind_signatures SET amount = 4294967296",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_denomination_power_of_two"),
        ),
        (
            "blind signature with infinite created_at",
            "UPDATE blind_signatures SET created_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("blind_signatures_created_at_finite"),
        ),
    ];

    let mut wrong = Vec::new();
    for (label, statement, expected_state, expected_constraint) in refusals {
        let ran = client.batch_execute(&format!("BEGIN; {statement}; ROLLBACK")).await;
        let refused = ran
            .as_ref()
            .err()
            .and_then(|error| error.as_db_error())
            .map(|error| (error.code(), error.constraint()));
        if refused != Some((&expected_state, expected_constraint)) {
            wrong.push(format!(
                "{label}: expected ({expected_state:?}, {expected_constraint:?}), got {ran:?}"
            ));
        }
        client.batch_execute("ROLLBACK").await.unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn mint_quotes_and_lightning_cursor_refuse_every_illegal_state() {
    let (_database, client) = setup().await.unwrap();
    client
        .batch_execute(
            "INSERT INTO mint_quotes (
               quote_sha256, unit, amount, description, created_at, expires_at, updated_at,
               request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
             ) VALUES (
               decode(repeat('11', 32), 'hex'),
               'sat',
               100,
               'coffee',
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               '2026-11-29 12:00:00+00',
               NULL,
               NULL,
               0,
               0,
               NULL,
               NULL
             );
             INSERT INTO lightning_cursor (id, settle_index, moved_at)
             VALUES (TRUE, 1, '2026-11-29 12:00:00+00');
             INSERT INTO lightning_node (id, identity_pubkey, bound_at)
             VALUES (
               TRUE,
               decode(
                 '0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798',
                 'hex'
               ),
               '2026-11-29 12:00:00+00'
             );
             INSERT INTO lightning_settlement_sync (id, synced_at)
             VALUES (TRUE, '2026-11-29 12:00:00+00');
             INSERT INTO unmatched_settled_invoices (
               payment_hash, amount_paid, settle_index, recorded_at
             ) VALUES (
               decode(repeat('44', 32), 'hex'),
               50,
               1,
               '2026-11-29 12:00:00+00'
             );",
        )
        .await
        .unwrap();

    let refusals = [
        (
            "mint quote description past 512 bytes",
            "UPDATE mint_quotes SET description = repeat('a', 513)",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_description_length_max"),
        ),
        (
            "mint quote expires at or before created_at",
            "UPDATE mint_quotes SET expires_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_timestamp_order"),
        ),
        (
            "mint quote updated before created_at",
            "UPDATE mint_quotes SET updated_at = created_at - INTERVAL '1 second'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_timestamp_order"),
        ),
        (
            "mint quote with request but no payment_hash",
            "UPDATE mint_quotes SET request = 'lnbc100n1p0test'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_request_and_payment_hash"),
        ),
        (
            "mint quote with payment_hash but no request",
            "UPDATE mint_quotes SET payment_hash = decode(repeat('22', 32), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_request_and_payment_hash"),
        ),
        (
            "mint quote paid without invoice",
            "UPDATE mint_quotes SET amount_paid = 100, paid_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_paid_state"),
        ),
        (
            "mint quote with amount_paid > 0 and null paid_at",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 100",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_paid_state"),
        ),
        (
            "mint quote with amount_paid exceeding amount",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 101,
                   paid_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_amounts"),
        ),
        (
            "mint quote with amount_issued exceeding amount_paid",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 100,
                   amount_issued = 101,
                   paid_at = created_at,
                   issued_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_amounts"),
        ),
        (
            "mint quote fully issued without issued_at",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 100,
                   amount_issued = 100,
                   paid_at = created_at,
                   issued_at = NULL",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_issued_state"),
        ),
        (
            "mint quote partially issued with issued_at set",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 100,
                   amount_issued = 50,
                   paid_at = created_at,
                   issued_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_issued_state"),
        ),
        (
            "mint quote issued before paid",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 100,
                   amount_issued = 100,
                   paid_at = created_at + INTERVAL '5 seconds',
                   issued_at = created_at + INTERVAL '4 seconds',
                   updated_at = created_at + INTERVAL '5 seconds'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_issued_state"),
        ),
        (
            "mint quote with infinite expires_at",
            "UPDATE mint_quotes SET expires_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_timestamps_finite"),
        ),
        (
            "lightning_cursor with zero settle_index",
            "UPDATE lightning_cursor SET settle_index = 0",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("positive_bigint_positive"),
        ),
        (
            "lightning_cursor with infinite moved_at",
            "UPDATE lightning_cursor SET moved_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("lightning_cursor_moved_at_finite"),
        ),
        (
            "lightning_cursor second row",
            "INSERT INTO lightning_cursor (id, settle_index, moved_at)
             VALUES (TRUE, 1, '2026-11-29 12:01:00+00')",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("lightning_cursor_pkey"),
        ),
        (
            "lightning_node with invalid identity_pubkey",
            "UPDATE lightning_node SET identity_pubkey = decode('010203', 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("cashu_point_compressed_secp256k1"),
        ),
        (
            "lightning_node with infinite bound_at",
            "UPDATE lightning_node SET bound_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("lightning_node_bound_at_finite"),
        ),
        (
            "lightning_node second row",
            "INSERT INTO lightning_node (id, identity_pubkey, bound_at)
             VALUES (
               TRUE,
               decode(
                 '02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5',
                 'hex'
               ),
               '2026-11-29 12:01:00+00'
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("lightning_node_pkey"),
        ),
        (
            "lightning_settlement_sync with infinite synced_at",
            "UPDATE lightning_settlement_sync SET synced_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("lightning_settlement_sync_synced_at_finite"),
        ),
        (
            "lightning_settlement_sync second row",
            "INSERT INTO lightning_settlement_sync (id, synced_at)
             VALUES (TRUE, '2026-11-29 12:01:00+00')",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("lightning_settlement_sync_pkey"),
        ),
        (
            "unmatched_settled_invoices with short payment_hash",
            "INSERT INTO unmatched_settled_invoices (
               payment_hash, amount_paid, settle_index, recorded_at
             ) VALUES (decode('0102', 'hex'), 10, 2, '2026-11-29 12:00:00+00')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("sha256_32_bytes"),
        ),
        (
            "unmatched_settled_invoices with zero amount_paid",
            "UPDATE unmatched_settled_invoices SET amount_paid = 0",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("positive_bigint_positive"),
        ),
        (
            "unmatched_settled_invoices with zero settle_index",
            "UPDATE unmatched_settled_invoices SET settle_index = 0",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("positive_bigint_positive"),
        ),
        (
            "unmatched_settled_invoices with infinite recorded_at",
            "UPDATE unmatched_settled_invoices SET recorded_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("unmatched_settled_invoices_recorded_at_finite"),
        ),
        (
            "unmatched_settled_invoices duplicate payment_hash",
            "INSERT INTO unmatched_settled_invoices (
               payment_hash, amount_paid, settle_index, recorded_at
             ) VALUES (
               decode(repeat('44', 32), 'hex'), 99, 2, '2026-11-29 12:01:00+00'
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("unmatched_settled_invoices_pkey"),
        ),
        (
            "unmatched_settled_invoices duplicate settle_index",
            "INSERT INTO unmatched_settled_invoices (
               payment_hash, amount_paid, settle_index, recorded_at
             ) VALUES (
               decode(repeat('55', 32), 'hex'), 99, 1, '2026-11-29 12:01:00+00'
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("unmatched_settled_invoices_settle_index_unique"),
        ),
        (
            "mint quote paid before created_at",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex'),
                   amount_paid = 100,
                   paid_at = created_at - INTERVAL '1 second'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("mint_quotes_paid_state"),
        ),
        (
            "mint quote duplicate quote_sha256",
            "INSERT INTO mint_quotes (
               quote_sha256, unit, amount, description, created_at, expires_at, updated_at,
               request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
             ) VALUES (
               decode(repeat('11', 32), 'hex'),
               'sat',
               50,
               NULL,
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               '2026-11-29 12:00:00+00',
               NULL,
               NULL,
               0,
               0,
               NULL,
               NULL
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("mint_quotes_quote_sha256_unique"),
        ),
        (
            "mint quote duplicate payment_hash",
            "UPDATE mint_quotes
               SET request = 'lnbc100n1p0test',
                   payment_hash = decode(repeat('22', 32), 'hex');
             INSERT INTO mint_quotes (
               quote_sha256, unit, amount, description, created_at, expires_at, updated_at,
               request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
             ) VALUES (
               decode(repeat('33', 32), 'hex'),
               'sat',
               50,
               NULL,
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               '2026-11-29 12:00:00+00',
               'lnbc50n1p0next',
               decode(repeat('22', 32), 'hex'),
               0,
               0,
               NULL,
               NULL
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("mint_quotes_payment_hash_unique"),
        ),
        (
            "blind signature referencing missing mint quote",
            "INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand,
               created_at, deactivated_at, created_by_admin_user_id,
               created_by_attempt_id, deactivated_by_admin_user_id, deactivated_by_attempt_id
             ) VALUES (
               decode('01' || repeat('aa', 32), 'hex'),
               'sat',
               0,
               0,
               '2026-11-29 12:00:00+00',
               NULL,
               NULL,
               NULL,
               NULL,
               NULL
             );
             INSERT INTO blinded_messages (blinded_message) VALUES (
               decode('02' || repeat('11', 32), 'hex')
             );
             INSERT INTO blind_signatures (
               blinded_message, keyset_id, amount, blinded_signature,
               dleq_challenge, dleq_response, created_at, mint_quote_id
             ) VALUES (
               decode('02' || repeat('11', 32), 'hex'),
               (SELECT id FROM keysets WHERE derivation_index = 0),
               1,
               decode('02' || repeat('22', 32), 'hex'),
               decode(repeat('01', 32), 'hex'),
               decode(repeat('02', 32), 'hex'),
               '2026-11-29 12:00:00+00',
               999999
             )",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("blind_signatures_mint_quote_id_fkey"),
        ),
    ];

    let mut wrong = Vec::new();
    for (label, statement, expected_state, expected_constraint) in refusals {
        let ran = client.batch_execute(&format!("BEGIN; {statement}; ROLLBACK")).await;
        let refused = ran
            .as_ref()
            .err()
            .and_then(|error| error.as_db_error())
            .map(|error| (error.code(), error.constraint()));
        if refused != Some((&expected_state, expected_constraint)) {
            wrong.push(format!(
                "{label}: expected ({expected_state:?}, {expected_constraint:?}), got {ran:?}"
            ));
        }
        client.batch_execute("ROLLBACK").await.unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn melt_quotes_and_change_outputs_refuse_every_illegal_state() {
    let (_database, client) = setup().await.unwrap();
    client
        .batch_execute(
            "INSERT INTO keysets (
               keyset_id, unit, derivation_index, input_fee_parts_per_thousand,
               created_at, deactivated_at, created_by_admin_user_id,
               created_by_attempt_id, deactivated_by_admin_user_id, deactivated_by_attempt_id
             ) VALUES (
               decode('01' || repeat('02', 32), 'hex'),
               'sat',
               0,
               0,
               '2026-11-29 12:00:00+00',
               NULL,
               NULL,
               NULL,
               NULL,
               NULL
             );
             INSERT INTO mint_quotes (
               quote_sha256, unit, amount, description, created_at, expires_at, updated_at,
               request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
             ) VALUES (
               decode(repeat('11', 32), 'hex'),
               'sat',
               100,
               NULL,
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               '2026-11-29 12:00:00+00',
               NULL,
               NULL,
               0,
               0,
               NULL,
               NULL
             );
             INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash,
               created_at, expires_at, pending_at, pay_message_id, paid_at, fee_paid,
               preimage, state_version
             ) VALUES (
               decode(repeat('44', 32), 'hex'),
               'sat',
               100,
               2,
               'lnbc100n1p0testmelt',
               decode(repeat('55', 32), 'hex'),
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               NULL,
               NULL,
               NULL,
               NULL,
               NULL,
               0
             )",
        )
        .await
        .unwrap();

    let refusals = [
        (
            "payment_preimage not 32 bytes",
            "UPDATE melt_quotes
               SET pending_at = created_at,
                   paid_at = created_at,
                   fee_paid = 1,
                   preimage = decode(repeat('aa', 31), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("payment_preimage_32_bytes"),
        ),
        (
            "melt quote paid without pending_at",
            "UPDATE melt_quotes
               SET paid_at = created_at,
                   fee_paid = 1,
                   preimage = decode(repeat('aa', 32), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_paid_state"),
        ),
        (
            "melt quote paid without preimage",
            "UPDATE melt_quotes
               SET pending_at = created_at,
                   paid_at = created_at,
                   fee_paid = 1",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_paid_state"),
        ),
        (
            "melt quote expires before created_at",
            "UPDATE melt_quotes SET expires_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_expires_after_created"),
        ),
        (
            "melt invoice expires before its quote",
            "UPDATE melt_quotes
               SET invoice_expires_at = expires_at - INTERVAL '1 microsecond'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_invoice_expires_at_or_after_quote"),
        ),
        (
            "melt invoice expiry not finite",
            "UPDATE melt_quotes SET invoice_expires_at = 'infinity'",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_invoice_expires_at_finite"),
        ),
        (
            "melt quote pending before created_at",
            "UPDATE melt_quotes
               SET pending_at = created_at - INTERVAL '1 second',
                   pay_message_id = 1",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_pending_after_created"),
        ),
        (
            "melt quote pending without pay_message_id",
            "UPDATE melt_quotes SET pending_at = created_at",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_pending_message"),
        ),
        (
            "melt quote paid with lingering pay_message_id",
            "UPDATE melt_quotes
               SET pending_at = created_at,
                   pay_message_id = 1,
                   paid_at = created_at,
                   fee_paid = 1,
                   preimage = decode(repeat('aa', 32), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_pending_message"),
        ),
        (
            "melt quote paid before pending_at",
            "UPDATE melt_quotes
               SET pending_at = created_at + INTERVAL '5 seconds',
                   paid_at = created_at + INTERVAL '4 seconds',
                   fee_paid = 1,
                   preimage = decode(repeat('aa', 32), 'hex')",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_paid_state"),
        ),
        (
            "two active melt quotes for same payment_hash",
            "UPDATE melt_quotes SET pending_at = created_at, pay_message_id = 1;
             INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash,
               created_at, expires_at, pending_at, pay_message_id, paid_at, fee_paid,
               preimage, state_version
             ) VALUES (
               decode(repeat('66', 32), 'hex'),
               'sat',
               100,
               2,
               'lnbc100n1p0testmelt',
               decode(repeat('55', 32), 'hex'),
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               '2026-11-29 12:00:01+00',
               2,
               NULL,
               NULL,
               NULL,
               1
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("melt_quotes_active_payment_hash"),
        ),
        (
            "two pending melt quotes for same pay_message_id",
            "UPDATE melt_quotes SET pending_at = created_at, pay_message_id = 1;
             INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash,
               created_at, expires_at, pending_at, pay_message_id, paid_at, fee_paid,
               preimage, state_version
             ) VALUES (
               decode(repeat('68', 32), 'hex'),
               'sat',
               100,
               2,
               'lnbc100n1p0testmelt',
               decode(repeat('57', 32), 'hex'),
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               '2026-11-29 12:00:01+00',
               1,
               NULL,
               NULL,
               NULL,
               1
             )",
            tokio_postgres::error::SqlState::UNIQUE_VIOLATION,
            Some("melt_quotes_pay_message_id"),
        ),
        (
            "amountless bolt11 without amountless_amount_msat",
            "INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash,
               created_at, expires_at, state_version
             ) VALUES (
               decode(repeat('67', 32), 'hex'),
               'sat',
               100,
               2,
               'lnbc1p0testmelt',
               decode(repeat('56', 32), 'hex'),
               '2026-11-29 12:00:00+00',
               '2026-11-29 12:10:00+00',
               0
             )",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_amountless_invoice"),
        ),
        (
            "a partial payment cannot expose the full invoice to older workers",
            "UPDATE melt_quotes SET mpp_request = request, mpp_amount_msat = 100000",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_mpp_amount"),
        ),
        (
            "partial amount must round up to the quoted satoshis",
            "UPDATE melt_quotes SET request = NULL, mpp_request = request,
               mpp_amount_msat = 100001",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_mpp_amount"),
        ),
        (
            "amountless invoice cannot also have a partial amount",
            "UPDATE melt_quotes SET request = NULL, mpp_request = 'lnbc1p0testmelt',
               mpp_amount_msat = 100000",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_mpp_amount"),
        ),
        (
            "fixed-amount bolt11 with amountless_amount_msat",
            "UPDATE melt_quotes SET amountless_amount_msat = 100000",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_amountless_invoice"),
        ),
        (
            "fixed 1 BTC bolt11 starting with digit 1 with amountless_amount_msat",
            "UPDATE melt_quotes
               SET request = 'lnbc11p0testmelt',
                   amountless_amount_msat = 100000",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_amountless_invoice"),
        ),
        (
            "amountless bolt11 with non-whole-sat amountless_amount_msat",
            "UPDATE melt_quotes
               SET request = 'lnbc1p0testmelt',
                   amountless_amount_msat = 100500",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_amountless_sat_unit"),
        ),
        (
            "amountless bolt11 with mismatched amountless_amount_msat",
            "UPDATE melt_quotes
               SET request = 'lnbc1p0testmelt',
                   amountless_amount_msat = 99000",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_quotes_amountless_sat_unit"),
        ),
        (
            "amountless bolt11 with zero amountless_amount_msat",
            "UPDATE melt_quotes
               SET request = 'lnbc1p0testmelt',
                   amountless_amount_msat = 0",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("positive_bigint_positive"),
        ),
        (
            "melt_change_outputs slot past 100",
            "INSERT INTO blinded_messages (blinded_message) VALUES (
               decode('02' || repeat('11', 32), 'hex')
             );
             INSERT INTO melt_change_outputs (melt_quote_id, slot, blinded_message, keyset_id)
             VALUES (
               (SELECT id FROM melt_quotes LIMIT 1),
               101,
               decode('02' || repeat('11', 32), 'hex'),
               (SELECT id FROM keysets LIMIT 1)
             )",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("melt_change_outputs_slot_bounds"),
        ),
        (
            "melt_change_outputs without blinded_messages reservation",
            "INSERT INTO melt_change_outputs (melt_quote_id, slot, blinded_message, keyset_id)
             VALUES (
               (SELECT id FROM melt_quotes LIMIT 1),
               1,
               decode('02' || repeat('11', 32), 'hex'),
               (SELECT id FROM keysets LIMIT 1)
             )",
            tokio_postgres::error::SqlState::FOREIGN_KEY_VIOLATION,
            Some("melt_change_outputs_blinded_message_fkey"),
        ),
        (
            "proof neither spent nor held by a melt quote",
            "INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, witness,
               seen_at, spent_at, melt_quote_id
             ) VALUES (
               decode('02' || repeat('11', 32), 'hex'),
               (SELECT id FROM keysets LIMIT 1),
               1,
               'secret-neither',
               decode('02' || repeat('22', 32), 'hex'),
               NULL,
               '2026-11-29 12:00:00+00',
               NULL,
               NULL
             )",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("proofs_spent_or_pending"),
        ),
        (
            "blind_signatures carrying both mint_quote_id and melt_quote_id",
            "INSERT INTO blinded_messages (blinded_message) VALUES (
               decode('02' || repeat('11', 32), 'hex')
             );
             INSERT INTO blind_signatures (
               blinded_message, keyset_id, amount, blinded_signature,
               dleq_challenge, dleq_response, created_at, mint_quote_id, melt_quote_id
             ) VALUES (
               decode('02' || repeat('11', 32), 'hex'),
               (SELECT id FROM keysets LIMIT 1),
               1,
               decode('02' || repeat('22', 32), 'hex'),
               decode(repeat('01', 32), 'hex'),
               decode(repeat('02', 32), 'hex'),
               '2026-11-29 12:00:00+00',
               (SELECT id FROM mint_quotes LIMIT 1),
               (SELECT id FROM melt_quotes LIMIT 1)
             )",
            tokio_postgres::error::SqlState::CHECK_VIOLATION,
            Some("blind_signatures_at_most_one_quote"),
        ),
    ];

    let mut wrong = Vec::new();
    for (label, statement, expected_state, expected_constraint) in refusals {
        let ran = client.batch_execute(&format!("BEGIN; {statement}; ROLLBACK")).await;
        let refused = ran
            .as_ref()
            .err()
            .and_then(|error| error.as_db_error())
            .map(|error| (error.code(), error.constraint()));
        if refused != Some((&expected_state, expected_constraint)) {
            wrong.push(format!(
                "{label}: expected ({expected_state:?}, {expected_constraint:?}), got {ran:?}"
            ));
        }
        client.batch_execute("ROLLBACK").await.unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
