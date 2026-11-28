#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetEnabled {
    pub cron: crate::cron::Scheduled,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum SetOutcome {
    Set,
    NoSession,
    MustChangePassword,
    Forbidden,
}

pub async fn set(
    database: &database::Database,
    token: &crate::features::admin_sessions::Token,
    set: SetEnabled,
) -> Result<SetOutcome, database::Error> {
    let SetEnabled { cron, enabled } = set;
    let key = cron.key();
    let digest = token.digest();
    let written = database.write(async move |connection| {
        let Some(admin) =
            crate::features::admin_sessions::authenticated(connection, &digest).await?
        else {
            return Ok(SetOutcome::NoSession);
        };
        let permission = crate::features::admin_permissions::Permission::SET_CRON_ENABLED;
        match crate::features::admin_permissions::checked(connection, &admin, permission).await? {
            crate::features::admin_permissions::Checked::Permitted => {},
            crate::features::admin_permissions::Checked::Forbidden => {
                return Ok(SetOutcome::Forbidden);
            },
            crate::features::admin_permissions::Checked::MustChangePassword => {
                return Ok(SetOutcome::MustChangePassword);
            },
        }
        database::queries::crons::set(connection, key, enabled, admin.id()).await?;
        Ok(SetOutcome::Set)
    });
    written.await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    pub key: database::queries::cron_runs::Key,
    pub interval: database::queries::cron_runs::Interval,
    pub timeout: database::queries::cron_runs::Timeout,
    pub switch: database::queries::crons::Switch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListOutcome<L = Vec<Listed>> {
    Listed(L),
    NoSession,
    MustChangePassword,
    Forbidden,
}

pub async fn list(
    database: &database::Database,
    token: &crate::features::admin_sessions::Token,
    schedule: &crate::cron::Schedule,
) -> Result<ListOutcome, database::Error> {
    let crons = schedule.crons();
    let keys = schedule.keys().clone();
    let digest = token.digest();
    let read = database.write(async move |connection| {
        let Some(admin) =
            crate::features::admin_sessions::authenticated(connection, &digest).await?
        else {
            return Ok(ListOutcome::NoSession);
        };
        let permission = crate::features::admin_permissions::Permission::LIST_CRONS;
        match crate::features::admin_permissions::checked(connection, &admin, permission).await? {
            crate::features::admin_permissions::Checked::Permitted => {},
            crate::features::admin_permissions::Checked::Forbidden => {
                return Ok(ListOutcome::Forbidden);
            },
            crate::features::admin_permissions::Checked::MustChangePassword => {
                return Ok(ListOutcome::MustChangePassword);
            },
        }
        let switches = database::queries::crons::switches(connection, &keys).await?;
        Ok(ListOutcome::Listed(switches))
    });
    let switches = match read.await? {
        ListOutcome::Listed(switches) => switches,
        ListOutcome::NoSession => return Ok(ListOutcome::NoSession),
        ListOutcome::MustChangePassword => return Ok(ListOutcome::MustChangePassword),
        ListOutcome::Forbidden => return Ok(ListOutcome::Forbidden),
    };
    assert_eq!(switches.len(), crons.len(), "a switch for each cron");
    let listed = crons
        .iter()
        .zip(switches)
        .map(|(cron, switch)| Listed {
            key: cron.key(),
            interval: cron.interval(),
            timeout: cron.timeout(),
            switch,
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

    fn idle(_: crate::cron::Context, _: stop::Stop) -> crate::cron::JobFuture {
        Box::pin(async { Ok(crate::cron::JobEnd::Finished) })
    }

    static CRONS: &[crate::cron::Cron] = &[
        crate::cron::Cron::new("a-cron", HOUR, MINUTE, idle),
        crate::cron::Cron::new("another-cron", MINUTE, std::time::Duration::from_secs(5), idle),
    ];

    static RACED: &[crate::cron::Cron] = &[
        crate::cron::Cron::new("race-zero", HOUR, MINUTE, idle),
        crate::cron::Cron::new("race-one", HOUR, MINUTE, idle),
        crate::cron::Cron::new("race-two", HOUR, MINUTE, idle),
        crate::cron::Cron::new("race-three", HOUR, MINUTE, idle),
        crate::cron::Cron::new("race-four", HOUR, MINUTE, idle),
        crate::cron::Cron::new("race-five", HOUR, MINUTE, idle),
    ];

    fn schedule(crons: &'static [crate::cron::Cron]) -> crate::cron::Schedule {
        crate::cron::Schedule::new(crons).unwrap()
    }

    async fn holder(
        setup: &crate::features::admin_sessions::tests::Setup,
        root: &crate::features::admin_permissions::tests::Signed,
        email: &str,
    ) -> crate::features::admin_permissions::tests::Signed {
        let permission = crate::features::admin_permissions::Permission::SET_CRON_ENABLED;
        holder_of(setup, root, email, permission).await
    }

    async fn holder_of(
        setup: &crate::features::admin_sessions::tests::Setup,
        root: &crate::features::admin_permissions::tests::Signed,
        email: &str,
        permission: crate::features::admin_permissions::Permission,
    ) -> crate::features::admin_permissions::tests::Signed {
        let holder = crate::features::admin_permissions::tests::other(setup, email).await;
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
            let address = crate::features::admin_sessions::tests::client_address();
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
        database: &database::Database,
        schedule: &crate::cron::Schedule,
        token: &crate::features::admin_sessions::Token,
        key: &str,
        enabled: bool,
    ) -> crate::features::crons::SetOutcome {
        let Some(cron) = schedule.find(key) else {
            panic!("{key}: a cron the test's schedule runs");
        };
        let set = crate::features::crons::SetEnabled { cron, enabled };
        crate::features::crons::set(database, token, set).await.unwrap()
    }

    const ROWS: &str = "SELECT concat_ws(' ', crons.key,
                          CASE WHEN crons.enabled THEN 'on' ELSE 'off' END,
                          EXTRACT(EPOCH FROM crons.changed_at)::bigint, admin_users.public_id)
                        FROM crons
                        JOIN admin_users ON admin_users.id = crons.changed_by_admin_user_id";

    async fn rows(setup: &crate::features::admin_sessions::tests::Setup) -> Vec<String> {
        let select = format!("{ROWS} ORDER BY crons.key");
        let rows = setup.client.query(&select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    async fn row_of(
        setup: &crate::features::admin_sessions::tests::Setup,
        key: &str,
    ) -> Vec<String> {
        let select = format!("{ROWS} WHERE crons.key = $1::text");
        let rows = setup.client.query(&select, &[&key]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    fn row(
        key: &str,
        enabled: bool,
        at: time::OffsetDateTime,
        by: &crate::features::admin_permissions::tests::Signed,
    ) -> String {
        let switch = if enabled { "on" } else { "off" };
        format!("{key} {switch} {} {}", at.unix_timestamp(), *by.public_id)
    }

    fn now(setup: &crate::features::admin_sessions::tests::Setup) -> time::OffsetDateTime {
        *setup.clock.lock().unwrap()
    }

    #[tokio::test]
    async fn a_cron_is_made_on_with_its_admin_and_the_transaction_s_time_then_switched_off() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let root = crate::features::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        setup.pass(MINUTE);
        let on_at = now(&setup);

        let on = switch(&setup.database, &schedule, &other.token, "a-cron", true).await;
        let made = rows(&setup).await;
        setup.pass(MINUTE);
        let off_at = now(&setup);
        let off = switch(&setup.database, &schedule, &third.token, "a-cron", false).await;

        assert_eq!([on, off], [crate::features::crons::SetOutcome::Set; 2]);
        assert_eq!(made, [row("a-cron", true, on_at, &other)]);
        assert_eq!(rows(&setup).await, [row("a-cron", false, off_at, &third)]);
    }

    #[tokio::test]
    async fn a_switch_to_what_is_already_set_or_off_with_no_row_succeeds_and_writes_nothing() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let root = crate::features::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        let on_at = now(&setup);
        let on = switch(&setup.database, &schedule, &other.token, "a-cron", true).await;
        let other_on = switch(&setup.database, &schedule, &other.token, "another-cron", true).await;
        let off_at = now(&setup);
        let off = switch(&setup.database, &schedule, &other.token, "another-cron", false).await;
        assert_eq!([on, other_on, off], [crate::features::crons::SetOutcome::Set; 3]);
        setup.pass(MINUTE);

        let again_on = switch(&setup.database, &schedule, &third.token, "a-cron", true).await;
        let again_off =
            switch(&setup.database, &schedule, &third.token, "another-cron", false).await;
        let never_on =
            switch(&setup.database, &schedule, &third.token, "prune-cron-runs", false).await;

        assert_eq!([again_on, again_off, never_on], [crate::features::crons::SetOutcome::Set; 3]);
        assert_eq!(
            rows(&setup).await,
            [row("a-cron", true, on_at, &other), row("another-cron", false, off_at, &other)]
        );
    }

    #[tokio::test]
    async fn a_switch_without_a_session_a_changed_password_or_the_grant_is_refused_unwritten() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let root = crate::features::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let other = holder(&setup, &root, OTHER).await;
        let signed_out = holder(&setup, &root, THIRD).await;
        let out = crate::features::admin_sessions::sign_out(&setup.database, &signed_out.token);
        assert_eq!(out.await.unwrap(), crate::features::admin_sessions::SignOutOutcome::SignedOut);
        let issued = crate::features::admin_permissions::tests::issued(&setup, FOURTH).await;
        assert!(issued.signed_in.password_must_change);

        let mut outcomes = Vec::new();
        for by in [&root.token, &signed_out.token, &issued.signed_in.token] {
            outcomes.push(switch(&setup.database, &schedule, by, "a-cron", true).await);
        }

        let refused = [
            crate::features::crons::SetOutcome::Forbidden,
            crate::features::crons::SetOutcome::NoSession,
            crate::features::crons::SetOutcome::MustChangePassword,
        ];
        assert_eq!(outcomes, refused);
        assert_eq!(rows(&setup).await, Vec::<String>::new());
        let on = switch(&setup.database, &schedule, &other.token, "a-cron", true).await;
        assert_eq!(on, crate::features::crons::SetOutcome::Set);
    }

    #[tokio::test]
    async fn a_list_without_a_session_a_changed_password_or_the_grant_is_refused() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let root = crate::features::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(CRONS);
        let switcher = holder(&setup, &root, OTHER).await;
        let permission = crate::features::admin_permissions::Permission::LIST_CRONS;
        let signed_out = holder_of(&setup, &root, THIRD, permission).await;
        let out = crate::features::admin_sessions::sign_out(&setup.database, &signed_out.token);
        assert_eq!(out.await.unwrap(), crate::features::admin_sessions::SignOutOutcome::SignedOut);
        let issued = crate::features::admin_permissions::tests::issued(&setup, FOURTH).await;
        assert!(issued.signed_in.password_must_change);

        let mut outcomes = Vec::new();
        for by in [&switcher.token, &signed_out.token, &issued.signed_in.token] {
            outcomes
                .push(crate::features::crons::list(&setup.database, by, &schedule).await.unwrap());
        }

        let refused = [
            crate::features::crons::ListOutcome::Forbidden,
            crate::features::crons::ListOutcome::NoSession,
            crate::features::crons::ListOutcome::MustChangePassword,
        ];
        assert_eq!(outcomes, refused);
    }

    #[tokio::test]
    async fn a_list_holds_each_scheduled_cron_in_order_and_none_the_schedule_dropped() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let root = crate::features::admin_permissions::tests::first(&setup).await;
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        let both = schedule(CRONS);
        let on_at = now(&setup);
        let on = switch(&setup.database, &both, &other.token, "a-cron", true).await;
        setup.pass(MINUTE);
        let prune_on = switch(&setup.database, &both, &third.token, "prune-cron-runs", true).await;
        setup.pass(MINUTE);
        let prune_off =
            switch(&setup.database, &both, &other.token, "prune-cron-runs", false).await;
        assert_eq!([on, prune_on, prune_off], [crate::features::crons::SetOutcome::Set; 3]);
        let off_at = now(&setup);
        let permission = crate::features::admin_permissions::Permission::LIST_CRONS;
        let reader = holder_of(&setup, &root, FOURTH, permission).await;

        let listed = crate::features::crons::list(&setup.database, &reader.token, &both);
        let listed = listed.await.unwrap();
        let fewer = schedule(&CRONS[1..]);
        let dropped = crate::features::crons::list(&setup.database, &reader.token, &fewer);
        let dropped = dropped.await.unwrap();

        let changed = |enabled, at, by: &crate::features::admin_permissions::tests::Signed| {
            database::queries::crons::Switch::Changed(database::queries::crons::Change {
                enabled,
                at,
                by_public_id: by.public_id,
            })
        };
        let prune = crate::features::crons::Listed {
            key: database::queries::cron_runs::Key::new("prune-cron-runs"),
            interval: database::queries::cron_runs::Interval::new(HOUR),
            timeout: database::queries::cron_runs::Timeout::new(MINUTE),
            switch: changed(false, off_at, &other),
        };
        let a_cron = crate::features::crons::Listed {
            key: database::queries::cron_runs::Key::new("a-cron"),
            interval: database::queries::cron_runs::Interval::new(HOUR),
            timeout: database::queries::cron_runs::Timeout::new(MINUTE),
            switch: changed(true, on_at, &other),
        };
        let another = crate::features::crons::Listed {
            key: database::queries::cron_runs::Key::new("another-cron"),
            interval: database::queries::cron_runs::Interval::new(MINUTE),
            timeout: database::queries::cron_runs::Timeout::new(std::time::Duration::from_secs(5)),
            switch: database::queries::crons::Switch::NeverChanged,
        };
        assert_eq!(
            listed,
            crate::features::crons::ListOutcome::Listed(vec![prune, a_cron, another])
        );
        assert_eq!(dropped, crate::features::crons::ListOutcome::Listed(vec![prune, another]));
    }

    #[tokio::test]
    async fn two_admins_switching_one_cron_at_once_on_two_pods_switch_it_one_after_the_other() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let root = crate::features::admin_permissions::tests::first(&setup).await;
        let schedule = schedule(RACED);
        let other = holder(&setup, &root, OTHER).await;
        let third = holder(&setup, &root, THIRD).await;
        let pods = [
            crate::features::admin_permissions::tests::pod(&setup),
            crate::features::admin_permissions::tests::pod(&setup),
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
            let key = cron.key().get();
            let outcomes = race(key, true, true).await;
            assert_eq!(outcomes, [crate::features::crons::SetOutcome::Set; 2], "{key}");
            let made = row_of(&setup, key).await;
            let by_other = [row(key, true, at, &other)];
            let by_third = [row(key, true, at, &third)];
            assert!(made == by_other || made == by_third, "{key}: {made:?}");
        }

        setup.pass(MINUTE);
        let later = now(&setup);
        for cron in RACED {
            let key = cron.key().get();
            let outcomes = race(key, false, true).await;
            assert_eq!(outcomes, [crate::features::crons::SetOutcome::Set; 2], "{key}");
            let switched = row_of(&setup, key).await;
            let off_first = [row(key, true, later, &third)];
            let on_first = [row(key, false, later, &other)];
            assert!(switched == off_first || switched == on_first, "{key}: {switched:?}");
        }
    }
}
