pub const NOTIFY_PAYLOAD: &str = "operational-controls";

pub const REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

const _: () = assert!(!REFRESH_INTERVAL.is_zero());

pub const DISABLED_METRIC: &str = "serialmint.operational_controls.disabled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Mint,
    Melt,
}

impl Control {
    const ALL: [Self; 2] = [Self::Mint, Self::Melt];

    const fn name(self) -> &'static str {
        match self {
            Self::Mint => "mint",
            Self::Melt => "melt",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub mint_disabled: bool,
    pub melt_disabled: bool,
    pub motd: Option<crate::info::Motd>,
}

impl Snapshot {
    const fn is_disabled(&self, control: Control) -> bool {
        let Self { mint_disabled, melt_disabled, motd: _ } = self;
        match control {
            Control::Mint => *mint_disabled,
            Control::Melt => *melt_disabled,
        }
    }

    #[must_use]
    pub fn active_circuit_breakers(&self) -> Vec<&'static str> {
        let active = Control::ALL.into_iter().filter(|control| self.is_disabled(*control));
        active.map(Control::name).collect()
    }

    fn from_state(state: database::queries::operational_controls::State) -> Self {
        Self {
            mint_disabled: state.mint_disabled,
            melt_disabled: state.melt_disabled,
            motd: state.motd,
        }
    }

    #[must_use]
    pub fn effective_motd<'a>(
        &'a self,
        operator: &'a crate::info::OperatorInfo,
    ) -> Option<&'a crate::info::Motd> {
        self.motd.as_ref().or(operator.motd.as_ref())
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
struct DisabledGauge(opentelemetry::metrics::Gauge<u64>);

impl DisabledGauge {
    fn new(meter: &opentelemetry::metrics::Meter) -> Self {
        let gauge = meter
            .u64_gauge(DISABLED_METRIC)
            .with_unit("{state}")
            .with_description("1 while this pod's circuit breaker stops the control, else 0")
            .build();
        Self(gauge)
    }

    fn record(&self, snapshot: &Snapshot) {
        for control in Control::ALL {
            let disabled = u64::from(snapshot.is_disabled(control));
            self.0.record(disabled, &[opentelemetry::KeyValue::new("control", control.name())]);
        }
    }
}

fn log_transitions(before: &VersionedSnapshot, after: &VersionedSnapshot) {
    assert!(before.state_version <= after.state_version);
    let state_version = after.state_version;
    for breaker in Control::ALL {
        let control = breaker.name();
        match (before.snapshot.is_disabled(breaker), after.snapshot.is_disabled(breaker)) {
            (false, true) => tracing::warn!(control, state_version, "circuit breaker activated"),
            (true, false) => tracing::info!(control, state_version, "circuit breaker cleared"),
            (false, false) | (true, true) => {},
        }
    }
}

#[derive(Clone)]
pub struct ControlsCache {
    current: std::sync::Arc<tokio::sync::watch::Sender<VersionedSnapshot>>,
    disabled: DisabledGauge,
}

impl Default for ControlsCache {
    fn default() -> Self {
        Self::new(VersionedSnapshot::default())
    }
}

impl ControlsCache {
    #[must_use]
    pub fn new(initial: VersionedSnapshot) -> Self {
        Self::with_meter(initial, &opentelemetry::global::meter(crate::SERVICE_NAME))
    }

    fn with_meter(initial: VersionedSnapshot, meter: &opentelemetry::metrics::Meter) -> Self {
        let disabled = DisabledGauge::new(meter);
        disabled.record(&initial.snapshot);
        let (sender, _receiver) = tokio::sync::watch::channel(initial);
        Self { current: std::sync::Arc::new(sender), disabled }
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.current.borrow().snapshot.clone()
    }

    #[must_use]
    pub fn state_version(&self) -> u64 {
        self.current.borrow().state_version
    }

    pub fn update(&self, next: VersionedSnapshot) {
        let mut transition = None;
        self.current.send_if_modified(|current| {
            if next.state_version < current.state_version {
                return false;
            }
            if next.state_version == current.state_version && next.snapshot == current.snapshot {
                return false;
            }
            self.disabled.record(&next.snapshot);
            let after = next.clone();
            let before = std::mem::replace(current, next);
            transition = Some((before, after));
            true
        });
        if let Some((before, after)) = transition {
            log_transitions(&before, &after);
        }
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

pub async fn get(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
) -> Result<Reported, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::GET_CONTROLS);
    let controls = database::queries::operational_controls::get(connection).await?;
    Ok(match controls {
        database::queries::operational_controls::Controls::NeverChanged => {
            Reported { snapshot: Snapshot::default(), last_change: None }
        },
        database::queries::operational_controls::Controls::Changed(change) => Reported {
            snapshot: Snapshot::from_state(change.state),
            last_change: Some(LastChange { at: change.at, by_public_id: change.by_public_id }),
        },
    })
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
    Set(VersionedSnapshot),
    Refused(crate::admin_permissions::Refused),
}

pub async fn set(
    database: &database::Pool,
    keys: &crate::admin_step_up::Keys<'_, impl seal::Open>,
    token: &crate::admin_sessions::Token,
    proof: crate::admin_step_up::Proof,
    update: Update,
) -> Result<SetOutcome, crate::admin_sessions::Error> {
    let fresh = match crate::admin_step_up::prove(database, keys, token, proof).await? {
        std::ops::ControlFlow::Continue(fresh) => fresh,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(SetOutcome::Refused(crate::admin_permissions::Refused::StepUp(refused)));
        },
    };
    let digest = token.digest();
    let set = database
        .write(async move |connection| record_set(connection, &digest, &fresh, &update).await);
    Ok(set.await?)
}

async fn record_set(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &crate::admin_step_up::Fresh,
    update: &Update,
) -> Result<SetOutcome, database::Error> {
    let permission = crate::admin_permissions::Permission::SET_CONTROLS;
    let fresh_admin = crate::admin_permissions::fresh_admin(connection, digest, fresh, permission);
    let setting = match fresh_admin.await? {
        std::ops::ControlFlow::Continue(setting) => setting,
        std::ops::ControlFlow::Break(refused) => return Ok(SetOutcome::Refused(refused)),
    };
    let step_up = database::queries::admin_user_auth_attempts::StepUp::SetControls;
    let judged = crate::admin_step_up::judge(connection, &setting, step_up);
    let passed = match judged.await? {
        std::ops::ControlFlow::Continue(passed) => passed,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(SetOutcome::Refused(crate::admin_permissions::Refused::StepUp(refused)));
        },
    };
    crate::admin_step_up::record_passed(connection, passed).await?;
    Ok(SetOutcome::Set(change(connection, setting.admin().id(), update).await?))
}

async fn change(
    connection: &mut database::WriteConnection<'_>,
    by: database::types::AdminUserId,
    update: &Update,
) -> Result<VersionedSnapshot, database::Error> {
    let motd = match &update.motd {
        MotdUpdate::Keep => database::queries::operational_controls::MotdPatch::Keep,
        MotdUpdate::Clear => database::queries::operational_controls::MotdPatch::Clear,
        MotdUpdate::Set(motd) => {
            database::queries::operational_controls::MotdPatch::Set(motd.clone())
        },
    };
    let patch = database::queries::operational_controls::Patch {
        mint_disabled: update.mint_disabled,
        melt_disabled: update.melt_disabled,
        motd,
    };
    let outcome = database::queries::operational_controls::update(connection, &patch, by).await?;
    if outcome.is_changed() {
        database::listen::notify(connection, database::listen::Channel::Watch, NOTIFY_PAYLOAD)
            .await?;
    }
    let versioned = VersionedSnapshot::from_database(outcome.into_versioned());
    if let Some(expected) = update.mint_disabled {
        assert_eq!(versioned.snapshot.mint_disabled, expected);
    }
    if let Some(expected) = update.melt_disabled {
        assert_eq!(versioned.snapshot.melt_disabled, expected);
    }
    Ok(versioned)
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

    struct GaugeReader {
        exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
        provider: opentelemetry_sdk::metrics::SdkMeterProvider,
    }

    impl GaugeReader {
        fn new() -> Self {
            let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
            let reader =
                opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
            let provider =
                opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
            Self { exporter, provider }
        }

        fn cache(&self, initial: super::VersionedSnapshot) -> super::ControlsCache {
            use opentelemetry::metrics::MeterProvider as _;

            super::ControlsCache::with_meter(initial, &self.provider.meter("test"))
        }

        fn mint_and_melt(&self) -> (u64, u64) {
            self.provider.force_flush().unwrap();
            let exported = self.exporter.get_finished_metrics().unwrap();
            let metrics: Vec<_> = exported
                .last()
                .unwrap()
                .scope_metrics()
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
                .collect();
            assert_eq!(metrics.len(), 1);
            assert_eq!(metrics[0].name(), "serialmint.operational_controls.disabled");
            assert_eq!(metrics[0].unit(), "{state}");
            let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                opentelemetry_sdk::metrics::data::MetricData::Gauge(gauge),
            ) = metrics[0].data()
            else {
                panic!("{} is a u64 gauge", super::DISABLED_METRIC);
            };
            let points: std::collections::BTreeMap<_, _> = gauge
                .data_points()
                .map(|point| {
                    let attributes: Vec<_> = point
                        .attributes()
                        .map(|attribute| format!("{}={}", attribute.key, attribute.value))
                        .collect();
                    (attributes.join(","), point.value())
                })
                .collect();
            assert_eq!(points.len(), 2, "{points:?}");
            (points["control=mint"], points["control=melt"])
        }
    }

    fn versioned(
        state_version: u64,
        mint_disabled: bool,
        melt_disabled: bool,
    ) -> super::VersionedSnapshot {
        let snapshot = super::Snapshot { mint_disabled, melt_disabled, motd: None };
        super::VersionedSnapshot { state_version, snapshot }
    }

    #[test]
    fn the_gauge_shows_the_circuit_breakers_that_a_cache_starts_with() {
        for (mint_disabled, melt_disabled) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let gauge = GaugeReader::new();
            let _cache = gauge.cache(versioned(1, mint_disabled, melt_disabled));
            let expected = (u64::from(mint_disabled), u64::from(melt_disabled));
            assert_eq!(gauge.mint_and_melt(), expected);
        }
    }

    #[test]
    fn the_gauge_follows_each_update_and_ignores_stale_versions() {
        let gauge = GaugeReader::new();
        let cache = gauge.cache(versioned(1, false, false));
        for (next, expected) in [
            (versioned(2, true, false), (1, 0)),
            (versioned(2, true, false), (1, 0)),
            (versioned(3, false, true), (0, 1)),
            (versioned(2, true, false), (0, 1)),
            (versioned(3, true, true), (1, 1)),
            (versioned(1, false, false), (1, 1)),
            (versioned(4, false, false), (0, 0)),
        ] {
            cache.clone().update(next.clone());
            assert_eq!(gauge.mint_and_melt(), expected, "{next:?}");
        }
    }

    #[derive(Clone, Default)]
    struct EventCapture(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl EventCapture {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    struct EventText(String);

    impl tracing::field::Visit for EventText {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            use std::fmt::Write as _;

            write!(self.0, " {}={value:?}", field.name()).unwrap();
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let metadata = event.metadata();
            if metadata.target() == "features::operational_controls" {
                let mut text = EventText(metadata.level().to_string());
                event.record(&mut text);
                self.0.lock().unwrap().push(text.0);
            }
        }
    }

    #[test]
    fn a_circuit_breaker_logs_only_when_it_is_activated_or_cleared() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let activated = |control, version| {
            format!(
                "WARN message=circuit breaker activated control={control:?} \
                 state_version={version}"
            )
        };
        let cleared = |control, version| {
            format!(
                "INFO message=circuit breaker cleared control={control:?} state_version={version}"
            )
        };
        let logs = EventCapture::default();
        let subscriber = tracing_subscriber::registry().with(logs.clone());
        tracing::subscriber::with_default(subscriber, || {
            let cache = super::ControlsCache::new(versioned(1, true, false));
            assert_eq!(logs.take(), Vec::<String>::new());
            for (next, expected) in [
                (versioned(1, true, false), vec![]),
                (versioned(2, true, true), vec![activated("melt", 2)]),
                (versioned(3, true, true), vec![]),
                (versioned(2, false, false), vec![]),
                (versioned(4, false, true), vec![cleared("mint", 4)]),
                (versioned(5, true, false), vec![activated("mint", 5), cleared("melt", 5)]),
                (versioned(6, false, false), vec![cleared("mint", 6)]),
            ] {
                cache.update(next.clone());
                assert_eq!(logs.take(), expected, "{next:?}");
            }
        });
    }

    #[test]
    fn active_circuit_breakers_names_each_disabled_control() {
        for (mint_disabled, melt_disabled, expected) in [
            (false, false, &[][..]),
            (true, false, &["mint"]),
            (false, true, &["melt"]),
            (true, true, &["mint", "melt"]),
        ] {
            let snapshot = versioned(1, mint_disabled, melt_disabled).snapshot;
            assert_eq!(snapshot.active_circuit_breakers(), expected);
        }
    }

    #[test]
    fn the_effective_motd_is_the_override_or_else_the_operators() {
        let override_motd: crate::info::Motd = "Paused".parse().unwrap();
        let operator_motd: crate::info::Motd = "Welcome".parse().unwrap();
        for (motd, operator, expected) in [
            (None, None, None),
            (None, Some(&operator_motd), Some(&operator_motd)),
            (Some(&override_motd), None, Some(&override_motd)),
            (Some(&override_motd), Some(&operator_motd), Some(&override_motd)),
        ] {
            let snapshot = super::Snapshot { motd: motd.cloned(), ..super::Snapshot::default() };
            let operator = crate::info::OperatorInfo {
                motd: operator.cloned(),
                ..crate::info::OperatorInfo::default()
            };
            assert_eq!(snapshot.effective_motd(&operator), expected);
        }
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
            crate::mint::MintLimits::new(0, 100, std::time::Duration::from_mins(1)),
            Err(crate::mint::MintLimitsError::MinAmountZero),
        );
        assert_eq!(
            crate::mint::MintLimits::new(101, 100, std::time::Duration::from_mins(1)),
            Err(crate::mint::MintLimitsError::MinExceedsMax),
        );
        assert_eq!(
            crate::mint::MintLimits::new(
                1,
                EXPECTED_AMOUNT_CAP + 1,
                std::time::Duration::from_mins(1),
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
            crate::melt::MeltLimits::new(0, 100, std::time::Duration::from_mins(1), 2, 100),
            Err(crate::melt::MeltLimitsError::MinAmountZero),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(101, 100, std::time::Duration::from_mins(1), 2, 100),
            Err(crate::melt::MeltLimitsError::MinExceedsMax),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                EXPECTED_AMOUNT_CAP + 1,
                std::time::Duration::from_mins(1),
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
            crate::melt::MeltLimits::new(1, 100, std::time::Duration::from_mins(1), 2, 0),
            Err(crate::melt::MeltLimitsError::FeeReserveDivisorZero),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                EXPECTED_AMOUNT_CAP,
                std::time::Duration::from_mins(1),
                2,
                100,
            ),
            Err(crate::melt::MeltLimitsError::FeeReserveOverflow),
        );
        assert_eq!(
            crate::melt::MeltLimits::new(
                1,
                100,
                std::time::Duration::from_mins(1),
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
            crate::melt::MeltLimits::new(10, 500, std::time::Duration::from_mins(1), 5, 50)
                .unwrap();
        assert_eq!(custom.min_amount(), 10);
        assert_eq!(custom.max_amount(), 500);
        assert_eq!(custom.min_milli_satoshis(), 10_000);
        assert_eq!(custom.max_milli_satoshis(), 500_000);
        assert_eq!(custom.quote_life(), std::time::Duration::from_mins(1));
        assert_eq!(custom.fee_reserve_min(), 5);
        assert_eq!(custom.fee_reserve_percent_divisor().get(), 50);
        assert_eq!(custom.fee_reserve(100), 5);
        assert_eq!(custom.fee_reserve(500), 10);

        let zero_min =
            crate::melt::MeltLimits::new(1, 500, std::time::Duration::from_mins(1), 0, 50).unwrap();
        assert_eq!(zero_min.fee_reserve_min(), 0);
        assert_eq!(zero_min.fee_reserve(0), 0);
        assert_eq!(zero_min.fee_reserve(1), 1);
        assert_eq!(zero_min.fee_reserve(50), 1);
        assert_eq!(zero_min.fee_reserve(51), 2);
    }

    #[test]
    fn mint_and_melt_limits_accept_one_fixed_amount() {
        let quote_life = std::time::Duration::from_mins(1);
        let mint = crate::mint::MintLimits::new(100, 100, quote_life).unwrap();
        assert_eq!((mint.min_amount(), mint.max_amount()), (100, 100));
        let melt = crate::melt::MeltLimits::new(100, 100, quote_life, 2, 100).unwrap();
        assert_eq!((melt.min_amount(), melt.max_amount()), (100, 100));
    }

    #[test]
    fn mint_and_melt_limits_errors_give_the_exact_bounds() {
        for (error, expected) in [
            (crate::mint::MintLimitsError::MinAmountZero, "minimum amount must be at least 1"),
            (
                crate::mint::MintLimitsError::MinExceedsMax,
                "minimum amount must not exceed maximum amount",
            ),
            (
                crate::mint::MintLimitsError::MaxAmountOverflow,
                "maximum amount must not exceed 214748364800",
            ),
            (
                crate::mint::MintLimitsError::QuoteLifeOutOfRange,
                "quote lifetime must be between 10s and 2592000s",
            ),
        ] {
            assert_eq!(error.to_string(), expected);
        }
        for (error, expected) in [
            (crate::melt::MeltLimitsError::MinAmountZero, "minimum amount must be at least 1"),
            (
                crate::melt::MeltLimitsError::MinExceedsMax,
                "minimum amount must not exceed maximum amount",
            ),
            (
                crate::melt::MeltLimitsError::MaxAmountOverflow,
                "maximum amount must not exceed 214748364800",
            ),
            (
                crate::melt::MeltLimitsError::QuoteLifeOutOfRange,
                "quote lifetime must be between 1s and 2592000s",
            ),
            (
                crate::melt::MeltLimitsError::FeeReserveDivisorZero,
                "fee reserve percent divisor must be at least 1",
            ),
            (
                crate::melt::MeltLimitsError::FeeReserveOverflow,
                "maximum amount plus fee reserve must not exceed 214748364800",
            ),
        ] {
            assert_eq!(error.to_string(), expected);
        }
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

    #[tokio::test]
    async fn set_takes_a_permission_and_a_fresh_proof_and_records_both_attempts() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first = crate::admin_permissions::tests::first(&setup).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let set = async |proof| {
            let update = super::Update::new(Some(true), None, super::MotdUpdate::Clear).unwrap();
            super::set(&setup.database, &keys, &first.token, proof, update).await.unwrap()
        };
        let by_password = crate::admin_step_up::tests::by_new_password;
        let unchanged = super::VersionedSnapshot::default();

        let forbidden = crate::admin_permissions::Refused::Forbidden(
            crate::admin_permissions::Permission::SET_CONTROLS,
        );
        assert_eq!(set(by_password()).await, super::SetOutcome::Refused(forbidden));
        assert_eq!(super::load(&setup.database).await.unwrap(), unchanged);

        let email =
            crate::admins::Email::try_from(crate::admin_sessions::tests::EMAIL.to_owned()).unwrap();
        let synced = crate::admins::sync_permissions(&setup.database, &indexes, &email);
        assert!(matches!(
            synced.await.unwrap(),
            crate::admins::SyncPermissionsOutcome::Synced { .. }
        ));
        let wrong = crate::admin_step_up::tests::by_password("not-the-password-of-it");
        let refused = crate::admin_permissions::Refused::StepUp(
            crate::admin_step_up::Refused::WrongCredentials,
        );
        assert_eq!(set(wrong).await, super::SetOutcome::Refused(refused));
        assert_eq!(super::load(&setup.database).await.unwrap(), unchanged);

        let changed = super::VersionedSnapshot {
            state_version: 1,
            snapshot: super::Snapshot { mint_disabled: true, melt_disabled: false, motd: None },
        };
        assert_eq!(set(by_password()).await, super::SetOutcome::Set(changed.clone()));
        assert_eq!(super::load(&setup.database).await.unwrap(), changed);
        let attempts = crate::admin_totp::tests::attempts(&setup).await;
        assert_eq!(
            attempts[attempts.len() - 2..],
            ["set_controls password wrong_password", "set_controls password succeeded"],
        );
    }
}
