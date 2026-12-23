#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

fn start() -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000)
        .unwrap_or_else(|error| unreachable!("a time of 2026: {error}"))
}

struct Setup {
    test_database: database::testing::TestDatabase,
    database: database_runtime::Database,
    clock: std::sync::Arc<std::sync::Mutex<time::OffsetDateTime>>,
}

impl Setup {
    fn pass(&self, by: time::Duration) {
        let mut now = self.clock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *now += by;
    }

    fn now(&self) -> time::OffsetDateTime {
        *self.clock.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

async fn setup() -> Setup {
    let test_database = database::testing::test_database().await;
    let clock = std::sync::Arc::new(std::sync::Mutex::new(start()));
    let read = std::sync::Arc::clone(&clock);
    let (database, _close) = database_runtime::Database::build_with_clock(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        std::sync::Arc::new(move || {
            *read.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        }),
        database::Budgeting::WhenScoped,
    );
    Setup { test_database, database, clock }
}

async fn make_admin(
    setup: &Setup,
    email: &str,
) -> Result<database::queries::admin_users::Created, Box<dyn std::error::Error>> {
    let sealed = seal::testing::cipher().seal(email)?;
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot()?.hash(&password::Password::generate()?)?;
    let tag = database::queries::admin_users::EmailBlindIndex::generate(
        &blind_index::testing::indexes(),
        email,
    );
    let host = database::queries::admin_users::Host::try_from("test-host".to_owned())?;
    let pool = setup.database.pool();
    let created = pool
        .write(async move |connection| {
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host).await
        })
        .await?;
    Ok(created)
}

#[tokio::test]
async fn operational_controls_default_insert_noop_and_update() {
    let setup = setup().await;
    let admin = make_admin(&setup, "ops@example.com").await.unwrap();
    let pool = setup.database.pool();

    let initial_state = pool
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await
        .unwrap();
    assert_eq!(initial_state, database::queries::operational_controls::VersionedState::default());

    let initial_controls = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(initial_controls, database::queries::operational_controls::Controls::NeverChanged);

    let default_state = database::queries::operational_controls::State::default();
    let outcome = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &default_state, admin.id).await
        })
        .await
        .unwrap();
    assert!(!outcome.is_changed());
    assert_eq!(outcome.into_versioned().state_version, 0);

    let still_never = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(still_never, database::queries::operational_controls::Controls::NeverChanged);

    let first_state = database::queries::operational_controls::State {
        mint_disabled: true,
        melt_disabled: false,
        motd: Some("Paused for maintenance\nBack soon".parse().unwrap()),
    };
    let first_at = setup.now();
    let state_to_write = first_state.clone();
    let outcome = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &state_to_write, admin.id)
                .await
        })
        .await
        .unwrap();
    assert!(outcome.is_changed());
    assert_eq!(outcome.into_versioned().state_version, 1);

    let read_state = pool
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await
        .unwrap();
    assert_eq!(
        read_state,
        database::queries::operational_controls::VersionedState {
            state_version: 1,
            state: first_state.clone(),
        },
    );

    let read_controls = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(
        read_controls,
        database::queries::operational_controls::Controls::Changed(
            database::queries::operational_controls::Change {
                state_version: 1,
                state: first_state.clone(),
                at: first_at,
                by_public_id: admin.public_id,
            }
        ),
    );

    setup.pass(time::Duration::seconds(30));
    let same_state = first_state.clone();
    let outcome = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &same_state, admin.id).await
        })
        .await
        .unwrap();
    assert!(!outcome.is_changed());
    assert_eq!(outcome.into_versioned().state_version, 1);

    let unchanged_controls = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(unchanged_controls, read_controls);

    let keep_patch = database::queries::operational_controls::Patch {
        mint_disabled: Some(false),
        melt_disabled: None,
        motd: database::queries::operational_controls::MotdPatch::Keep,
    };
    let kept_outcome = pool
        .write(async move |connection| {
            database::queries::operational_controls::update(connection, &keep_patch, admin.id).await
        })
        .await
        .unwrap();
    assert!(kept_outcome.is_changed());
    let kept_versioned = kept_outcome.into_versioned();
    assert_eq!(kept_versioned.state_version, 2);
    assert!(!kept_versioned.state.mint_disabled);
    assert!(!kept_versioned.state.melt_disabled);
    assert_eq!(kept_versioned.state.motd, first_state.motd);

    let second_state = database::queries::operational_controls::State {
        mint_disabled: false,
        melt_disabled: true,
        motd: None,
    };
    let second_at = setup.now();
    let state_to_write = second_state.clone();
    let outcome = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &state_to_write, admin.id)
                .await
        })
        .await
        .unwrap();
    assert!(outcome.is_changed());
    assert_eq!(outcome.into_versioned().state_version, 3);

    let updated_state = pool
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await
        .unwrap();
    assert_eq!(
        updated_state,
        database::queries::operational_controls::VersionedState {
            state_version: 3,
            state: second_state.clone(),
        },
    );

    let updated_controls = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(
        updated_controls,
        database::queries::operational_controls::Controls::Changed(
            database::queries::operational_controls::Change {
                state_version: 3,
                state: second_state,
                at: second_at,
                by_public_id: admin.public_id,
            }
        ),
    );
}

#[tokio::test]
async fn operational_controls_sql_and_motd_type_reject_invalid_values() {
    assert_eq!(
        "".parse::<database::queries::operational_controls::Motd>(),
        Err(database::queries::operational_controls::MotdError::Empty),
    );
    let over = "x".repeat(database::queries::operational_controls::MOTD_BYTES_MAX + 1);
    assert_eq!(
        over.parse::<database::queries::operational_controls::Motd>(),
        Err(database::queries::operational_controls::MotdError::TooLong { bytes: 1025 }),
    );
    assert_eq!(
        database::queries::operational_controls::MotdError::TooLong { bytes: 1025 }.to_string(),
        "1025 bytes, and at most 1024 are shown",
    );
    let at_bound = "é".repeat(database::queries::operational_controls::MOTD_BYTES_MAX / 2);
    assert_eq!(
        at_bound.parse::<database::queries::operational_controls::Motd>().unwrap().as_str(),
        at_bound,
    );
    assert_eq!(
        "line 1\nline 2".parse::<database::queries::operational_controls::Motd>().unwrap().as_str(),
        "line 1\nline 2",
    );

    let setup = setup().await;
    let admin = make_admin(&setup, "sql-check@example.com").await.unwrap();
    let (client, connection) =
        tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    let task = tokio::spawn(connection);
    let admin_id: i32 = *admin.id;

    let bad_motds = [
        "",
        &over,
        "tab\there",
        "carriage\rreturn",
        "escape\x1b[31m",
        "del\x7f",
        "c1\u{0080}start",
        "next\u{0085}line",
        "c1\u{009f}end",
    ];
    for bad in bad_motds {
        if !bad.is_empty() && bad.len() <= database::queries::operational_controls::MOTD_BYTES_MAX {
            assert_eq!(
                bad.parse::<database::queries::operational_controls::Motd>(),
                Err(database::queries::operational_controls::MotdError::Control),
                "{bad:?}",
            );
        }
        let inserted = client
            .execute(
                "INSERT INTO operational_controls \
                 (id, mint_disabled, melt_disabled, motd, state_version, changed_at, \
                  changed_by_admin_user_id) \
                 VALUES (TRUE, FALSE, FALSE, $1::text::non_empty_text, 1, now(), $2)",
                &[&bad, &admin_id],
            )
            .await;
        let error = inserted.expect_err(&format!("SQL accepted invalid motd {bad:?}"));
        assert_eq!(
            error.as_db_error().map(tokio_postgres::error::DbError::code),
            Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION),
            "{bad:?}: {error}",
        );
    }

    let zero_version = client
        .execute(
            "INSERT INTO operational_controls \
             (id, mint_disabled, melt_disabled, motd, state_version, changed_at, \
              changed_by_admin_user_id) \
             VALUES (TRUE, FALSE, FALSE, NULL, 0, now(), $1)",
            &[&admin_id],
        )
        .await;
    let error = zero_version.expect_err("SQL accepted state_version = 0");
    assert_eq!(
        error.as_db_error().map(tokio_postgres::error::DbError::code),
        Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION),
        "{error}",
    );

    client
        .execute(
            "INSERT INTO operational_controls \
             (id, mint_disabled, melt_disabled, motd, state_version, changed_at, \
              changed_by_admin_user_id) \
             VALUES (TRUE, FALSE, FALSE, $1::text::non_empty_text, 1, now(), $2)",
            &[&"Line 1\nLine 2 é", &admin_id],
        )
        .await
        .unwrap();

    drop(client);
    task.await.unwrap().unwrap();
}
