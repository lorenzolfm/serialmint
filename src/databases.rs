const PUBLIC: database_runtime::PoolOptions = database_runtime::PoolOptions::new(
    "public",
    std::num::NonZeroU16::new(9).unwrap(),
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap(),
);

const ADMIN: database_runtime::PoolOptions = database_runtime::PoolOptions::new(
    "admin",
    std::num::NonZeroU16::new(2).unwrap(),
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap(),
);

const OUTBOX: database_runtime::PoolOptions = database_runtime::PoolOptions::new(
    "outbox",
    std::num::NonZeroU16::new(24).unwrap(),
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap(),
);

const CRONS: database_runtime::PoolOptions = database_runtime::PoolOptions::new(
    "crons",
    std::num::NonZeroU16::new(10).unwrap(),
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap(),
);

const MCP: database_runtime::PoolOptions = database_runtime::PoolOptions::new(
    "mcp",
    std::num::NonZeroU16::new(2).unwrap(),
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap(),
);

pub(crate) const COMMAND: database_runtime::PoolOptions = database_runtime::PoolOptions::new(
    "command",
    std::num::NonZeroU16::MIN,
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap(),
);

#[derive(Clone, Copy)]
enum ServedPool {
    Public,
    Admin,
    Outbox,
    Crons,
}

impl ServedPool {
    const COUNT: usize = 4;

    const ALL: [Self; Self::COUNT] = [Self::Public, Self::Admin, Self::Outbox, Self::Crons];

    const fn index(self) -> usize {
        match self {
            Self::Public => 0,
            Self::Admin => 1,
            Self::Outbox => 2,
            Self::Crons => 3,
        }
    }

    const fn options(self) -> database_runtime::PoolOptions {
        match self {
            Self::Public => PUBLIC,
            Self::Admin => ADMIN,
            Self::Outbox => OUTBOX,
            Self::Crons => CRONS,
        }
    }
}

const _: () = {
    assert!(matches!(ServedPool::ALL[ServedPool::Public.index()], ServedPool::Public));
    assert!(matches!(ServedPool::ALL[ServedPool::Admin.index()], ServedPool::Admin));
    assert!(matches!(ServedPool::ALL[ServedPool::Outbox.index()], ServedPool::Outbox));
    assert!(matches!(ServedPool::ALL[ServedPool::Crons.index()], ServedPool::Crons));
};

const SERVED: [database_runtime::PoolOptions; ServedPool::COUNT] = [
    ServedPool::Public.options(),
    ServedPool::Admin.options(),
    ServedPool::Outbox.options(),
    ServedPool::Crons.options(),
];

const ALL: [database_runtime::PoolOptions; ServedPool::COUNT + 2] = [
    ServedPool::Public.options(),
    ServedPool::Admin.options(),
    ServedPool::Outbox.options(),
    ServedPool::Crons.options(),
    MCP,
    COMMAND,
];

const LEADER_LOCK_SESSIONS: u16 = 1;

const SESSIONS_OUTSIDE_POOLS: u16 = database::listen::Channel::COUNT + LEADER_LOCK_SESSIONS;

pub(crate) const PODS_MAX_DEFAULT: std::num::NonZeroU16 = std::num::NonZeroU16::MIN;

pub(crate) const PUBLIC_MIN: u16 = 1;

pub(crate) const ADMIN_MIN: u16 = 1;

pub(crate) const OUTBOX_MIN: u16 = serialmint::outbox::SLOTS_MAX * 2;

const SETTLEMENT_SUBSCRIBER_CONNECTIONS: usize = 1;

const CRONS_MIN_USIZE: usize = serialmint::crons::CRONS.len()
    + serialmint::cron::CONNECTIONS_EXTRA
    + SETTLEMENT_SUBSCRIBER_CONNECTIONS;

#[expect(clippy::as_conversions, reason = "u16 widens to usize, and `From` isn't const")]
const _: () = {
    assert!(CRONS_MIN_USIZE >= 1);
    assert!(CRONS_MIN_USIZE <= database_runtime::CONNECTIONS_MAX as usize);
};

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "CRONS_MIN_USIZE is asserted <= CONNECTIONS_MAX above, and `TryFrom` isn't const"
)]
pub(crate) const CRONS_MIN: u16 = CRONS_MIN_USIZE as u16;

pub(crate) const PUBLIC_DEFAULT: PoolSize<PUBLIC_MIN> = PoolSize::new(PUBLIC.connections_max());

pub(crate) const ADMIN_DEFAULT: PoolSize<ADMIN_MIN> = PoolSize::new(ADMIN.connections_max());

pub(crate) const OUTBOX_DEFAULT: PoolSize<OUTBOX_MIN> = PoolSize::new(OUTBOX.connections_max());

pub(crate) const CRONS_DEFAULT: PoolSize<CRONS_MIN> = PoolSize::new(CRONS.connections_max());

const SERVER_CONNECTIONS_MAX: u16 = 97;

const fn connections_total(pools: &[database_runtime::PoolOptions]) -> Option<u16> {
    let mut total: u16 = 0;
    let mut index = 0;
    while index < pools.len() {
        let Some(sum) = total.checked_add(pools[index].connections_max().get()) else {
            return None;
        };
        total = sum;
        index += 1;
    }
    Some(total)
}

const fn all_names_distinct(pools: &[database_runtime::PoolOptions]) -> bool {
    let mut right = 1;
    while right < pools.len() {
        let mut left = 0;
        while left < right {
            if pools[left].name().same(pools[right].name()) {
                return false;
            }
            left += 1;
        }
        right += 1;
    }
    true
}

const fn all_checkouts_under(
    pools: &[database_runtime::PoolOptions],
    limit: std::time::Duration,
) -> bool {
    let mut index = 0;
    while index < pools.len() {
        if pools[index].checkout_max().as_nanos() >= limit.as_nanos() {
            return false;
        }
        index += 1;
    }
    true
}

const TWO_PODS_CONNECTIONS: u16 = {
    let pooled = connections_total(&SERVED);
    assert!(pooled.is_some(), "the pools' connections overflow a u16");
    let pooled = match pooled {
        Some(total) => total,
        None => 0,
    };
    (pooled + SESSIONS_OUTSIDE_POOLS) * 2 + COMMAND.connections_max().get()
};

const _: () = assert!(TWO_PODS_CONNECTIONS <= SERVER_CONNECTIONS_MAX);

const _: () = assert!(all_names_distinct(&ALL));

const _: () = assert!(all_checkouts_under(&ALL, crate::shutdown::WAIT_MIN));

const _: () = assert!(OUTBOX_MIN <= OUTBOX.connections_max().get());

const _: () = assert!(CRONS_MIN <= CRONS.connections_max().get());

#[expect(clippy::as_conversions, reason = "u16 widens to u32, and `From` isn't const")]
const _: () = {
    assert!(ServedPool::COUNT == 4);
    let max_pool = database_runtime::CONNECTIONS_MAX as u32;
    let Some(pooled) = max_pool.checked_mul(4) else {
        unreachable!();
    };
    let Some(with_mcp) = pooled.checked_add(MCP.connections_max().get() as u32) else {
        unreachable!();
    };
    let Some(per_pod) = with_mcp.checked_add(SESSIONS_OUTSIDE_POOLS as u32) else {
        unreachable!();
    };
    let Some(all_pods) = per_pod.checked_mul(u16::MAX as u32) else {
        unreachable!();
    };
    assert!(all_pods.checked_add(COMMAND.connections_max().get() as u32).is_some());
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PoolSizeError {
    BelowMin { min: u16 },
    AboveMax,
}

impl std::fmt::Display for PoolSizeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BelowMin { min } => write!(formatter, "at least {min}"),
            Self::AboveMax => write!(formatter, "at most {}", database_runtime::CONNECTIONS_MAX),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PoolSize<const MIN: u16>(std::num::NonZeroU16);

impl<const MIN: u16> PoolSize<MIN> {
    pub(crate) const fn new(value: std::num::NonZeroU16) -> Self {
        const {
            assert!(MIN >= 1, "a pool needs at least one connection");
            assert!(
                MIN <= database_runtime::CONNECTIONS_MAX,
                "a pool's minimum exceeds CONNECTIONS_MAX",
            );
        }
        assert!(value.get() >= MIN, "pool size below minimum");
        assert!(
            value.get() <= database_runtime::CONNECTIONS_MAX,
            "pool size exceeds CONNECTIONS_MAX",
        );
        Self(value)
    }

    pub(crate) const fn try_new(value: std::num::NonZeroU16) -> Result<Self, PoolSizeError> {
        const {
            assert!(MIN >= 1, "a pool needs at least one connection");
            assert!(
                MIN <= database_runtime::CONNECTIONS_MAX,
                "a pool's minimum exceeds CONNECTIONS_MAX",
            );
        }
        if value.get() < MIN {
            return Err(PoolSizeError::BelowMin { min: MIN });
        }
        if value.get() > database_runtime::CONNECTIONS_MAX {
            return Err(PoolSizeError::AboveMax);
        }
        Ok(Self(value))
    }

    pub(crate) const fn get(self) -> std::num::NonZeroU16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum McpPool {
    #[default]
    Unset,
    Opened,
}

impl McpPool {
    fn connections(self) -> u32 {
        match self {
            Self::Unset => 0,
            Self::Opened => u32::from(MCP.connections_max().get()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PoolSizes {
    pub(crate) pods_max: std::num::NonZeroU16,
    pub(crate) public: PoolSize<PUBLIC_MIN>,
    pub(crate) admin: PoolSize<ADMIN_MIN>,
    pub(crate) outbox: PoolSize<OUTBOX_MIN>,
    pub(crate) crons: PoolSize<CRONS_MIN>,
    pub(crate) mcp: McpPool,
}

impl Default for PoolSizes {
    fn default() -> Self {
        Self {
            pods_max: PODS_MAX_DEFAULT,
            public: PUBLIC_DEFAULT,
            admin: ADMIN_DEFAULT,
            outbox: OUTBOX_DEFAULT,
            crons: CRONS_DEFAULT,
            mcp: McpPool::default(),
        }
    }
}

impl PoolSizes {
    pub(crate) fn connections_required(&self) -> u32 {
        let pooled = u32::from(self.public.get().get())
            + u32::from(self.admin.get().get())
            + u32::from(self.outbox.get().get())
            + u32::from(self.crons.get().get())
            + self.mcp.connections();
        let per_pod = pooled + u32::from(SESSIONS_OUTSIDE_POOLS);
        per_pod * u32::from(self.pods_max.get()) + u32::from(COMMAND.connections_max().get())
    }

    fn public_options(&self) -> database_runtime::PoolOptions {
        database_runtime::PoolOptions::new(
            PUBLIC.name().get(),
            self.public.get(),
            PUBLIC.wait_max(),
        )
    }

    fn admin_options(&self) -> database_runtime::PoolOptions {
        database_runtime::PoolOptions::new(ADMIN.name().get(), self.admin.get(), ADMIN.wait_max())
    }

    fn outbox_options(&self) -> database_runtime::PoolOptions {
        database_runtime::PoolOptions::new(
            OUTBOX.name().get(),
            self.outbox.get(),
            OUTBOX.wait_max(),
        )
    }

    fn crons_options(&self) -> database_runtime::PoolOptions {
        database_runtime::PoolOptions::new(CRONS.name().get(), self.crons.get(), CRONS.wait_max())
    }
}

pub(crate) const CAPACITY_WAIT_MAX: std::time::Duration = PUBLIC.wait_max().get();

pub(crate) struct Databases {
    pub(crate) public: database_runtime::Database,
    pub(crate) admin: database_runtime::Database,
    pub(crate) outbox: database_runtime::Database,
    pub(crate) crons: database_runtime::Database,
    pub(crate) mcp: Option<database_runtime::Database>,
    pub(crate) sessions: database_runtime::Sessions,
    closers: [database_runtime::Closer; ServedPool::COUNT + 1],
    close_mcp: Option<database_runtime::Closer>,
}

impl Databases {
    pub(crate) fn build(url: &database_runtime::Url, sizes: &PoolSizes) -> Self {
        let (public, close_public) = database_runtime::Database::build(url, sizes.public_options());
        let (admin, close_admin) = database_runtime::Database::build(url, sizes.admin_options());
        let (outbox, close_outbox) = database_runtime::Database::build(url, sizes.outbox_options());
        let (crons, close_crons) = database_runtime::Database::build(url, sizes.crons_options());
        let (mcp, close_mcp) = match sizes.mcp {
            McpPool::Unset => (None, None),
            McpPool::Opened => {
                let (mcp, close_mcp) = database_runtime::Database::build(url, MCP);
                (Some(mcp), Some(close_mcp))
            },
        };
        let (sessions, close_sessions) = database_runtime::Sessions::new(url);
        Self {
            public,
            admin,
            outbox,
            crons,
            mcp,
            sessions,
            closers: [close_public, close_admin, close_outbox, close_crons, close_sessions],
            close_mcp,
        }
    }

    pub(crate) fn close(self) {
        let Self {
            public: _,
            admin: _,
            outbox: _,
            crons: _,
            mcp: _,
            sessions: _,
            closers,
            close_mcp,
        } = self;
        for closer in closers.into_iter().chain(close_mcp) {
            closer.close();
        }
    }
}

#[cfg(test)]
mod tests {
    fn pool(name: &'static str, size: u16, wait_seconds: u64) -> database_runtime::PoolOptions {
        let size = std::num::NonZeroU16::new(size).unwrap();
        let wait =
            database::WaitTimeout::new(std::time::Duration::from_secs(wait_seconds)).unwrap();
        database_runtime::PoolOptions::new(name, size, wait)
    }

    #[test]
    fn connections_total_sums_every_pool_size() {
        assert_eq!(crate::databases::connections_total(&[]), Some(0));
        assert_eq!(crate::databases::connections_total(&[pool("a", 3, 1)]), Some(3));
        assert_eq!(
            crate::databases::connections_total(&[
                pool("a", 3, 1),
                pool("b", 7, 1),
                pool("c", 2, 1)
            ]),
            Some(12)
        );
        assert_eq!(crate::databases::connections_total(&crate::databases::SERVED), Some(45));
        let overflow = [pool("a", database_runtime::CONNECTIONS_MAX, 1); 65];
        assert_eq!(crate::databases::connections_total(&overflow), None);
        assert_eq!(crate::databases::TWO_PODS_CONNECTIONS, 97);
        assert_eq!(crate::databases::PoolSizes::default().connections_required(), 49);
        let two_pods = crate::databases::PoolSizes {
            pods_max: std::num::NonZeroU16::new(2).unwrap(),
            ..crate::databases::PoolSizes::default()
        };
        assert_eq!(two_pods.connections_required(), 97);
        let with_mcp =
            |sizes| crate::databases::PoolSizes { mcp: crate::databases::McpPool::Opened, ..sizes };
        assert_eq!(with_mcp(two_pods).connections_required(), 101);
        let one_pod = with_mcp(crate::databases::PoolSizes::default());
        assert_eq!(one_pod.connections_required(), 51);
        let minimal = crate::databases::PoolSizes {
            pods_max: std::num::NonZeroU16::MIN,
            public: crate::databases::PoolSize::new(std::num::NonZeroU16::MIN),
            admin: crate::databases::PoolSize::new(std::num::NonZeroU16::MIN),
            outbox: crate::databases::PoolSize::new(
                std::num::NonZeroU16::new(crate::databases::OUTBOX_MIN).unwrap(),
            ),
            crons: crate::databases::PoolSize::new(
                std::num::NonZeroU16::new(crate::databases::CRONS_MIN).unwrap(),
            ),
            mcp: crate::databases::McpPool::Unset,
        };
        assert_eq!(minimal.connections_required(), 40);
        assert_eq!(
            crate::databases::PoolSize::<{ crate::databases::OUTBOX_MIN }>::try_new(
                std::num::NonZeroU16::new(crate::databases::OUTBOX_MIN - 1).unwrap(),
            ),
            Err(crate::databases::PoolSizeError::BelowMin { min: crate::databases::OUTBOX_MIN })
        );
        assert_eq!(
            crate::databases::PoolSize::<{ crate::databases::OUTBOX_MIN }>::try_new(
                std::num::NonZeroU16::new(crate::databases::OUTBOX_MIN).unwrap(),
            )
            .unwrap()
            .get()
            .get(),
            crate::databases::OUTBOX_MIN
        );
        assert_eq!(
            crate::databases::PoolSize::<{ crate::databases::PUBLIC_MIN }>::try_new(
                std::num::NonZeroU16::new(database_runtime::CONNECTIONS_MAX).unwrap(),
            )
            .unwrap()
            .get()
            .get(),
            database_runtime::CONNECTIONS_MAX
        );
        assert_eq!(
            crate::databases::PoolSize::<{ crate::databases::PUBLIC_MIN }>::try_new(
                std::num::NonZeroU16::new(database_runtime::CONNECTIONS_MAX + 1).unwrap(),
            ),
            Err(crate::databases::PoolSizeError::AboveMax)
        );
    }

    #[test]
    fn all_names_distinct_refuses_any_repeated_pool_name() {
        assert!(crate::databases::all_names_distinct(&[]));
        assert!(crate::databases::all_names_distinct(&[pool("a", 1, 1)]));
        assert!(crate::databases::all_names_distinct(&[
            pool("a", 1, 1),
            pool("b", 1, 1),
            pool("c", 1, 1),
        ]));
        assert!(!crate::databases::all_names_distinct(&[pool("a", 1, 1), pool("a", 2, 1)]));
        assert!(!crate::databases::all_names_distinct(&[
            pool("a", 1, 1),
            pool("b", 1, 1),
            pool("a", 1, 1),
        ]));
        assert!(!crate::databases::all_names_distinct(&[
            pool("a", 1, 1),
            pool("b", 1, 1),
            pool("b", 1, 1),
        ]));
    }

    #[test]
    fn all_checkouts_under_refuses_a_checkout_at_or_past_the_limit() {
        let limit = std::time::Duration::from_secs(15);
        assert!(crate::databases::all_checkouts_under(&[], limit));
        assert!(crate::databases::all_checkouts_under(&[pool("a", 1, 4)], limit));
        assert!(!crate::databases::all_checkouts_under(&[pool("a", 1, 5)], limit));
        assert!(!crate::databases::all_checkouts_under(&[pool("a", 1, 4), pool("b", 1, 5)], limit));
        assert!(!crate::databases::all_checkouts_under(&[pool("a", 1, 6), pool("b", 1, 4)], limit));
        assert!(crate::databases::all_checkouts_under(&[pool("a", 1, 4), pool("b", 1, 4)], limit));
    }

    #[tokio::test]
    async fn check_postgres_uses_the_supplied_migration_state_for_missing_tables() {
        let test_database = database::testing::empty_test_database().await;
        let (sessions, closer) = database_runtime::Sessions::new(test_database.database_url());
        let sizes = crate::databases::PoolSizes::default();
        let pending = crate::readiness::check_postgres(&sessions, &sizes).await;
        assert_eq!(pending.status, crate::readiness::CheckStatus::Warn, "{pending:?}");

        let current = crate::readiness::check_postgres_with_migrations(
            &sessions,
            &sizes,
            Some(&crate::readiness::MigrationState::Current),
        )
        .await;
        closer.close();
        assert_eq!(current.status, crate::readiness::CheckStatus::Fail, "{current:?}");
        assert!(
            current.detail.contains("required tables missing despite current migrations"),
            "{current:?}",
        );
    }

    #[tokio::test]
    async fn check_postgres_passes_when_the_database_fits_and_refuses_when_it_doesnt() {
        let test_database = database::testing::test_database().await;
        let (sessions, closer) = database_runtime::Sessions::new(test_database.database_url());
        let default_sizes = crate::databases::PoolSizes::default();
        let fits = crate::readiness::check_postgres(&sessions, &default_sizes).await;
        assert_eq!(fits.status, crate::readiness::CheckStatus::Pass, "{fits:?}");

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client
            .batch_execute(
                "DO $$ BEGIN
                   EXECUTE format('ALTER DATABASE %I CONNECTION LIMIT 10', current_database());
                 END $$",
            )
            .await
            .unwrap();
        let refused = crate::readiness::check_postgres(&sessions, &default_sizes).await;
        assert_eq!(refused.status, crate::readiness::CheckStatus::Fail, "{refused:?}");
        let error = refused.detail;
        assert!(error.contains("10 connections"), "{error}");
        assert!(error.contains(&default_sizes.connections_required().to_string()), "{error}");
        assert!(error.contains("1 pod and a command"), "{error}");

        let minimal = crate::databases::PoolSizes {
            pods_max: std::num::NonZeroU16::MIN,
            public: crate::databases::PoolSize::new(std::num::NonZeroU16::MIN),
            admin: crate::databases::PoolSize::new(std::num::NonZeroU16::MIN),
            outbox: crate::databases::PoolSize::new(
                std::num::NonZeroU16::new(crate::databases::OUTBOX_MIN).unwrap(),
            ),
            crons: crate::databases::PoolSize::new(
                std::num::NonZeroU16::new(crate::databases::CRONS_MIN).unwrap(),
            ),
            mcp: crate::databases::McpPool::Unset,
        };
        client
            .batch_execute(
                "DO $$ BEGIN
                   EXECUTE format('ALTER DATABASE %I CONNECTION LIMIT 40', current_database());
                 END $$",
            )
            .await
            .unwrap();
        let fits = crate::readiness::check_postgres(&sessions, &minimal).await;
        assert_eq!(fits.status, crate::readiness::CheckStatus::Pass, "{fits:?}");
        let refused = crate::readiness::check_postgres(&sessions, &default_sizes).await;
        assert_eq!(refused.status, crate::readiness::CheckStatus::Fail, "{refused:?}");
        let error = refused.detail;
        assert!(error.contains("40 connections"), "{error}");

        client
            .batch_execute(&format!(
                "DO $$ BEGIN
                   EXECUTE format('ALTER DATABASE %I CONNECTION LIMIT {}', current_database());
                 END $$",
                default_sizes.connections_required(),
            ))
            .await
            .unwrap();
        let fits = crate::readiness::check_postgres(&sessions, &default_sizes).await;
        assert_eq!(fits.status, crate::readiness::CheckStatus::Pass, "{fits:?}");
        closer.close();
    }

    #[tokio::test]
    async fn check_postgres_gives_up_when_a_server_never_answers() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url: database_runtime::Url =
            format!("postgres://postgres@127.0.0.1:{port}/serialmint").parse().unwrap();
        let (sessions, closer) = database_runtime::Sessions::new(&url);
        let began = tokio::time::Instant::now();

        let refused =
            crate::readiness::check_postgres(&sessions, &crate::databases::PoolSizes::default())
                .await;
        let took = began.elapsed();

        let expected = format!(
            "the database readiness probe: no answer within {:?}",
            crate::databases::CAPACITY_WAIT_MAX
        );
        assert_eq!(refused.status, crate::readiness::CheckStatus::Fail, "{refused:?}");
        assert_eq!(refused.detail, expected);
        assert!(
            took < crate::databases::CAPACITY_WAIT_MAX + std::time::Duration::from_secs(2),
            "{took:?}"
        );
        closer.close();
        drop(listener);
    }

    const KEEP_ALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
    const KEEP_ALIVE_TICKS_MAX: usize = 8;

    async fn hold_until_released(
        connection: &mut database::ReadConnection<'_>,
        held: &tokio::sync::Barrier,
        gate: &tokio::sync::RwLock<()>,
    ) -> Result<(), database::Error> {
        held.wait().await;
        let start = tokio::time::Instant::now() + KEEP_ALIVE_INTERVAL;
        let mut keep_alive = tokio::time::interval_at(start, KEEP_ALIVE_INTERVAL);
        keep_alive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        for _ in 0..KEEP_ALIVE_TICKS_MAX {
            tokio::select! {
                biased;
                guard = gate.read() => {
                    drop(guard);
                    return Ok(());
                },
                _ = keep_alive.tick() => {
                    let _ = database::queries::lightning_cursor::read_node(connection).await?;
                },
            }
        }
        unreachable!("gate was not released within {KEEP_ALIVE_TICKS_MAX} keep-alive ticks")
    }

    #[tokio::test]
    async fn a_full_public_pool_leaves_the_admin_the_outbox_and_the_crons_their_own() {
        let test_database = database::testing::test_database().await;
        let sizes = crate::databases::PoolSizes::default();
        let databases = crate::databases::Databases::build(test_database.database_url(), &sizes);
        let holders = usize::from(crate::databases::PUBLIC.connections_max().get());
        let held = std::sync::Arc::new(tokio::sync::Barrier::new(holders + 1));
        let gate = std::sync::Arc::new(tokio::sync::RwLock::new(()));
        let closed = std::sync::Arc::clone(&gate).write_owned().await;
        let mut holding = tokio::task::JoinSet::new();
        let one = database::Budget::of(1);
        for _ in 0..holders {
            let (public, held, gate) = (databases.public.clone(), held.clone(), gate.clone());
            holding.spawn(async move {
                database::within(
                    one,
                    public.read(async move |connection| {
                        hold_until_released(connection, &held, &gate).await
                    }),
                )
                .await
            });
        }
        held.wait().await;

        let began = tokio::time::Instant::now();
        let admin =
            database::within(one, databases.admin.write(async |connection| Ok(connection.now())))
                .await;
        let admin_took = began.elapsed();
        let rooms: Vec<_> = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS)
            .unwrap()
            .addresses()
            .into_iter()
            .map(|address| database::queries::outbox::AddressRoom {
                address,
                room: database::queries::outbox::Room::Open(
                    database::queries::outbox::OpenRoom::Concurrent(std::num::NonZeroU16::MIN),
                ),
            })
            .collect();
        let rooms = database::queries::outbox::Rooms::new(rooms).unwrap();
        let began = tokio::time::Instant::now();
        let claimed = database::within(
            one,
            databases.outbox.write(async |connection| {
                database::queries::outbox::claim(connection, &rooms).await
            }),
        )
        .await;
        let outbox_took = began.elapsed();
        let cron = &serialmint::crons::CRONS[0];
        let (key, interval, timeout, default_enabled) =
            (cron.key(), cron.interval(), cron.timeout(), cron.default_enabled());
        let began = tokio::time::Instant::now();
        let slot = database::within(
            one,
            databases.crons.write(async move |connection| {
                database::queries::cron_runs::claim(
                    connection,
                    key,
                    interval,
                    timeout,
                    default_enabled,
                )
                .await
            }),
        )
        .await;
        let crons_took = began.elapsed();
        let public =
            database::within(one, databases.public.read(async |connection| Ok(connection.now())))
                .await;
        drop(closed);
        for _ in 0..holders {
            let outcome = holding.join_next().await.unwrap().unwrap();
            outcome.unwrap();
        }
        assert!(holding.join_next().await.is_none());

        admin.unwrap();
        assert!(admin_took < crate::databases::ADMIN.wait_max().get(), "{admin_took:?}");
        claimed.unwrap();
        assert!(outbox_took < crate::databases::OUTBOX.wait_max().get(), "{outbox_took:?}");
        slot.unwrap();
        assert!(crons_took < crate::databases::CRONS.wait_max().get(), "{crons_took:?}");
        assert!(
            matches!(
                public,
                Err(database::Error::Pool(database::PoolError::Timeout(
                    deadpool::managed::TimeoutType::Wait
                )))
            ),
            "{public:?}"
        );
        databases.close();
    }

    #[tokio::test]
    async fn a_full_mcp_pool_leaves_every_other_pool_its_own() {
        let test_database = database::testing::test_database().await;
        let sizes = crate::databases::PoolSizes {
            mcp: crate::databases::McpPool::Opened,
            ..crate::databases::PoolSizes::default()
        };
        let databases = crate::databases::Databases::build(test_database.database_url(), &sizes);
        let mcp = databases.mcp.clone().unwrap();
        let holders = usize::from(crate::databases::MCP.connections_max().get());
        let held = std::sync::Arc::new(tokio::sync::Barrier::new(holders + 1));
        let gate = std::sync::Arc::new(tokio::sync::RwLock::new(()));
        let closed = std::sync::Arc::clone(&gate).write_owned().await;
        let mut holding = tokio::task::JoinSet::new();
        let one = database::Budget::of(1);
        for _ in 0..holders {
            let (mcp, held, gate) = (mcp.clone(), held.clone(), gate.clone());
            holding.spawn(async move {
                database::within(
                    one,
                    mcp.read(async move |connection| {
                        hold_until_released(connection, &held, &gate).await
                    }),
                )
                .await
            });
        }
        held.wait().await;

        for (pool, options) in [
            (&databases.public, crate::databases::PUBLIC),
            (&databases.admin, crate::databases::ADMIN),
            (&databases.outbox, crate::databases::OUTBOX),
            (&databases.crons, crate::databases::CRONS),
        ] {
            let began = tokio::time::Instant::now();
            let read =
                database::within(one, pool.read(async |connection| Ok(connection.now()))).await;
            let took = began.elapsed();
            read.unwrap();
            assert!(took < options.wait_max().get(), "{}: {took:?}", options.name().get());
        }
        let refused =
            database::within(one, mcp.read(async |connection| Ok(connection.now()))).await;
        drop(closed);
        while let Some(ended) = holding.join_next().await {
            let outcome = ended.unwrap();
            outcome.unwrap();
        }
        assert!(
            matches!(
                refused,
                Err(database::Error::Pool(database::PoolError::Timeout(
                    deadpool::managed::TimeoutType::Wait
                )))
            ),
            "{refused:?}"
        );
        databases.close();
    }
}
