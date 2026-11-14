use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const START_MICROSECONDS: i64 = 1_762_600_000_123_456;

const MICROSECOND: std::time::Duration = std::time::Duration::from_micros(1);

const IDLE_BUT_A_MICROSECOND: std::time::Duration =
    database::queries::admin_sessions::IDLE_MAX.checked_sub(MICROSECOND).unwrap();

type Failed = Box<dyn std::error::Error>;

fn at(microseconds: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(microseconds)
}

fn start() -> time::OffsetDateTime {
    at(START_MICROSECONDS)
}

fn microseconds(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or_else(|_| unreachable!("{duration:?}"))
}

struct Setup {
    test_database: database::testing::TestDatabase,
    database: database::Database,
    clock: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

impl Setup {
    fn pass(&self, by: std::time::Duration) {
        self.clock.fetch_add(microseconds(by), std::sync::atomic::Ordering::SeqCst);
    }

    fn now(&self) -> time::OffsetDateTime {
        at(self.clock.load(std::sync::atomic::Ordering::SeqCst))
    }

    fn pass_to(&self, then: time::OffsetDateTime) {
        let by = (then - self.now()).whole_microseconds();
        let by = i64::try_from(by).unwrap_or_else(|_| unreachable!("{by}"));
        self.clock.fetch_add(by, std::sync::atomic::Ordering::SeqCst);
    }

    async fn admin(&self, email: &str) -> Result<database::queries::admin_users::Admin, Failed> {
        let sealed = seal::testing::cipher().seal(email)?;
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let hash = hasher.slot()?.hash(&password::Password::generate()?)?;
        let tag = tag(email);
        let host =
            database::queries::admin_users::Host::try_from("scaffold-7d9f8b6c4-x2k8q".to_owned())?;
        let created = self.database.write(async move |connection| {
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host).await
        });
        created.await?;
        self.find(email).await?.ok_or_else(|| "no admin of the email just made".into())
    }

    async fn find(
        &self,
        email: &str,
    ) -> Result<Option<database::queries::admin_users::Admin>, database::Error> {
        let tag = tag(email);
        self.database
            .read(async move |connection| {
                database::queries::admin_users::find_by_email_blind_index(connection, &tag).await
            })
            .await
    }

    async fn reread(
        &self,
        id: database::types::AdminUserId,
    ) -> Result<database::queries::admin_users::Admin, database::Error> {
        self.database
            .read(async move |connection| {
                database::queries::admin_users::find(connection, id).await
            })
            .await
    }

    async fn fail(
        &self,
        id: database::types::AdminUserId,
    ) -> Result<database::queries::admin_users::Admin, database::Error> {
        let recorded = self.database.write(async move |connection| {
            let admin = database::queries::admin_users::find(connection, id).await?;
            let failure = database::queries::admin_users::Failure::after(&admin, connection.now());
            database::queries::admin_users::record_failure(connection, &failure).await
        });
        recorded.await?;
        self.reread(id).await
    }

    async fn locked(&self, id: database::types::AdminUserId) -> Result<bool, database::Error> {
        let admin = self.reread(id).await?;
        self.database.read(async move |connection| Ok(admin.is_locked(connection.now()))).await
    }

    async fn session(
        &self,
        admin: database::types::AdminUserId,
        token: u8,
    ) -> Result<database::types::AdminSessionId, database::Error> {
        let digest = digest(token);
        self.database
            .write(async move |connection| {
                database::queries::admin_sessions::create(connection, admin, &digest).await
            })
            .await
    }

    async fn touch(&self, id: database::types::AdminSessionId) -> Result<(), database::Error> {
        self.database
            .write(async move |connection| {
                database::queries::admin_sessions::touch(connection, id).await
            })
            .await
    }

    async fn find_session(
        &self,
        token: u8,
    ) -> Result<Option<database::queries::admin_sessions::Session>, database::Error> {
        let digest = digest(token);
        self.database
            .read(async move |connection| {
                database::queries::admin_sessions::find_by_token(connection, &digest).await
            })
            .await
    }

    async fn timed_out(
        &self,
        token: u8,
    ) -> Result<Option<database::queries::admin_sessions::End>, Failed> {
        let session = self.find_session(token).await?.ok_or("no session of the token")?;
        let timed_out = self
            .database
            .read(async move |connection| Ok(session.timed_out(connection.now())))
            .await;
        Ok(timed_out?)
    }

    async fn last_seen_due(&self, token: u8) -> Result<bool, Failed> {
        let session = self.find_session(token).await?.ok_or("no session of the token")?;
        let due = self
            .database
            .read(async move |connection| Ok(session.last_seen_due(connection.now())))
            .await;
        Ok(due?)
    }

    async fn tokens(&self, tokens: &[u8]) -> Result<Vec<u8>, database::Error> {
        let mut found = Vec::new();
        for &token in tokens {
            if self.find_session(token).await?.is_some() {
                found.push(token);
            }
        }
        Ok(found)
    }
}

fn tag(email: &str) -> database::queries::admin_users::EmailBlindIndex {
    database::queries::admin_users::EmailBlindIndex::generate(
        &blind_index::testing::indexes(),
        email,
    )
}

fn digest(token: u8) -> database::queries::admin_sessions::TokenDigest {
    database::queries::admin_sessions::TokenDigest::of(
        &[token; database::queries::admin_sessions::TOKEN_BYTES],
    )
}

async fn setup() -> Result<Setup, database::BuildError> {
    let test_database = database::testing::test_database().await;
    let clock = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_MICROSECONDS));
    let read = std::sync::Arc::clone(&clock);
    let database = database::Database::build_with_clock(
        test_database.url(),
        std::num::NonZeroUsize::MIN,
        CONNECTION_WAIT_MAX,
        std::sync::Arc::new(move || at(read.load(std::sync::atomic::Ordering::SeqCst))),
    )?;
    Ok(Setup { test_database, database, clock })
}

fn failures(count: i32) -> Result<database::types::NonNegativeInteger, database::types::Negative> {
    database::types::NonNegativeInteger::try_from(count)
}

#[test]
fn a_lockout_is_none_before_the_fifth_failure_then_doubles_up_to_an_hour() {
    let minutes = |failed| {
        let failed = failures(failed).unwrap();
        database::queries::admin_users::lockout(failed).map(|lockout| lockout.as_secs() / 60)
    };
    for failed in [0, 1, 4] {
        assert_eq!(minutes(failed), None, "{failed}");
    }
    let doubled = [(5, 1), (6, 2), (7, 4), (8, 8), (9, 16), (10, 32), (11, 60), (12, 60)];
    for (failed, expected) in doubled {
        assert_eq!(minutes(failed), Some(expected), "{failed}");
    }
    for failed in [40, 1000, i32::MAX] {
        assert_eq!(minutes(failed), Some(60), "{failed}");
    }
}

#[tokio::test]
async fn a_new_admin_is_found_by_its_email_s_tag_with_no_failure_lockout_or_deactivation() {
    let setup = setup().await.unwrap();
    assert!(setup.find("admin@example.com").await.unwrap().is_none());

    let admin = setup.admin("admin@example.com").await.unwrap();

    assert_eq!(admin.created_at, start());
    assert_eq!(admin.password.set_at, start());
    assert_eq!(admin.password.source, database::queries::admin_user_passwords::Source::Issued);
    assert_eq!(*admin.failed_sign_ins, 0);
    assert_eq!((admin.locked_until, admin.deactivated_at), (None, None));
    assert!(admin.password.hash.as_str().starts_with("$argon2id$v=19$m=65536,t=3,p=4$"));
    assert_eq!(format!("{:?}", admin.password.hash), "StoredHash(..)");
    let found = setup.find("ADMIN@example.com").await.unwrap().unwrap();
    assert_eq!((found.id, found.public_id), (admin.id, admin.public_id));
    assert_eq!(
        setup.reread(admin.id).await.unwrap().password.hash.as_str(),
        admin.password.hash.as_str()
    );
    assert!(setup.find("other@example.com").await.unwrap().is_none());
}

#[tokio::test]
async fn a_failure_is_counted_with_its_lockout_and_a_success_resets_both() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    let id = admin.id;

    for count in 1..=4 {
        let failed = setup.fail(id).await.unwrap();
        assert_eq!((*failed.failed_sign_ins, failed.locked_until), (count, None));
    }
    let failed = setup.fail(id).await.unwrap();

    let until = start() + std::time::Duration::from_mins(1);
    assert_eq!((*failed.failed_sign_ins, failed.locked_until), (5, Some(until)));
    let reset = setup.database.write(async move |connection| {
        database::queries::admin_users::record_success(connection, id).await
    });
    reset.await.unwrap();
    let reset = setup.reread(id).await.unwrap();
    assert_eq!((*reset.failed_sign_ins, reset.locked_until), (0, None));
    assert_eq!(reset.password.hash.as_str(), admin.password.hash.as_str());
}

#[tokio::test]
async fn an_admin_is_locked_out_until_its_lockout_ends_and_not_a_microsecond_more() {
    let setup = setup().await.unwrap();
    let id = setup.admin("admin@example.com").await.unwrap().id;
    for _ in 1..=4 {
        setup.fail(id).await.unwrap();
        assert!(!setup.locked(id).await.unwrap());
    }

    setup.fail(id).await.unwrap();

    assert!(setup.locked(id).await.unwrap());
    setup.pass(database::queries::admin_users::LOCKOUT_FIRST.checked_sub(MICROSECOND).unwrap());
    assert!(setup.locked(id).await.unwrap());
    setup.pass(MICROSECOND);
    assert!(!setup.locked(id).await.unwrap());
}

#[tokio::test]
async fn a_chosen_password_stores_its_hash_at_the_transaction_s_time() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot().unwrap().hash(&password::Password::generate().unwrap()).unwrap();
    setup.pass(std::time::Duration::from_secs(1));

    let id = admin.id;
    let stored = hash.as_str().to_owned();
    let changed = setup.database.write(async move |connection| {
        database::queries::admin_user_passwords::choose(connection, id, &hash).await
    });
    changed.await.unwrap();

    let changed = setup.reread(id).await.unwrap();
    assert_eq!(changed.password.hash.as_str(), stored);
    assert_eq!(changed.password.set_at, start() + std::time::Duration::from_secs(1));
    assert_eq!(changed.password.source, database::queries::admin_user_passwords::Source::Chosen);
    assert_eq!(changed.created_at, start());
}

#[tokio::test]
async fn a_rehash_stores_its_hash_and_keeps_when_and_how_the_password_was_set() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    let url = setup.test_database.url();
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "ALTER DOMAIN argon2id_hash DROP CONSTRAINT argon2id_hash_phc;
             UPDATE admin_user_passwords SET password_hash = '$argon2id$v=19$m=19456,t=2,p=1$\
               BwcHBwcHBwcHBwcHBwcHBw$IxQ8XQNLJVfIQnKB3y93POS66vFs3QMdfISZvazHzuo'",
        )
        .await
        .unwrap();
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot().unwrap().hash(&password::Password::generate().unwrap()).unwrap();
    setup.pass(std::time::Duration::from_secs(1));

    let id = admin.id;
    let stored = hash.as_str().to_owned();
    let rehashed = setup.database.write(async move |connection| {
        database::queries::admin_user_passwords::rehash(connection, id, &hash).await
    });
    rehashed.await.unwrap();

    let rehashed = setup.reread(id).await.unwrap();
    assert_eq!(rehashed.password.hash.as_str(), stored);
    assert_eq!(rehashed.password.set_at, start());
    assert_eq!(rehashed.password.source, database::queries::admin_user_passwords::Source::Issued);
}

#[tokio::test]
async fn a_deactivation_is_stored_at_the_transaction_s_time() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    setup.session(admin.id, 1).await.unwrap();
    setup.pass(std::time::Duration::from_secs(1));

    let id = admin.id;
    let deactivated = setup.database.write(async move |connection| {
        database::queries::admin_users::deactivate(connection, id).await
    });
    deactivated.await.unwrap();

    let at = setup.reread(id).await.unwrap().deactivated_at;
    assert_eq!(at, Some(start() + std::time::Duration::from_secs(1)));
    assert!(setup.find_session(1).await.unwrap().is_none());
}

#[tokio::test]
async fn a_session_is_found_by_its_token_s_digest_and_seen_at_the_transaction_s_time() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();

    let id = setup.session(admin.id, 1).await.unwrap();

    let session = setup.find_session(1).await.unwrap().unwrap();
    assert_eq!((session.id, session.admin_user_id), (id, admin.id));
    assert_eq!((session.created_at, session.last_seen_at), (start(), start()));
    assert!(setup.find_session(2).await.unwrap().is_none());
    assert_eq!(format!("{:?}", digest(1)), "TokenDigest(..)");
    setup.pass(std::time::Duration::from_mins(1));
    setup.touch(id).await.unwrap();
    let seen = setup.find_session(1).await.unwrap().unwrap();
    assert_eq!(seen.last_seen_at, start() + std::time::Duration::from_mins(1));
    assert_eq!(seen.created_at, start());
    let end = async || {
        let ended = setup.database.write(async move |connection| {
            database::queries::admin_sessions::end(
                connection,
                id,
                database::queries::admin_sessions::End::SignedOut,
            )
            .await
        });
        ended.await
    };
    end().await.unwrap();
    assert!(setup.find_session(1).await.unwrap().is_none());
    assert!(end().await.is_err());
}

#[tokio::test]
async fn a_session_times_out_30_minutes_idle_and_expires_8_hours_after_it_was_made() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    setup.session(admin.id, 1).await.unwrap();

    assert_eq!(setup.timed_out(1).await.unwrap(), None);
    setup.pass(IDLE_BUT_A_MICROSECOND);
    assert_eq!(setup.timed_out(1).await.unwrap(), None);
    setup.pass(MICROSECOND);
    assert_eq!(
        setup.timed_out(1).await.unwrap(),
        Some(database::queries::admin_sessions::End::Idle)
    );

    let other = setup.admin("other@example.com").await.unwrap();
    let id = setup.session(other.id, 2).await.unwrap();
    let made = setup.now();
    while setup.now() + database::queries::admin_sessions::IDLE_MAX
        < made + database::queries::admin_sessions::LIFE_MAX
    {
        setup.pass(std::time::Duration::from_mins(10));
        setup.touch(id).await.unwrap();
    }
    let end = made + database::queries::admin_sessions::LIFE_MAX;
    setup.pass_to(end - MICROSECOND);
    assert_eq!(setup.timed_out(2).await.unwrap(), None);
    setup.pass(MICROSECOND);
    assert_eq!(
        setup.timed_out(2).await.unwrap(),
        Some(database::queries::admin_sessions::End::Expired)
    );
}

#[tokio::test]
async fn a_session_is_due_to_be_seen_again_a_step_after_it_was_last_seen() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    let id = setup.session(admin.id, 1).await.unwrap();
    let step = database::queries::admin_sessions::LAST_SEEN_STEP;

    assert!(!setup.last_seen_due(1).await.unwrap());
    setup.pass(step.checked_sub(MICROSECOND).unwrap());
    assert!(!setup.last_seen_due(1).await.unwrap());
    setup.pass(MICROSECOND);
    assert!(setup.last_seen_due(1).await.unwrap());

    setup.touch(id).await.unwrap();

    assert!(!setup.last_seen_due(1).await.unwrap());
    setup.pass(step);
    assert!(setup.last_seen_due(1).await.unwrap());
}

#[tokio::test]
async fn the_session_of_an_admin_ends_and_no_other_s() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    let other = setup.admin("other@example.com").await.unwrap();
    setup.session(admin.id, 1).await.unwrap();
    setup.session(other.id, 2).await.unwrap();
    let id = admin.id;
    let end = async || {
        let ended = setup.database.write(async move |connection| {
            database::queries::admin_sessions::end_of(
                connection,
                id,
                database::queries::admin_sessions::End::Replaced,
            )
            .await
        });
        ended.await.unwrap();
    };

    end().await;

    assert_eq!(setup.tokens(&[1, 2]).await.unwrap(), [2]);
    end().await;
    assert_eq!(setup.tokens(&[1, 2]).await.unwrap(), [2]);
    setup.session(admin.id, 3).await.unwrap();
    assert_eq!(setup.tokens(&[1, 2, 3]).await.unwrap(), [2, 3]);
}

#[tokio::test]
async fn a_session_that_timed_out_ends_for_its_timeout_whatever_the_reason_given() {
    let setup = setup().await.unwrap();
    let admin = setup.admin("admin@example.com").await.unwrap();
    let other = setup.admin("other@example.com").await.unwrap();
    setup.session(admin.id, 1).await.unwrap();
    setup.pass(IDLE_BUT_A_MICROSECOND);
    setup.session(other.id, 2).await.unwrap();
    setup.pass(MICROSECOND);
    let end_of = async |id| {
        let ended = setup.database.write(async move |connection| {
            let end = database::queries::admin_sessions::End::Replaced;
            database::queries::admin_sessions::end_of(connection, id, end).await
        });
        ended.await.unwrap();
    };

    end_of(admin.id).await;
    end_of(other.id).await;

    assert_eq!(setup.tokens(&[1, 2]).await.unwrap(), Vec::<u8>::new());
    let url = setup.test_database.url();
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let ends = "SELECT ended_by::text FROM admin_sessions ORDER BY id";
    let ends = client.query(ends, &[]).await.unwrap();
    let ends: Vec<String> = ends.iter().map(|row| row.get(0)).collect();
    assert_eq!(ends, ["idle", "replaced"]);
}
