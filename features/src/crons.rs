pub struct SetEnabled<S: ?Sized> {
    pub cron: crate::cron::Scheduled<S>,
    pub enabled: bool,
}

impl<S: ?Sized> Clone for SetEnabled<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: ?Sized> Copy for SetEnabled<S> {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum SetOutcome {
    Set,
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl From<crate::admin_permissions::PermissionRefused> for SetOutcome {
    fn from(refused: crate::admin_permissions::PermissionRefused) -> Self {
        match refused {
            crate::admin_permissions::PermissionRefused::NoSession => Self::NoSession,
            crate::admin_permissions::PermissionRefused::MustChangePassword => {
                Self::MustChangePassword
            },
            crate::admin_permissions::PermissionRefused::Forbidden => Self::Forbidden,
        }
    }
}

pub async fn set<S: ?Sized>(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    set: SetEnabled<S>,
) -> Result<SetOutcome, database::Error> {
    let SetEnabled { cron, enabled } = set;
    let key = cron.key();
    let setting =
        database::queries::crons::Setting { enabled, default_enabled: cron.default_enabled() };
    let digest = token.digest();
    let written = database.write(async move |connection| {
        let permission = crate::admin_permissions::Permission::SET_CRON_ENABLED;
        let admin =
            match crate::admin_permissions::permitted(connection, &digest, permission).await? {
                std::ops::ControlFlow::Continue(admin) => admin,
                std::ops::ControlFlow::Break(refused) => return Ok(refused.into()),
            };
        database::queries::crons::set(connection, key, setting, admin.id()).await?;
        Ok(SetOutcome::Set)
    });
    written.await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub key: database::queries::cron_runs::Key,
    pub interval: database::queries::cron_runs::Interval,
    pub timeout: database::queries::cron_runs::Timeout,
    pub default_enabled: bool,
    pub switch: database::queries::crons::Switch,
    pub latest_run: Option<database::queries::cron_runs::LatestRun>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListOutcome<L = Vec<Listed>> {
    Listed(L),
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl<L> From<crate::admin_permissions::PermissionRefused> for ListOutcome<L> {
    fn from(refused: crate::admin_permissions::PermissionRefused) -> Self {
        match refused {
            crate::admin_permissions::PermissionRefused::NoSession => Self::NoSession,
            crate::admin_permissions::PermissionRefused::MustChangePassword => {
                Self::MustChangePassword
            },
            crate::admin_permissions::PermissionRefused::Forbidden => Self::Forbidden,
        }
    }
}

pub async fn list<S: crate::cron::Schedule + ?Sized>(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    schedule: &S,
) -> Result<ListOutcome, database::Error> {
    let crons = schedule.specs();
    let keys = schedule.keys().clone();
    let digest = token.digest();
    let read = database.write(async move |connection| {
        let permission = crate::admin_permissions::Permission::LIST_CRONS;
        if let std::ops::ControlFlow::Break(refused) =
            crate::admin_permissions::permitted(connection, &digest, permission).await?
        {
            return Ok(refused.into());
        }
        let switches = database::queries::crons::switches(connection, &keys).await?;
        let latest_runs = database::queries::cron_runs::latest(connection, &keys).await?;
        Ok(ListOutcome::Listed((switches, latest_runs)))
    });
    let (switches, latest_runs) = match read.await? {
        ListOutcome::Listed(listed) => listed,
        ListOutcome::NoSession => return Ok(ListOutcome::NoSession),
        ListOutcome::MustChangePassword => return Ok(ListOutcome::MustChangePassword),
        ListOutcome::Forbidden => return Ok(ListOutcome::Forbidden),
    };
    assert_eq!(switches.len(), crons.len(), "a switch for each cron");
    assert_eq!(latest_runs.len(), crons.len(), "a latest run slot for each cron");
    let listed = crons
        .iter()
        .zip(switches)
        .zip(latest_runs)
        .map(|((cron, switch), latest_run)| Listed {
            key: cron.key,
            interval: cron.interval,
            timeout: cron.timeout,
            default_enabled: cron.default_enabled,
            switch,
            latest_run,
        })
        .collect();
    Ok(ListOutcome::Listed(listed))
}

#[cfg(test)]
mod tests {
    const OTHER: &str = "other@example.com";

    const THIRD: &str = "third@example.com";

    const FOURTH: &str = "fourth@example.com";

    const HOUR: std::time::Duration = std::time::Duration::from_hours(1);

    const MINUTE: std::time::Duration = std::time::Duration::from_secs(60);

    const fn spec(
        key: &'static str,
        interval: std::time::Duration,
        timeout: std::time::Duration,
        default_enabled: bool,
    ) -> crate::cron::Spec {
        crate::cron::Spec {
            key: database::queries::cron_runs::Key::new(key),
            interval: database::queries::cron_runs::Interval::new(interval),
            timeout: database::queries::cron_runs::Timeout::new(timeout),
            default_enabled,
        }
    }

    const PRUNE: crate::cron::Spec = spec("prune-cron-runs", HOUR, MINUTE, true);

    const CRONS: &[crate::cron::Spec] = &[
        spec("a-cron", HOUR, MINUTE, true),
        spec("another-cron", MINUTE, std::time::Duration::from_secs(5), true),
    ];

    const RACED: &[crate::cron::Spec] = &[
        spec("race-zero", HOUR, MINUTE, true),
        spec("race-one", HOUR, MINUTE, true),
        spec("race-two", HOUR, MINUTE, true),
        spec("race-three", HOUR, MINUTE, true),
        spec("race-four", HOUR, MINUTE, true),
        spec("race-five", HOUR, MINUTE, true),
    ];

    struct TestSchedule {
        specs: Vec<crate::cron::Spec>,
        keys: database::queries::crons::Keys,
    }

    impl crate::cron::Schedule for TestSchedule {
        fn specs(&self) -> &[crate::cron::Spec] {
            &self.specs
        }

        fn keys(&self) -> &database::queries::crons::Keys {
            &self.keys
        }
    }

    fn schedule(crons: &[crate::cron::Spec]) -> TestSchedule {
        let specs: Vec<crate::cron::Spec> =
            std::iter::once(PRUNE).chain(crons.iter().copied()).collect();
        let keys = database::queries::crons::Keys::new(specs.iter().map(|spec| spec.key).collect())
            .unwrap();
        TestSchedule { specs, keys }
    }

    async fn holder(
        setup: &crate::admin_sessions::tests::Setup,
        root: &crate::admin_permissions::tests::Signed,
        email: &str,
    ) -> crate::admin_permissions::tests::Signed {
        let permission = crate::admin_permissions::Permission::SET_CRON_ENABLED;
        holder_of(setup, root, email, permission).await
    }

    async fn holder_of(
        setup: &crate::admin_sessions::tests::Setup,
        root: &crate::admin_permissions::tests::Signed,
        email: &str,
        permission: crate::admin_permissions::Permission,
    ) -> crate::admin_permissions::tests::Signed {
        let holder = crate::admin_permissions::tests::other(setup, email).await;
        let (root, to) = (root.public_id, holder.public_id);
        let granted = setup.database.write(async move |connection| {
            let found = database::queries::admin_users::find_by_public_id(connection, root);
            let root = found.await?.unwrap().id;
            let found = database::queries::admin_users::find_by_public_id(connection, to);
            let to = found.await?.unwrap().id;
            let attempt = database::queries::admin_user_auth_attempts::Attempt::step_up(
                database::queries::admin_user_auth_attempts::StepUp::GrantPermission,
                database::queries::admin_user_auth_attempts::ActiveGate::Open,
                database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
                database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
            );
            let attempt = attempt.judged().unwrap_or_else(|failed| unreachable!("{failed:?}"));
            let address = crate::admin_sessions::tests::client_address();
            database::queries::admin_user_auth_attempts::record(connection, root, attempt, address)
                .await?;
            let method = permission.method();
            database::queries::admin_user_permissions::grant(connection, to, method, root, None)
                .await
        });
        granted.await.unwrap();
        holder
    }

    async fn switch(
        database: &database::Pool,
        schedule: &TestSchedule,
        token: &crate::admin_sessions::Token,
        key: &str,
        enabled: bool,
    ) -> crate::crons::SetOutcome {
        let parsed = database::queries::cron_runs::KeyName::parse(key).unwrap();
        let Some(cron) = crate::cron::find(schedule, parsed) else {
            panic!("{key}: a cron the test's schedule runs");
        };
        let set = crate::crons::SetEnabled { cron, enabled };
        crate::crons::set(database, token, set).await.unwrap()
    }

    const ROWS: &str = "SELECT concat_ws(' ', crons.key,
                          CASE WHEN crons.enabled THEN 'on' ELSE 'off' END,
                          EXTRACT(EPOCH FROM crons.changed_at)::bigint, admin_users.public_id)
                        FROM crons
                        JOIN admin_users ON admin_users.id = crons.changed_by_admin_user_id";

    async fn rows(setup: &crate::admin_sessions::tests::Setup) -> Vec<String> {
        let select = format!("{ROWS} ORDER BY crons.key");
        let rows = setup.client.query(&select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    async fn row_of(setup: &crate::admin_sessions::tests::Setup, key: &str) -> Vec<String> {
        let select = format!("{ROWS} WHERE crons.key = $1::text");
        let rows = setup.client.query(&select, &[&key]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    fn row(
        key: &str,
        enabled: bool,
        at: time::OffsetDateTime,
        by: &crate::admin_permissions::tests::Signed,
    ) -> String {
        let switch = if enabled { "on" } else { "off" };
        format!("{key} {switch} {} {}", at.unix_timestamp(), *by.public_id)
    }

    fn now(setup: &crate::admin_sessions::tests::Setup) -> time::OffsetDateTime {
        *setup.clock.lock().unwrap()
    }

    #[tokio::test]
    async fn a_cron_is_made_off_with_its_admin_and_the_transaction_s_time_then_switched_on() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        setup.pass(MINUTE);
        let off_at = now(&setup);

        let off = switch(&setup.database, &schedule, &other.token, "a-cron", false).await;
        let made = rows(&setup).await;
        setup.pass(MINUTE);
        let on_at = now(&setup);
        let on = switch(&setup.database, &schedule, &third.token, "a-cron", true).await;

        assert_eq!([off, on], [crate::crons::SetOutcome::Set; 2]);
        assert_eq!(made, [row("a-cron", false, off_at, &other)]);
        assert_eq!(rows(&setup).await, [row("a-cron", true, on_at, &third)]);
    }

    #[tokio::test]
    async fn a_switch_to_what_is_already_set_or_on_with_no_row_succeeds_and_writes_nothing() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        let off_at = now(&setup);
        let off = switch(&setup.database, &schedule, &other.token, "a-cron", false).await;
        let other_off =
            switch(&setup.database, &schedule, &other.token, "another-cron", false).await;
        let on_at = now(&setup);
        let on = switch(&setup.database, &schedule, &other.token, "another-cron", true).await;
        assert_eq!([off, other_off, on], [crate::crons::SetOutcome::Set; 3]);
        setup.pass(MINUTE);

        let again_off = switch(&setup.database, &schedule, &third.token, "a-cron", false).await;
        let again_on = switch(&setup.database, &schedule, &third.token, "another-cron", true).await;
        let never_off =
            switch(&setup.database, &schedule, &third.token, "prune-cron-runs", true).await;

        assert_eq!([again_off, again_on, never_off], [crate::crons::SetOutcome::Set; 3]);
        assert_eq!(
            rows(&setup).await,
            [row("a-cron", false, off_at, &other), row("another-cron", true, on_at, &other)]
        );
    }

    #[tokio::test]
    async fn a_switch_without_a_session_a_changed_password_or_the_grant_is_refused_unwritten() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let other = holder(&setup, &root, OTHER).await;
        let signed_out = holder(&setup, &root, THIRD).await;
        let out = crate::admin_sessions::sign_out(&setup.database, &signed_out.token);
        assert_eq!(out.await.unwrap(), crate::admin_sessions::SignOutOutcome::SignedOut);
        let issued = crate::admin_permissions::tests::issued(&setup, FOURTH).await;
        assert!(issued.signed_in.password_must_change);

        let mut outcomes = Vec::new();
        for by in [&root.token, &signed_out.token, &issued.signed_in.token] {
            outcomes.push(switch(&setup.database, &schedule, by, "a-cron", false).await);
        }

        let refused = [
            crate::crons::SetOutcome::Forbidden,
            crate::crons::SetOutcome::NoSession,
            crate::crons::SetOutcome::MustChangePassword,
        ];
        assert_eq!(outcomes, refused);
        assert_eq!(rows(&setup).await, Vec::<String>::new());
        let off = switch(&setup.database, &schedule, &other.token, "a-cron", false).await;
        assert_eq!(off, crate::crons::SetOutcome::Set);
    }

    #[tokio::test]
    async fn a_list_without_a_session_a_changed_password_or_the_grant_is_refused() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let switcher = holder(&setup, &root, OTHER).await;
        let permission = crate::admin_permissions::Permission::LIST_CRONS;
        let signed_out = holder_of(&setup, &root, THIRD, permission).await;
        let out = crate::admin_sessions::sign_out(&setup.database, &signed_out.token);
        assert_eq!(out.await.unwrap(), crate::admin_sessions::SignOutOutcome::SignedOut);
        let issued = crate::admin_permissions::tests::issued(&setup, FOURTH).await;
        assert!(issued.signed_in.password_must_change);

        let mut outcomes = Vec::new();
        for by in [&switcher.token, &signed_out.token, &issued.signed_in.token] {
            outcomes.push(crate::crons::list(&setup.database, by, &schedule).await.unwrap());
        }

        let refused = [
            crate::crons::ListOutcome::Forbidden,
            crate::crons::ListOutcome::NoSession,
            crate::crons::ListOutcome::MustChangePassword,
        ];
        assert_eq!(outcomes, refused);
    }

    #[tokio::test]
    async fn a_list_holds_each_scheduled_cron_in_order_and_none_the_schedule_dropped() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        let both = schedule(CRONS);
        let a_off = switch(&setup.database, &both, &third.token, "a-cron", false).await;
        setup.pass(MINUTE);
        let on_at = now(&setup);
        let on = switch(&setup.database, &both, &other.token, "a-cron", true).await;
        setup.pass(MINUTE);
        let prune_off =
            switch(&setup.database, &both, &other.token, "prune-cron-runs", false).await;
        assert_eq!([a_off, on, prune_off], [crate::crons::SetOutcome::Set; 3]);
        let off_at = now(&setup);
        let permission = crate::admin_permissions::Permission::LIST_CRONS;
        let reader = holder_of(&setup, &root, FOURTH, permission).await;

        let listed = crate::crons::list(&setup.database, &reader.token, &both);
        let listed = listed.await.unwrap();
        let fewer = schedule(&CRONS[1..]);
        let dropped = crate::crons::list(&setup.database, &reader.token, &fewer);
        let dropped = dropped.await.unwrap();

        let changed = |enabled, at, by: &crate::admin_permissions::tests::Signed| {
            database::queries::crons::Switch::Changed(database::queries::crons::Change {
                enabled,
                at,
                by_public_id: by.public_id,
            })
        };
        let prune = crate::crons::Listed {
            key: database::queries::cron_runs::Key::new("prune-cron-runs"),
            interval: database::queries::cron_runs::Interval::new(HOUR),
            timeout: database::queries::cron_runs::Timeout::new(MINUTE),
            default_enabled: true,
            switch: changed(false, off_at, &other),
            latest_run: None,
        };
        let a_cron = crate::crons::Listed {
            key: database::queries::cron_runs::Key::new("a-cron"),
            interval: database::queries::cron_runs::Interval::new(HOUR),
            timeout: database::queries::cron_runs::Timeout::new(MINUTE),
            default_enabled: true,
            switch: changed(true, on_at, &other),
            latest_run: None,
        };
        let another = crate::crons::Listed {
            key: database::queries::cron_runs::Key::new("another-cron"),
            interval: database::queries::cron_runs::Interval::new(MINUTE),
            timeout: database::queries::cron_runs::Timeout::new(std::time::Duration::from_secs(5)),
            default_enabled: true,
            switch: database::queries::crons::Switch::NeverChanged,
            latest_run: None,
        };
        assert_eq!(
            listed,
            crate::crons::ListOutcome::Listed(vec![prune.clone(), a_cron, another.clone()])
        );
        assert_eq!(dropped, crate::crons::ListOutcome::Listed(vec![prune, another]));
    }

    #[tokio::test]
    async fn two_admins_switching_one_cron_at_once_on_two_pods_switch_it_one_after_the_other() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(RACED);
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        let pods = [
            crate::admin_permissions::tests::pod(&setup),
            crate::admin_permissions::tests::pod(&setup),
        ];
        let at = now(&setup);

        let race = async |key: &str, first: bool, second: bool| {
            let barrier = tokio::sync::Barrier::new(2);
            let one = async {
                barrier.wait().await;
                switch(&pods[0], &schedule, &other.token, key, first).await
            };
            let two = async {
                barrier.wait().await;
                switch(&pods[1], &schedule, &third.token, key, second).await
            };
            let (one, two) = tokio::join!(one, two);
            [one, two]
        };

        for cron in RACED {
            let key = cron.key.get();
            let outcomes = race(key, false, false).await;
            assert_eq!(outcomes, [crate::crons::SetOutcome::Set; 2], "{key}");
            let made = row_of(&setup, key).await;
            let by_other = [row(key, false, at, &other)];
            let by_third = [row(key, false, at, &third)];
            assert!(made == by_other || made == by_third, "{key}: {made:?}");
        }

        setup.pass(MINUTE);
        let later = now(&setup);
        for cron in RACED {
            let key = cron.key.get();
            let outcomes = race(key, true, false).await;
            assert_eq!(outcomes, [crate::crons::SetOutcome::Set; 2], "{key}");
            let switched = row_of(&setup, key).await;
            let on_first = [row(key, false, later, &third)];
            let off_first = [row(key, true, later, &other)];
            assert!(switched == on_first || switched == off_first, "{key}: {switched:?}");
        }
    }

    #[tokio::test]
    async fn a_default_on_cron_writes_only_when_disabled_and_list_embeds_latest_run() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let switcher = holder(&setup, &root, OTHER).await;
        let reader =
            holder_of(&setup, &root, THIRD, crate::admin_permissions::Permission::LIST_CRONS).await;
        let default_on_specs = [
            spec("a-default-on", HOUR, MINUTE, true),
            spec("another-default-on", MINUTE, std::time::Duration::from_secs(5), true),
        ];
        let schedule = schedule(&default_on_specs);

        let noop_on =
            switch(&setup.database, &schedule, &switcher.token, "a-default-on", true).await;
        assert_eq!(noop_on, crate::crons::SetOutcome::Set);
        assert_eq!(rows(&setup).await, Vec::<String>::new());

        let disabled_at = now(&setup);
        let off = switch(&setup.database, &schedule, &switcher.token, "a-default-on", false).await;
        assert_eq!(off, crate::crons::SetOutcome::Set);
        assert_eq!(rows(&setup).await, [row("a-default-on", false, disabled_at, &switcher)]);

        let claimed_at = now(&setup);
        let key = database::queries::cron_runs::Key::new("another-default-on");
        let interval = database::queries::cron_runs::Interval::new(MINUTE);
        let timeout = database::queries::cron_runs::Timeout::new(std::time::Duration::from_secs(5));
        let claim = setup
            .database
            .write(async move |connection| {
                database::queries::cron_runs::claim(connection, key, interval, timeout, true).await
            })
            .await
            .unwrap();
        let database::queries::cron_runs::SlotRun::Claimed(run) = claim.run else {
            panic!("expected default-on cron to claim slot");
        };
        setup.pass(std::time::Duration::from_secs(2));
        let finished_at = now(&setup);
        let finished = setup
            .database
            .write(async move |connection| {
                let ended = database::queries::cron_runs::Ended::Failure(
                    database::queries::cron_runs::CronError::cut("upstream failed"),
                );
                database::queries::cron_runs::finish(connection, &run, &ended).await
            })
            .await
            .unwrap();
        assert!(finished);

        let listed = crate::crons::list(&setup.database, &reader.token, &schedule).await.unwrap();
        let crate::crons::ListOutcome::Listed(listed) = listed else {
            panic!("expected listed outcome: {listed:?}");
        };
        assert_eq!(listed.len(), 3);
        assert!(listed[1].default_enabled);
        assert_eq!(listed[1].latest_run, None);
        assert!(listed[2].default_enabled);
        assert_eq!(
            listed[2].latest_run,
            Some(database::queries::cron_runs::LatestRun {
                slot: claim.slot,
                started_at: claimed_at,
                deadline: claimed_at + timeout.get(),
                state: database::queries::cron_runs::RunState::Failure {
                    finished_at,
                    error: database::queries::cron_runs::CronError::cut("upstream failed"),
                },
            })
        );
    }

    #[tokio::test]
    async fn a_default_off_cron_writes_only_when_enabled() {
        let setup = crate::admin_sessions::tests::setup().await;
        let root = crate::admin_permissions::tests::first(&setup).await;
        let switcher = holder(&setup, &root, OTHER).await;
        let reader =
            holder_of(&setup, &root, THIRD, crate::admin_permissions::Permission::LIST_CRONS).await;
        let default_off_specs = [spec("a-default-off", HOUR, MINUTE, false)];
        let schedule = schedule(&default_off_specs);

        let noop_off =
            switch(&setup.database, &schedule, &switcher.token, "a-default-off", false).await;
        assert_eq!(noop_off, crate::crons::SetOutcome::Set);
        assert_eq!(rows(&setup).await, Vec::<String>::new());

        let enabled_at = now(&setup);
        let on = switch(&setup.database, &schedule, &switcher.token, "a-default-off", true).await;
        assert_eq!(on, crate::crons::SetOutcome::Set);
        assert_eq!(rows(&setup).await, [row("a-default-off", true, enabled_at, &switcher)]);

        let listed = crate::crons::list(&setup.database, &reader.token, &schedule).await.unwrap();
        let crate::crons::ListOutcome::Listed(listed) = listed else {
            panic!("expected listed outcome: {listed:?}");
        };
        assert_eq!(listed.len(), 2);
        assert!(!listed[1].default_enabled);
    }
}
