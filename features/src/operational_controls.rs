pub const NOTIFY_PAYLOAD: &str = "operational-controls";

pub const REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

const _: () = assert!(!REFRESH_INTERVAL.is_zero());
const _: () =
    assert!(database::queries::operational_controls::MOTD_BYTES_MAX == crate::info::MOTD_BYTES_MAX);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub mint_disabled: bool,
    pub melt_disabled: bool,
    pub motd: Option<crate::info::Motd>,
}

impl Snapshot {
    fn from_state(state: database::queries::operational_controls::State) -> Self {
        let motd = state.motd.map(|stored| {
            stored.as_str().parse::<crate::info::Motd>().unwrap_or_else(|error| {
                unreachable!("database Motd enforces identical rules to info::Motd: {error}")
            })
        });
        Self { mint_disabled: state.mint_disabled, melt_disabled: state.melt_disabled, motd }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionedSnapshot {
    pub state_version: u64,
    pub snapshot: Snapshot,
}

impl VersionedSnapshot {
    fn from_database(versioned: database::queries::operational_controls::VersionedState) -> Self {
        Self {
            state_version: versioned.state_version,
            snapshot: Snapshot::from_state(versioned.state),
        }
    }
}

#[derive(Clone)]
pub struct ControlsCache(std::sync::Arc<tokio::sync::watch::Sender<VersionedSnapshot>>);

impl Default for ControlsCache {
    fn default() -> Self {
        Self::new(VersionedSnapshot::default())
    }
}

impl ControlsCache {
    #[must_use]
    pub fn new(initial: VersionedSnapshot) -> Self {
        let (sender, _receiver) = tokio::sync::watch::channel(initial);
        Self(std::sync::Arc::new(sender))
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.0.borrow().snapshot.clone()
    }

    #[must_use]
    pub fn state_version(&self) -> u64 {
        self.0.borrow().state_version
    }

    pub fn update(&self, next: VersionedSnapshot) {
        self.0.send_if_modified(|current| {
            if next.state_version < current.state_version {
                return false;
            }
            if next.state_version == current.state_version && next.snapshot == current.snapshot {
                return false;
            }
            *current = next;
            true
        });
    }
}

pub async fn load(database: &database::Pool) -> Result<VersionedSnapshot, database::Error> {
    let versioned = database
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await?;
    Ok(VersionedSnapshot::from_database(versioned))
}

pub async fn refresh(
    database: &database::Pool,
    cache: &ControlsCache,
) -> Result<(), database::Error> {
    let versioned = load(database).await?;
    cache.update(versioned);
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastChange {
    pub at: time::OffsetDateTime,
    pub by_public_id: database::types::Uuidv7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    pub snapshot: Snapshot,
    pub last_change: Option<LastChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum GetOutcome {
    Reported(Reported),
    Refused(crate::admin_permissions::PermissionRefused),
}

pub async fn get(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
) -> Result<GetOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::GET_CONTROLS;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(GetOutcome::Refused(refused));
            }
            let controls = database::queries::operational_controls::get(connection).await?;
            let reported = match controls {
                database::queries::operational_controls::Controls::NeverChanged => {
                    Reported { snapshot: Snapshot::default(), last_change: None }
                },
                database::queries::operational_controls::Controls::Changed(change) => Reported {
                    snapshot: Snapshot::from_state(change.state),
                    last_change: Some(LastChange {
                        at: change.at,
                        by_public_id: change.by_public_id,
                    }),
                },
            };
            Ok(GetOutcome::Reported(reported))
        })
        .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MotdUpdate {
    Keep,
    Clear,
    Set(crate::info::Motd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyUpdate;

impl std::fmt::Display for EmptyUpdate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("at least one operational control change is required")
    }
}

impl std::error::Error for EmptyUpdate {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    mint_disabled: Option<bool>,
    melt_disabled: Option<bool>,
    motd: MotdUpdate,
}

impl Update {
    pub fn new(
        mint_disabled: Option<bool>,
        melt_disabled: Option<bool>,
        motd: MotdUpdate,
    ) -> Result<Self, EmptyUpdate> {
        if mint_disabled.is_none() && melt_disabled.is_none() && matches!(motd, MotdUpdate::Keep) {
            return Err(EmptyUpdate);
        }
        let update = Self { mint_disabled, melt_disabled, motd };
        assert!(
            update.mint_disabled.is_some()
                || update.melt_disabled.is_some()
                || !matches!(update.motd, MotdUpdate::Keep)
        );
        Ok(update)
    }

    #[must_use]
    pub const fn mint_disabled(&self) -> Option<bool> {
        self.mint_disabled
    }

    #[must_use]
    pub const fn melt_disabled(&self) -> Option<bool> {
        self.melt_disabled
    }

    #[must_use]
    pub const fn motd(&self) -> &MotdUpdate {
        &self.motd
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum SetOutcome {
    Updated(VersionedSnapshot),
    Refused(crate::admin_permissions::PermissionRefused),
}

pub async fn set(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    update: Update,
) -> Result<SetOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::SET_CONTROLS;
            let admin =
                match crate::admin_permissions::permitted(connection, &digest, permission).await? {
                    std::ops::ControlFlow::Continue(admin) => admin,
                    std::ops::ControlFlow::Break(refused) => {
                        return Ok(SetOutcome::Refused(refused));
                    },
                };
            let motd = match &update.motd {
                MotdUpdate::Keep => database::queries::operational_controls::MotdPatch::Keep,
                MotdUpdate::Clear => database::queries::operational_controls::MotdPatch::Clear,
                MotdUpdate::Set(motd) => {
                    let stored = database::queries::operational_controls::Motd::new(
                        motd.as_str().to_owned(),
                    )
                    .unwrap_or_else(|error| {
                        unreachable!(
                            "info::Motd enforces identical rules to database Motd: {error}"
                        )
                    });
                    database::queries::operational_controls::MotdPatch::Set(stored)
                },
            };
            let patch = database::queries::operational_controls::Patch {
                mint_disabled: update.mint_disabled,
                melt_disabled: update.melt_disabled,
                motd,
            };
            let outcome =
                database::queries::operational_controls::update(connection, &patch, admin.id())
                    .await?;
            if outcome.is_changed() {
                database::listen::notify(
                    connection,
                    database::listen::Channel::Watch,
                    NOTIFY_PAYLOAD,
                )
                .await?;
            }
            let versioned = VersionedSnapshot::from_database(outcome.into_versioned());
            if let Some(expected) = update.mint_disabled {
                assert_eq!(versioned.snapshot.mint_disabled, expected);
            }
            if let Some(expected) = update.melt_disabled {
                assert_eq!(versioned.snapshot.melt_disabled, expected);
            }
            Ok(SetOutcome::Updated(versioned))
        })
        .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn controls_cache_updates_deduplicates_and_ignores_stale_versions() {
        let cache = super::ControlsCache::default();
        assert_eq!(cache.snapshot(), super::Snapshot::default());
        assert_eq!(cache.state_version(), 0);

        let v1 = super::VersionedSnapshot {
            state_version: 1,
            snapshot: super::Snapshot {
                mint_disabled: true,
                melt_disabled: false,
                motd: Some("Paused for maintenance".parse().unwrap()),
            },
        };
        cache.update(v1.clone());
        assert_eq!(cache.snapshot(), v1.snapshot);
        assert_eq!(cache.state_version(), 1);
        cache.update(v1.clone());
        assert_eq!(cache.snapshot(), v1.snapshot);

        let v2 = super::VersionedSnapshot {
            state_version: 2,
            snapshot: super::Snapshot { mint_disabled: false, melt_disabled: true, motd: None },
        };
        cache.update(v2.clone());
        assert_eq!(cache.snapshot(), v2.snapshot);
        assert_eq!(cache.state_version(), 2);

        cache.update(v1);
        assert_eq!(cache.snapshot(), v2.snapshot);
        assert_eq!(cache.state_version(), 2);

        let manual_same_version = super::VersionedSnapshot {
            state_version: 2,
            snapshot: super::Snapshot { mint_disabled: false, melt_disabled: false, motd: None },
        };
        cache.update(manual_same_version.clone());
        assert_eq!(cache.snapshot(), manual_same_version.snapshot);

        let v3_same_snapshot = super::VersionedSnapshot {
            state_version: 3,
            snapshot: manual_same_version.snapshot.clone(),
        };
        cache.update(v3_same_snapshot);
        assert_eq!(cache.state_version(), 3);
        assert_eq!(cache.snapshot(), manual_same_version.snapshot);

        cache.update(v2);
        assert_eq!(cache.state_version(), 3);
        assert_eq!(cache.snapshot(), manual_same_version.snapshot);
    }

    #[test]
    fn update_rejects_empty_and_accepts_single_field_changes() {
        assert_eq!(
            super::Update::new(None, None, super::MotdUpdate::Keep),
            Err(super::EmptyUpdate),
        );
        assert_eq!(
            super::EmptyUpdate.to_string(),
            "at least one operational control change is required",
        );
        let mint_only = super::Update::new(Some(true), None, super::MotdUpdate::Keep).unwrap();
        assert_eq!(mint_only.mint_disabled(), Some(true));
        assert_eq!(mint_only.melt_disabled(), None);
        assert_eq!(mint_only.motd(), &super::MotdUpdate::Keep);

        let melt_only = super::Update::new(None, Some(false), super::MotdUpdate::Keep).unwrap();
        assert_eq!(melt_only.mint_disabled(), None);
        assert_eq!(melt_only.melt_disabled(), Some(false));

        let clear_only = super::Update::new(None, None, super::MotdUpdate::Clear).unwrap();
        assert_eq!(clear_only.motd(), &super::MotdUpdate::Clear);

        let set_only =
            super::Update::new(None, None, super::MotdUpdate::Set("Maintenance".parse().unwrap()))
                .unwrap();
        assert_eq!(set_only.motd(), &super::MotdUpdate::Set("Maintenance".parse().unwrap()));
    }

    #[test]
    fn mint_and_melt_limits_reject_invalid_bounds() {
        const EXPECTED_AMOUNT_CAP: u64 = 214_748_364_800;

        assert_eq!(
            crate::mint::MintLimits::new(0, 100, std::time::Duration::from_secs(60)),
            Err(crate::mint::MintLimitsError::MinAmountZero),
        );
        assert_eq!(
            crate::mint::MintLimits::new(101, 100, std::time::Duration::from_secs(60)),
            Err(crate::mint::MintLimitsError::MinExceedsMax),
        );
        assert_eq!(
            crate::mint::MintLimits::new(
                1,
                EXPECTED_AMOUNT_CAP + 1,
                std::time::Duration::from_secs(60),
            ),
            Err(crate::mint::MintLimitsError::MaxAmountOverflow),
        );
        assert_eq!(
            crate::mint::MintLimits::new(1, 100, std::time::Duration::ZERO),
            Err(crate::mint::MintLimitsError::QuoteLifeOutOfRange),
        );
        assert_eq!(
            crate::mint::MintLimits::new(1, 100, std::time::Duration::from_secs(9)),
            Err(crate::mint::MintLimitsError::QuoteLifeOutOfRange),
        );
        assert_eq!(
            crate::mint::MintLimits::new(
                1,
                100,
                crate::mint::QUOTE_LIFE_MAX + std::time::Duration::from_secs(1),
            ),
            Err(crate::mint::MintLimitsError::QuoteLifeOutOfRange),
        );
        assert_eq!(crate::mint::QUOTE_LIFE_MAX.as_secs(), 2_592_000);
        assert_eq!(crate::melt::QUOTE_LIFE_MAX.as_secs(), 2_592_000);
        assert!(
            crate::mint::MintLimits::new(1, EXPECTED_AMOUNT_CAP, crate::mint::QUOTE_LIFE_MIN)
                .is_ok()
        );
        assert!(
            crate::mint::MintLimits::new(1, EXPECTED_AMOUNT_CAP, crate::mint::QUOTE_LIFE_MAX)
                .is_ok()
        );

        assert_eq!(
            crate::melt::MeltLimits::new(0, 100, std::time::Duration::from_secs(60), 2, 100),
            Err(crate::melt::MeltLimitsError::MinAmountZero),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(101, 100, std::time::Duration::from_secs(60), 2, 100),
            Err(crate::melt::MeltLimitsError::MinExceedsMax),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                EXPECTED_AMOUNT_CAP + 1,
                std::time::Duration::from_secs(60),
                2,
                100,
            ),
            Err(crate::melt::MeltLimitsError::MaxAmountOverflow),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(1, 100, std::time::Duration::from_millis(999), 2, 100),
            Err(crate::melt::MeltLimitsError::QuoteLifeOutOfRange),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                100,
                crate::melt::QUOTE_LIFE_MAX + std::time::Duration::from_secs(1),
                2,
                100,
            ),
            Err(crate::melt::MeltLimitsError::QuoteLifeOutOfRange),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(1, 100, std::time::Duration::from_secs(60), 2, 0),
            Err(crate::melt::MeltLimitsError::FeeReserveDivisorZero),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                EXPECTED_AMOUNT_CAP,
                std::time::Duration::from_secs(60),
                2,
                100,
            ),
            Err(crate::melt::MeltLimitsError::FeeReserveOverflow),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                100,
                std::time::Duration::from_secs(60),
                EXPECTED_AMOUNT_CAP,
                100,
            ),
            Err(crate::melt::MeltLimitsError::FeeReserveOverflow),
        );
        assert!(
            crate::melt::MeltLimits::new(
                1,
                100,
                crate::melt::QUOTE_LIFE_MIN,
                EXPECTED_AMOUNT_CAP - 100,
                100,
            )
            .is_ok()
        );
        let custom_mint =
            crate::mint::MintLimits::new(10, 500, std::time::Duration::from_secs(90)).unwrap();
        assert_eq!(custom_mint.min_amount(), 10);
        assert_eq!(custom_mint.max_amount(), 500);
        assert_eq!(custom_mint.quote_life(), std::time::Duration::from_secs(90));

        let custom =
            crate::melt::MeltLimits::new(10, 500, std::time::Duration::from_secs(60), 5, 50)
                .unwrap();
        assert_eq!(custom.min_amount(), 10);
        assert_eq!(custom.max_amount(), 500);
        assert_eq!(custom.min_milli_satoshis(), 10_000);
        assert_eq!(custom.max_milli_satoshis(), 500_000);
        assert_eq!(custom.quote_life(), std::time::Duration::from_secs(60));
        assert_eq!(custom.fee_reserve_min(), 5);
        assert_eq!(custom.fee_reserve_percent_divisor().get(), 50);
        assert_eq!(custom.fee_reserve(100), 5);
        assert_eq!(custom.fee_reserve(500), 10);

        let zero_min =
            crate::melt::MeltLimits::new(1, 500, std::time::Duration::from_secs(60), 0, 50)
                .unwrap();
        assert_eq!(zero_min.fee_reserve_min(), 0);
        assert_eq!(zero_min.fee_reserve(0), 0);
        assert_eq!(zero_min.fee_reserve(1), 1);
        assert_eq!(zero_min.fee_reserve(50), 1);
        assert_eq!(zero_min.fee_reserve(51), 2);
    }

    #[tokio::test]
    async fn load_and_refresh_sync_cache_from_database() {
        use seal::Seal as _;

        let test_database = database::testing::test_database().await;
        let now = time::OffsetDateTime::from_unix_timestamp(1_762_600_000).unwrap();
        let pool = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            std::sync::Arc::new(move || now),
        )
        .unwrap();

        let sealed = seal::testing::cipher().seal("controls-test@example.com").unwrap();
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let hash = hasher.slot().unwrap().hash(&password::Password::generate().unwrap()).unwrap();
        let tag = database::queries::admin_users::EmailBlindIndex::generate(
            &blind_index::testing::indexes(),
            "controls-test@example.com",
        );
        let host = database::queries::admin_users::Host::try_from("test-host".to_owned()).unwrap();
        let admin = pool
            .write(async move |connection| {
                database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host)
                    .await
            })
            .await
            .unwrap();

        let state = database::queries::operational_controls::State {
            mint_disabled: true,
            melt_disabled: true,
            motd: Some("Scheduled maintenance".parse().unwrap()),
        };
        let wrote = pool
            .write(async move |connection| {
                database::queries::operational_controls::set(connection, &state, admin.id).await
            })
            .await
            .unwrap();
        assert!(wrote.is_changed());

        let expected = super::VersionedSnapshot {
            state_version: 1,
            snapshot: super::Snapshot {
                mint_disabled: true,
                melt_disabled: true,
                motd: Some("Scheduled maintenance".parse().unwrap()),
            },
        };
        assert_eq!(super::load(&pool).await.unwrap(), expected);

        let cache = super::ControlsCache::default();
        assert_eq!(cache.snapshot(), super::Snapshot::default());
        super::refresh(&pool, &cache).await.unwrap();
        assert_eq!(cache.snapshot(), expected.snapshot);
        assert_eq!(cache.state_version(), 1);
    }
}
