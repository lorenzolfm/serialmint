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

const SET_CRON_ENABLED: database::queries::admin_logs::Method =
    match database::queries::admin_logs::Method::new(
        database::queries::admin_logs::SERVICE,
        "SetCronEnabled",
    ) {
        Ok(method) => method,
        Err(_) => panic!("SetCronEnabled makes a method of admin_method"),
    };

fn at(seconds: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_762_599_960 + seconds)
}

struct Setup {
    _test_database: database::testing::TestDatabase,
    url: String,
    database: database::Database,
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
        let client = read_committed_client(&url).await?;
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
                SET_CRON_ENABLED,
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

    fn pod(&self) -> database::Database {
        pod(&self.url, &self.seconds).unwrap_or_else(|error| unreachable!("{error}"))
    }

    async fn claim(
        &self,
        key: database::queries::cron_runs::Key,
    ) -> Result<database::queries::cron_runs::Claim, database::Error> {
        claim(&self.database, key).await
    }

    async fn switch(
        &self,
        key: database::queries::cron_runs::Key,
        enabled: bool,
    ) -> Result<bool, tokio_postgres::Error> {
        let seconds = self.seconds.load(std::sync::atomic::Ordering::SeqCst);
        switch(&self.client, key, enabled, self.switcher, seconds).await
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
) -> Result<database::Database, database::BuildError> {
    let read = std::sync::Arc::clone(seconds);
    let clock = std::sync::Arc::new(move || at(read.load(std::sync::atomic::Ordering::SeqCst)));
    database::Database::build_with_clock(
        url,
        std::num::NonZeroUsize::MIN,
        CONNECTION_WAIT_MAX,
        clock,
    )
}

async fn admin(
    database: &database::Database,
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
        database::queries::admin_users::Host::try_from("scaffold-7d9f8b6c4-x2k8q".to_owned())?;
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
    database: &database::Database,
    key: database::queries::cron_runs::Key,
) -> Result<database::queries::cron_runs::Claim, database::Error> {
    let claim = database.write(async |connection| {
        database::queries::cron_runs::claim(connection, key, EVERY, TIMEOUT).await
    });
    claim.await
}

async fn switch(
    client: &tokio_postgres::Client,
    key: database::queries::cron_runs::Key,
    enabled: bool,
    by: database::types::AdminUserId,
    seconds: i64,
) -> Result<bool, tokio_postgres::Error> {
    let at = "TIMESTAMPTZ 'epoch' + ($3::bigint + 1762599960) * INTERVAL '1 second'";
    let switch = if enabled {
        format!(
            "INSERT INTO crons (key, enabled, changed_at, changed_by_admin_user_id)
             VALUES ($1::text, TRUE, {at}, $2)
             ON CONFLICT (key) DO UPDATE
               SET enabled = TRUE, changed_at = EXCLUDED.changed_at,
                 changed_by_admin_user_id = EXCLUDED.changed_by_admin_user_id
               WHERE NOT crons.enabled"
        )
    } else {
        format!(
            "UPDATE crons SET enabled = FALSE, changed_at = {at}, changed_by_admin_user_id = $2
             WHERE key = $1::text AND enabled"
        )
    };
    let switched = client.execute(&switch, &[&key.get(), &*by, &seconds]).await?;
    Ok(switched == 1)
}

async fn read_committed_client(url: &str) -> Result<tokio_postgres::Client, tokio_postgres::Error> {
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
    Ok(client)
}

fn claimed(run: &database::queries::cron_runs::SlotRun) -> database::queries::cron_runs::Claimed {
    let database::queries::cron_runs::SlotRun::Claimed(claimed) = run else {
        unreachable!("{run:?}: a slot claimed");
    };
    claimed.clone()
}

#[tokio::test]
async fn a_cron_no_admin_switched_claims_no_slot_and_its_claim_writes_no_row() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);

    let claim = setup.claim(KEY).await.unwrap();

    assert_eq!(
        (claim.slot, claim.run),
        (at(0), database::queries::cron_runs::SlotRun::SwitchedOff)
    );
    setup.at(65);
    let next = setup.claim(KEY).await.unwrap();
    assert_eq!(next.run, database::queries::cron_runs::SlotRun::SwitchedOff);
    assert_eq!(setup.rows().await.unwrap(), Vec::<String>::new());
    assert_eq!(setup.runs().await.unwrap(), Vec::<String>::new());
}

#[tokio::test]
async fn a_cron_with_no_row_is_switched_off_with_no_write_and_on_with_its_row() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);

    assert!(!setup.switch(KEY, false).await.unwrap());
    assert!(setup.switch(OTHER, true).await.unwrap());

    setup.at(10);
    let off = setup.claim(KEY).await.unwrap();
    let on = setup.claim(OTHER).await.unwrap();
    assert_eq!(off.run, database::queries::cron_runs::SlotRun::SwitchedOff);
    let _run = claimed(&on.run);
    let switcher = *setup.switcher;
    assert_eq!(setup.rows().await.unwrap(), [format!("another-cron on 5 {switcher}")]);
    assert_eq!(setup.runs().await.unwrap(), ["another-cron 0 open"]);
}

#[tokio::test]
async fn a_cron_switched_off_claims_no_slot_and_writes_no_run_until_it_is_on_again() {
    let setup = Setup::new().await.unwrap();
    assert!(setup.switch(KEY, true).await.unwrap());
    setup.at(5);
    let run = claimed(&setup.claim(KEY).await.unwrap().run);
    setup.at(10);
    assert!(setup.switch(KEY, false).await.unwrap());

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
    assert!(setup.switch(KEY, true).await.unwrap());
    setup.at(125);
    let _next = claimed(&setup.claim(KEY).await.unwrap().run);
    assert_eq!(setup.runs().await.unwrap(), ["a-cron 0 success", "a-cron 120 open"]);
    let switcher = *setup.switcher;
    assert_eq!(setup.rows().await.unwrap(), [format!("a-cron on 70 {switcher}")]);
}

#[tokio::test]
async fn a_dead_pod_s_overdue_run_is_abandoned_with_its_cron_off() {
    let setup = Setup::new().await.unwrap();
    assert!(setup.switch(KEY, true).await.unwrap());
    setup.at(5);
    let _run = claimed(&setup.claim(KEY).await.unwrap().run);
    setup.at(10);
    assert!(setup.switch(KEY, false).await.unwrap());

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
async fn a_claim_and_a_first_switch_on_of_one_cron_at_once_keep_the_switch() {
    let setup = Setup::new().await.unwrap();
    let pod = setup.pod();
    let switching_client = read_committed_client(&setup.url).await.unwrap();
    let keys = ["race-zero", "race-one", "race-two", "race-three", "race-four", "race-five"]
        .map(database::queries::cron_runs::Key::new);
    setup.at(5);
    let switcher = setup.switcher;

    let mut won = Vec::new();
    for key in keys {
        let barrier = tokio::sync::Barrier::new(2);
        let claiming = async {
            barrier.wait().await;
            claim(&pod, key).await.unwrap()
        };
        let switching = async {
            barrier.wait().await;
            switch(&switching_client, key, true, switcher, 5).await.unwrap()
        };

        let (claim, on) = tokio::join!(claiming, switching);

        assert!(on, "{}", key.get());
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
        keys.iter().map(|key| format!("{} on 5 {switcher}", key.get())).collect();
    rows.sort();
    assert_eq!(setup.rows().await.unwrap(), rows);
    won.sort();
    assert_eq!(setup.runs().await.unwrap(), won);
}

#[tokio::test]
async fn a_claim_s_run_is_labelled_claimed_taken_or_switched_off() {
    let setup = Setup::new().await.unwrap();
    assert!(setup.switch(KEY, true).await.unwrap());
    setup.at(5);

    let first = setup.claim(KEY).await.unwrap();
    let again = setup.claim(KEY).await.unwrap();
    let off = setup.claim(OTHER).await.unwrap();

    let labels = [first.run.label(), again.run.label(), off.run.label()];
    assert_eq!(labels, ["claimed", "taken", "switched-off"]);
}
