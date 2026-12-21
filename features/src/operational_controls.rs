pub const NOTIFY_PAYLOAD: &str = "operational-controls";

pub const REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

const _: () = assert!(!REFRESH_INTERVAL.is_zero());

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub mint_disabled: bool,
    pub melt_disabled: bool,
    pub motd: Option<crate::info::Motd>,
}

impl Snapshot {
    fn from_state(state: database::queries::operational_controls::State) -> Self {
        let motd = state.motd.and_then(|raw| match raw.parse::<crate::info::Motd>() {
            Ok(parsed) => Some(parsed),
            Err(error) => {
                tracing::warn!(%error, "stored operational controls motd is invalid");
                None
            },
        });
        Self { mint_disabled: state.mint_disabled, melt_disabled: state.melt_disabled, motd }
    }
}

#[derive(Clone)]
pub struct ControlsCache(std::sync::Arc<tokio::sync::watch::Sender<Snapshot>>);

impl Default for ControlsCache {
    fn default() -> Self {
        Self::new(Snapshot::default())
    }
}

impl ControlsCache {
    #[must_use]
    pub fn new(initial: Snapshot) -> Self {
        let (sender, _receiver) = tokio::sync::watch::channel(initial);
        Self(std::sync::Arc::new(sender))
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.0.borrow().clone()
    }

    pub fn update(&self, snapshot: Snapshot) {
        if self.0.send_if_modified(|current| {
            if *current == snapshot {
                false
            } else {
                *current = snapshot;
                true
            }
        }) {}
    }
}

pub async fn load(database: &database::Pool) -> Result<Snapshot, database::Error> {
    let state = database
        .read(async move |connection| {
            database::queries::operational_controls::current(connection).await
        })
        .await?;
    Ok(Snapshot::from_state(state))
}

pub async fn refresh(
    database: &database::Pool,
    cache: &ControlsCache,
) -> Result<(), database::Error> {
    let snapshot = load(database).await?;
    cache.update(snapshot);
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
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl From<crate::admin_permissions::PermissionRefused> for GetOutcome {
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

pub async fn get(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
) -> Result<GetOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::GET_OPERATIONAL_CONTROLS;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(refused.into());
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub mint_disabled: Option<bool>,
    pub melt_disabled: Option<bool>,
    pub motd: MotdUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum SetOutcome {
    Updated(Snapshot),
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

pub async fn set(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    update: Update,
) -> Result<SetOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::SET_OPERATIONAL_CONTROLS;
            let admin =
                match crate::admin_permissions::permitted(connection, &digest, permission).await? {
                    std::ops::ControlFlow::Continue(admin) => admin,
                    std::ops::ControlFlow::Break(refused) => return Ok(refused.into()),
                };
            let current = database::queries::operational_controls::current(connection).await?;
            let next_motd = match &update.motd {
                MotdUpdate::Keep => current.motd,
                MotdUpdate::Clear => None,
                MotdUpdate::Set(motd) => Some(motd.as_str().to_owned()),
            };
            let next = database::queries::operational_controls::State {
                mint_disabled: update.mint_disabled.unwrap_or(current.mint_disabled),
                melt_disabled: update.melt_disabled.unwrap_or(current.melt_disabled),
                motd: next_motd,
            };
            let changed =
                database::queries::operational_controls::set(connection, &next, admin.id()).await?;
            if changed {
                database::listen::notify(
                    connection,
                    database::listen::Channel::Watch,
                    NOTIFY_PAYLOAD,
                )
                .await?;
            }
            Ok(SetOutcome::Updated(Snapshot::from_state(next)))
        })
        .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn controls_cache_updates_and_deduplicates_snapshots() {
        let cache = super::ControlsCache::default();
        assert_eq!(cache.snapshot(), super::Snapshot::default());

        let updated = super::Snapshot {
            mint_disabled: true,
            melt_disabled: false,
            motd: Some("Paused for maintenance".parse().unwrap()),
        };
        cache.update(updated.clone());
        assert_eq!(cache.snapshot(), updated);
        cache.update(updated.clone());
        assert_eq!(cache.snapshot(), updated);
    }

    #[test]
    fn mint_and_melt_limits_reject_invalid_bounds() {
        assert_eq!(
            crate::mint::MintLimits::new(0, 100, std::time::Duration::from_secs(60)),
            Err(crate::mint::MintLimitsError::MinAmountZero),
        );
        assert_eq!(
            crate::mint::MintLimits::new(101, 100, std::time::Duration::from_secs(60)),
            Err(crate::mint::MintLimitsError::MinExceedsMax),
        );
        assert_eq!(
            crate::mint::MintLimits::new(1, u64::MAX, std::time::Duration::from_secs(60)),
            Err(crate::mint::MintLimitsError::MaxAmountOverflow),
        );
        assert_eq!(
            crate::mint::MintLimits::new(1, 100, std::time::Duration::ZERO),
            Err(crate::mint::MintLimitsError::QuoteLifeZero),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(1, 100, std::time::Duration::from_secs(60), 2, 0),
            Err(crate::melt::MeltLimitsError::FeeReserveDivisorZero),
        );
        let custom =
            crate::melt::MeltLimits::new(10, 500, std::time::Duration::from_secs(60), 5, 50)
                .unwrap();
        assert_eq!(custom.fee_reserve(100), 5);
        assert_eq!(custom.fee_reserve(500), 10);
    }
}
