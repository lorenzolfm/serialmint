#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

fn start() -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000)
        .unwrap_or_else(|error| unreachable!("a time of 2026: {error}"))
}

struct Setup {
    _test_database: database::testing::TestDatabase,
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
    Setup { _test_database: test_database, database, clock }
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
    assert_eq!(initial_state, database::queries::operational_controls::State::default());

    let initial_controls = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(initial_controls, database::queries::operational_controls::Controls::NeverChanged);

    let default_state = database::queries::operational_controls::State::default();
    let changed = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &default_state, admin.id).await
        })
        .await
        .unwrap();
    assert!(!changed);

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
        motd: Some("Paused for maintenance".to_owned()),
    };
    let first_at = setup.now();
    let state_to_write = first_state.clone();
    let changed = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &state_to_write, admin.id)
                .await
        })
        .await
        .unwrap();
    assert!(changed);

    let read_state = pool
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await
        .unwrap();
    assert_eq!(read_state, first_state);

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
                state: first_state.clone(),
                at: first_at,
                by_public_id: admin.public_id,
            }
        ),
    );

    setup.pass(time::Duration::seconds(30));
    let same_state = first_state.clone();
    let changed = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &same_state, admin.id).await
        })
        .await
        .unwrap();
    assert!(!changed);

    let unchanged_controls = pool
        .read(async move |connection| {
            database::queries::operational_controls::get(connection).await
        })
        .await
        .unwrap();
    assert_eq!(unchanged_controls, read_controls);

    let second_state = database::queries::operational_controls::State {
        mint_disabled: false,
        melt_disabled: true,
        motd: None,
    };
    let second_at = setup.now();
    let state_to_write = second_state.clone();
    let changed = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &state_to_write, admin.id)
                .await
        })
        .await
        .unwrap();
    assert!(changed);

    let updated_state = pool
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await
        .unwrap();
    assert_eq!(updated_state, second_state);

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
                state: second_state,
                at: second_at,
                by_public_id: admin.public_id,
            }
        ),
    );
}
