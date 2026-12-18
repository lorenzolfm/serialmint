#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const KEY: database::queries::cron_runs::Key = database::queries::cron_runs::Key::new("a-cron");

const OTHER: database::queries::cron_runs::Key =
    database::queries::cron_runs::Key::new("another-cron");

const EVERY: database::queries::cron_runs::Interval =
    database::queries::cron_runs::Interval::new(std::time::Duration::from_secs(60));

const TIMEOUT: database::queries::cron_runs::Timeout =
    database::queries::cron_runs::Timeout::new(std::time::Duration::from_secs(60));

fn at(seconds: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_762_599_960 + seconds)
}

struct Setup {
    _test_database: database::testing::TestDatabase,
    url: String,
    database: database_runtime::Database,
    seconds: std::sync::Arc<std::sync::atomic::AtomicI64>,
    client: tokio_postgres::Client,
    switcher: database::types::AdminUserId,
}

impl Setup {
    async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let test_database = database::testing::test_database().await;
        let seconds = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(-60));
        let url = test_database.url().to_owned();
        let database = pod(&url, &seconds)?;
        let (client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await?;
        tokio::spawn(connection);
        client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
        let root = admin(&database, "root@example.com", true).await?;
        let switcher = admin(&database, "switcher@example.com", false).await?;
        let granted = database.write(async |connection| {
            let attempt = database::queries::admin_user_auth_attempts::Attempt::step_up(
                database::queries::admin_user_auth_attempts::StepUp::GrantPermission,
                database::queries::admin_user_auth_attempts::ActiveGate::Open,
                database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
                database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
            );
            let attempt = attempt.judged().unwrap_or_else(|failed| unreachable!("{failed:?}"));
            let address = database::queries::admin_user_auth_attempts::ClientAddress::from(
                std::net::IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7)),
            );
            database::queries::admin_user_auth_attempts::record(connection, root, attempt, address)
                .await?;
            let grant = database::queries::admin_user_permissions::grant(
                connection,
                switcher,
                database::queries::admin_user_permissions::PermissionMethod::SetCronEnabled,
                root,
                None,
            );
            grant.await
        });
        granted.await?;
        seconds.store(0, std::sync::atomic::Ordering::SeqCst);
        Ok(Self { _test_database: test_database, url, database, seconds, client, switcher })
    }

    fn at(&self, seconds: i64) {
        self.seconds.store(seconds, std::sync::atomic::Ordering::SeqCst);
    }

    async fn claim(
        &self,
        key: database::queries::cron_runs::Key,
    ) -> Result<database::queries::cron_runs::Claim, database::Error> {
        claim(&self.database, key, true).await
    }

    async fn claim_default_on(
        &self,
        key: database::queries::cron_runs::Key,
    ) -> Result<database::queries::cron_runs::Claim, database::Error> {
        claim(&self.database, key, true).await
    }

    async fn switch(
        &self,
        key: database::queries::cron_runs::Key,
        enabled: bool,
    ) -> Result<(), database::Error> {
        self.switch_with_default(key, enabled, true).await
    }

    async fn switch_with_default(
        &self,
        key: database::queries::cron_runs::Key,
        enabled: bool,
        default_enabled: bool,
    ) -> Result<(), database::Error> {
        let by = self.switcher;
        let switch = self.database.write(async move |connection| {
            database::queries::crons::set(connection, key, enabled, default_enabled, by).await
        });
        switch.await
    }

    async fn rows(&self) -> Result<Vec<String>, tokio_postgres::Error> {
        let select = "SELECT concat_ws(' ', key, CASE WHEN enabled THEN 'on' ELSE 'off' END,
                        EXTRACT(EPOCH FROM changed_at)::bigint - 1762599960,
                        changed_by_admin_user_id)
                      FROM crons ORDER BY key";
        let rows = self.client.query(select, &[]).await?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }

    async fn runs(&self) -> Result<Vec<String>, tokio_postgres::Error> {
        let select = "SELECT concat_ws(' ', key, EXTRACT(EPOCH FROM slot)::bigint - 1762599960,
                        coalesce(outcome::text, 'open'))
                      FROM cron_runs ORDER BY key, slot";
        let rows = self.client.query(select, &[]).await?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }
}

fn pod(
    url: &str,
    seconds: &std::sync::Arc<std::sync::atomic::AtomicI64>,
) -> Result<database_runtime::Database, database::BuildError> {
    let read = std::sync::Arc::clone(seconds);
    let clock = std::sync::Arc::new(move || at(read.load(std::sync::atomic::Ordering::SeqCst)));
    let url = url.parse()?;
    let (database, _close) = database_runtime::Database::build_with_clock(
        &url,
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        clock,
        database::Budgeting::WhenScoped,
    );
    Ok(database)
}

async fn admin(
    database: &database_runtime::Database,
    email: &str,
    root: bool,
) -> Result<database::types::AdminUserId, Box<dyn std::error::Error>> {
    let sealed = seal::testing::cipher().seal(email)?;
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot()?.hash(&password::Password::generate()?)?;
    let tag = database::queries::admin_users::EmailBlindIndex::generate(
        &blind_index::testing::indexes(),
        email,
    );
    let host =
        database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())?;
    let created = database.write(async move |connection| {
        let created =
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host).await?;
        if root {
            database::queries::admin_user_permissions::grant_at_creation(connection, created.id)
                .await?;
        }
        Ok(created.id)
    });
    Ok(created.await?)
}

async fn claim(
    database: &database_runtime::Database,
    key: database::queries::cron_runs::Key,
    default_enabled: bool,
) -> Result<database::queries::cron_runs::Claim, database::Error> {
    let claim = database.write(async |connection| {
        database::queries::cron_runs::claim(connection, key, EVERY, TIMEOUT, default_enabled).await
    });
    claim.await
}

fn claimed(run: &database::queries::cron_runs::SlotRun) -> database::queries::cron_runs::Claimed {
    let database::queries::cron_runs::SlotRun::Claimed(claimed) = run else {
        unreachable!("{run:?}: a slot claimed");
    };
    claimed.clone()
}

#[tokio::test]
async fn a_cron_no_admin_switched_claims_a_slot_and_its_claim_writes_no_switch_row() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);

    let claim = setup.claim(KEY).await.unwrap();
    let run = claimed(&claim.run);
    assert_eq!(claim.slot, at(0));

    setup.at(20);
    let finished = setup.database.write(async |connection| {
        let ended = database::queries::cron_runs::Ended::Success;
        database::queries::cron_runs::finish(connection, &run, &ended).await
    });
    assert!(finished.await.unwrap());

    setup.at(65);
    let next = setup.claim(KEY).await.unwrap();
    let _next_run = claimed(&next.run);
    assert_eq!(next.slot, at(60));
    assert_eq!(setup.rows().await.unwrap(), Vec::<String>::new());
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 success", "a-cron 60 open"]);
}

#[tokio::test]
async fn a_cron_with_no_row_is_switched_on_with_no_write_and_off_with_its_row() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);

    setup.switch(KEY, true).await.unwrap();
    setup.switch(OTHER, false).await.unwrap();

    setup.at(10);
    let on = setup.claim(KEY).await.unwrap();
    let off = setup.claim(OTHER).await.unwrap();
    let _run = claimed(&on.run);
    assert_eq!(off.run, database::queries::cron_runs::SlotRun::SwitchedOff);
    let switcher = *setup.switcher;
    assert_eq!(setup.rows().await.unwrap(), [format!("another-cron off 5 {switcher}")]);
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 open"]);
}

#[tokio::test]
async fn a_cron_switched_off_claims_no_slot_and_writes_no_run_until_it_is_on_again() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);
    let run = claimed(&setup.claim(KEY).await.unwrap().run);
    setup.at(10);
    setup.switch(KEY, false).await.unwrap();

    setup.at(20);
    let finished = setup.database.write(async |connection| {
        let ended = database::queries::cron_runs::Ended::Success;
        database::queries::cron_runs::finish(connection, &run, &ended).await
    });
    assert!(finished.await.unwrap());
    setup.at(65);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!(
        (claim.slot, claim.run),
        (at(60), database::queries::cron_runs::SlotRun::SwitchedOff)
    );
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 success"]);

    setup.at(70);
    setup.switch(KEY, true).await.unwrap();
    setup.at(125);
    let _next = claimed(&setup.claim(KEY).await.unwrap().run);
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 success", "a-cron 120 open"]);
    let switcher = *setup.switcher;
    assert_eq!(setup.rows().await.unwrap(), [format!("a-cron on 70 {switcher}")]);
}

#[tokio::test]
async fn a_dead_pod_s_overdue_run_is_abandoned_with_its_cron_off() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);
    let _run = claimed(&setup.claim(KEY).await.unwrap().run);
    setup.at(10);
    setup.switch(KEY, false).await.unwrap();

    let overdue = i64::try_from(database::queries::cron_runs::OVERDUE_AFTER.as_secs()).unwrap();
    setup.at(5 + 60 + overdue + 1);
    let claim = setup.claim(KEY).await.unwrap();

    assert_eq!(
        (claim.abandoned, claim.run),
        (true, database::queries::cron_runs::SlotRun::SwitchedOff)
    );
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 abandoned"]);
}

#[tokio::test]
async fn a_claim_and_a_first_switch_off_of_one_cron_at_once_keep_the_switch() {
    let setup = Setup::new().await.unwrap();
    let claimer = pod(&setup.url, &setup.seconds).unwrap_or_else(|error| unreachable!("{error}"));
    let keys = ["race-zero", "race-one", "race-two", "race-three", "race-four", "race-five"]
        .map(database::queries::cron_runs::Key::new);
    setup.at(5);
    let switcher = setup.switcher;

    let mut won = Vec::new();
    for key in keys {
        let barrier = tokio::sync::Barrier::new(2);
        let claiming = async {
            barrier.wait().await;
            claim(&claimer, key, true).await.unwrap()
        };
        let switching = async {
            barrier.wait().await;
            setup.switch(key, false).await.unwrap();
        };

        let (claim, ()) = tokio::join!(claiming, switching);

        match claim.run {
            database::queries::cron_runs::SlotRun::Claimed(_) => {
                won.push(format!("{} 0 open", key.get()));
            },
            database::queries::cron_runs::SlotRun::SwitchedOff => {},
            database::queries::cron_runs::SlotRun::Taken => unreachable!("{}: taken", key.get()),
        }
    }

    let switcher = *switcher;
    let mut rows: Vec<_> =
        keys.iter().map(|key| format!("{} off 5 {switcher}", key.get())).collect();
    rows.sort();
    assert_eq!(setup.rows().await.unwrap(), rows);
    won.sort();
    assert_eq!(setup.runs().await.unwrap(), won);
}

#[tokio::test]
async fn a_claim_s_run_is_labelled_claimed_taken_or_switched_off() {
    let setup = Setup::new().await.unwrap();
    setup.switch(OTHER, false).await.unwrap();
    setup.at(5);

    let first = setup.claim(KEY).await.unwrap();
    let again = setup.claim(KEY).await.unwrap();
    let off = setup.claim(OTHER).await.unwrap();

    let labels = [first.run.label(), again.run.label(), off.run.label()];
    assert_eq!(labels, ["claimed", "taken", "switched-off"]);
}

#[tokio::test]
async fn the_switches_asked_for_come_in_their_order_and_a_cron_with_no_row_never_changed() {
    let setup = Setup::new().await.unwrap();
    let no_row = database::queries::cron_runs::Key::new("a-never-switched-cron");
    let not_asked = database::queries::cron_runs::Key::new("a-cron-not-asked");
    setup.at(5);
    setup.switch(KEY, false).await.unwrap();
    setup.switch(not_asked, false).await.unwrap();
    setup.at(10);
    setup.switch(KEY, true).await.unwrap();
    setup.at(15);
    setup.switch(OTHER, false).await.unwrap();
    let admin = setup.switcher;

    let asked = database::queries::crons::Keys::new(vec![OTHER, no_row, KEY]).unwrap();
    let read = setup.database.read(async move |connection| {
        let named = database::queries::admin_users::public_ids(connection, &[admin]).await?;
        let switches = database::queries::crons::switches(connection, &asked).await?;
        Ok((named[0].public_id, switches))
    });
    let (by_public_id, switches) = read.await.unwrap();

    let changed = |enabled, at| {
        database::queries::crons::Switch::Changed(database::queries::crons::Change {
            enabled,
            at,
            by_public_id,
        })
    };
    assert_eq!(
        switches,
        [
            changed(false, at(15)),
            database::queries::crons::Switch::NeverChanged,
            changed(true, at(10))
        ]
    );
}

#[test]
fn the_keys_asked_for_are_each_of_a_cron_of_its_own_and_switches_max_at_most() {
    let words = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen",
    ];
    let keys: Vec<_> = words.map(database::queries::cron_runs::Key::new).to_vec();
    assert_eq!(keys.len(), database::queries::crons::SWITCHES_MAX + 1);

    let too_many = database::queries::crons::Keys::new(keys.clone());
    let fits = database::queries::crons::Keys::new(keys[1..].to_vec());
    let same = database::queries::crons::Keys::new(vec![KEY, OTHER, KEY]);

    assert_eq!(too_many, Err(database::queries::crons::KeysError::TooMany(17)));
    assert!(fits.is_ok());
    assert_eq!(same, Err(database::queries::crons::KeysError::SameKey(KEY)));
}

#[tokio::test]
async fn a_default_on_cron_claims_with_no_row_and_disabling_inserts_a_row_that_stops_claims() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);

    let first = setup.claim_default_on(KEY).await.unwrap();
    let run = claimed(&first.run);
    assert_eq!(
        claim(&setup.database, OTHER, false).await.unwrap().run,
        database::queries::cron_runs::SlotRun::SwitchedOff
    );
    setup.switch_with_default(OTHER, false, false).await.unwrap();
    assert_eq!(setup.rows().await.unwrap(), Vec::<String>::new());
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 open"]);

    setup.switch_with_default(KEY, true, true).await.unwrap();
    assert_eq!(setup.rows().await.unwrap(), Vec::<String>::new());

    setup.at(10);
    setup.switch_with_default(KEY, false, true).await.unwrap();
    let switcher = *setup.switcher;
    assert_eq!(setup.rows().await.unwrap(), [format!("a-cron off 10 {switcher}")]);

    setup.at(15);
    setup.switch_with_default(KEY, false, true).await.unwrap();
    assert_eq!(setup.rows().await.unwrap(), [format!("a-cron off 10 {switcher}")]);

    setup.at(20);
    let finished = setup.database.write(async |connection| {
        let ended = database::queries::cron_runs::Ended::Success;
        database::queries::cron_runs::finish(connection, &run, &ended).await
    });
    assert!(finished.await.unwrap());

    setup.at(65);
    let skipped = setup.claim_default_on(KEY).await.unwrap();
    assert_eq!(skipped.run, database::queries::cron_runs::SlotRun::SwitchedOff);
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 success"]);

    setup.at(70);
    setup.switch_with_default(KEY, true, true).await.unwrap();
    setup.at(125);
    let _next = claimed(&setup.claim_default_on(KEY).await.unwrap().run);
    assert_eq!(setup.rows().await.unwrap(), [format!("a-cron on 70 {switcher}")]);
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 success", "a-cron 120 open"]);
}
