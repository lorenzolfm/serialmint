pub const DENOMINATION_COUNT: usize = 32;

pub const ARRAY_LENGTH_MAX: u32 = 100;

const IDENTITY_KEY_UNIT: &str = "mint";

const _: () = assert!(DENOMINATION_COUNT > 0);
const _: () = assert!(DENOMINATION_COUNT < 63);
const _: () = assert!(DENOMINATION_COUNT <= cashu::KEYSET_KEYS_MAX);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysetDerivationError {
    Derive(cashu::DeriveKeyError),
    SeedMismatch {
        unit: database::queries::keysets::MintUnit,
        derivation_index: database::queries::keysets::DerivationIndex,
        stored: database::queries::keysets::KeysetIdV2,
        derived: database::queries::keysets::KeysetIdV2,
    },
}

impl std::fmt::Display for KeysetDerivationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Derive(error) => write!(formatter, "deriving keyset keys: {error}"),
            Self::SeedMismatch { unit, derivation_index, stored, derived } => write!(
                formatter,
                "MINT_SEED: keyset ({unit}, index {derivation_index}) in database has id \
                 {stored}, but MINT_SEED derives {derived}"
            ),
        }
    }
}

impl std::error::Error for KeysetDerivationError {}

fn amount_of(index: usize) -> std::num::NonZeroU64 {
    assert!(index < DENOMINATION_COUNT);
    std::num::NonZeroU64::new(1_u64 << index)
        .unwrap_or_else(|| unreachable!("a power of two is non-zero"))
}

struct Denomination {
    secret_key: cashu::SecretKey,
    public_key: cashu::Point,
}

pub struct DerivedKeyset {
    denominations: Box<[Denomination; DENOMINATION_COUNT]>,
}

impl zeroize::ZeroizeOnDrop for DerivedKeyset {}

impl DerivedKeyset {
    pub fn public_keys(&self) -> impl ExactSizeIterator<Item = (u64, cashu::Point)> + '_ {
        self.denominations
            .iter()
            .enumerate()
            .map(|(index, denomination)| (amount_of(index).get(), denomination.public_key))
    }

    #[must_use]
    pub fn secret_key(&self, amount: u64) -> Option<&cashu::SecretKey> {
        if amount.is_power_of_two() {
            let index = usize::try_from(amount.trailing_zeros())
                .unwrap_or_else(|_| unreachable!("a bit position fits in usize"));
            let denomination = self.denominations.get(index)?;
            assert_eq!(amount_of(index).get(), amount);
            Some(&denomination.secret_key)
        } else {
            None
        }
    }
}

pub struct MintKeys {
    seed: cashu::Seed,
    mint_public_key: cashu::Point,
    cache: std::sync::RwLock<
        std::collections::HashMap<
            database::queries::keysets::KeysetIdV2,
            std::sync::Arc<DerivedKeyset>,
        >,
    >,
}

impl zeroize::ZeroizeOnDrop for MintKeys {}

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}
const _: fn(&MintKeys) = |keys| wipes(&keys.seed);
const _: fn(&Denomination) = |denomination| wipes(&denomination.secret_key);

const _: () = assert!(database::queries::keysets::MintUnit::ALL.len() == 1);
const _: () = assert!(
    IDENTITY_KEY_UNIT.len() != database::queries::keysets::MintUnit::Sat.as_str().len(),
    "identity key domain must be distinct from mint currency units"
);

impl MintKeys {
    pub fn new(seed: cashu::Seed) -> Result<Self, cashu::DeriveKeyError> {
        let identity_unit = cashu::Unit::parse(IDENTITY_KEY_UNIT)
            .unwrap_or_else(|_| unreachable!("IDENTITY_KEY_UNIT is a valid unit"));
        let identity = seed.derive_secret_key(identity_unit, 0, std::num::NonZeroU64::MIN)?;
        let mint_public_key = identity.public_key();
        Ok(Self {
            seed,
            mint_public_key,
            cache: std::sync::RwLock::new(std::collections::HashMap::new()),
        })
    }

    #[must_use]
    pub const fn mint_public_key(&self) -> cashu::Point {
        self.mint_public_key
    }

    pub fn derive_keyset(
        &self,
        unit: database::queries::keysets::MintUnit,
        derivation_index: database::queries::keysets::DerivationIndex,
        input_fee_parts_per_thousand: database::queries::keysets::InputFeePartsPerThousand,
    ) -> Result<(database::queries::keysets::KeysetIdV2, DerivedKeyset), KeysetDerivationError>
    {
        let cashu_unit = cashu::Unit::parse(unit.as_str())
            .unwrap_or_else(|_| unreachable!("every MintUnit is a valid cashu unit"));
        let mut denominations = Vec::with_capacity(DENOMINATION_COUNT);
        for index in 0..DENOMINATION_COUNT {
            let secret_key = self
                .seed
                .derive_secret_key(cashu_unit, derivation_index.get(), amount_of(index))
                .map_err(KeysetDerivationError::Derive)?;
            let public_key = secret_key.public_key();
            denominations.push(Denomination { secret_key, public_key });
        }
        let denominations: Box<[Denomination; DENOMINATION_COUNT]> = denominations
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!("the loop derives DENOMINATION_COUNT keys"));
        let keyset_keys = cashu::KeysetKeys::new(
            denominations
                .iter()
                .enumerate()
                .map(|(index, denomination)| (amount_of(index), denomination.public_key))
                .collect(),
        )
        .unwrap_or_else(|_| unreachable!("DENOMINATION_COUNT is within 1..=KEYSET_KEYS_MAX"));
        let keyset_id = cashu::KeysetId::derive_v2(
            &keyset_keys,
            cashu_unit,
            input_fee_parts_per_thousand.get(),
            None,
        );
        let keyset_id = database::queries::keysets::KeysetIdV2::try_from(keyset_id)
            .unwrap_or_else(|_| unreachable!("derive_v2 produces a v2 keyset id"));
        Ok((keyset_id, DerivedKeyset { denominations }))
    }

    pub fn keyset_for(
        &self,
        keyset: &database::queries::keysets::Keyset,
    ) -> Result<std::sync::Arc<DerivedKeyset>, KeysetDerivationError> {
        self.derive_or_cached(
            keyset.keyset_id(),
            keyset.unit(),
            keyset.derivation_index(),
            keyset.input_fee_parts_per_thousand(),
        )
    }

    pub fn active_keyset_for(
        &self,
        keyset: &database::queries::keysets::ActiveKeyset,
    ) -> Result<std::sync::Arc<DerivedKeyset>, KeysetDerivationError> {
        self.derive_or_cached(
            keyset.keyset_id(),
            keyset.unit(),
            keyset.derivation_index(),
            keyset.input_fee_parts_per_thousand(),
        )
    }

    fn derive_or_cached(
        &self,
        stored_id: database::queries::keysets::KeysetIdV2,
        unit: database::queries::keysets::MintUnit,
        derivation_index: database::queries::keysets::DerivationIndex,
        input_fee_parts_per_thousand: database::queries::keysets::InputFeePartsPerThousand,
    ) -> Result<std::sync::Arc<DerivedKeyset>, KeysetDerivationError> {
        if let Some(cached) =
            self.cache.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(&stored_id)
        {
            return Ok(std::sync::Arc::clone(cached));
        }
        let (derived_id, derived) =
            self.derive_keyset(unit, derivation_index, input_fee_parts_per_thousand)?;
        if derived_id != stored_id {
            return Err(KeysetDerivationError::SeedMismatch {
                unit,
                derivation_index,
                stored: stored_id,
                derived: derived_id,
            });
        }
        Ok(self.cache_insert(stored_id, derived))
    }

    fn cache_insert(
        &self,
        keyset_id: database::queries::keysets::KeysetIdV2,
        derived: DerivedKeyset,
    ) -> std::sync::Arc<DerivedKeyset> {
        let count_max = usize::from(database::queries::keysets::KEYSET_COUNT_MAX.get());
        let mut cache = self.cache.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = cache.len();
        assert!(count <= count_max, "keyset cache count {count} exceeds KEYSET_COUNT_MAX");
        let entry = match cache.entry(keyset_id) {
            std::collections::hash_map::Entry::Occupied(occupied) => {
                assert!(
                    occupied.get().public_keys().eq(derived.public_keys()),
                    "two derivations of keyset {keyset_id} disagree"
                );
                std::sync::Arc::clone(occupied.get())
            },
            std::collections::hash_map::Entry::Vacant(vacant) => {
                assert!(count < count_max, "keyset cache is full at KEYSET_COUNT_MAX");
                std::sync::Arc::clone(vacant.insert(std::sync::Arc::new(derived)))
            },
        };
        assert!(cache.len() <= count_max);
        entry
    }
}

pub struct ActiveKeysetWithKeys {
    pub keyset: database::queries::keysets::ActiveKeyset,
    pub keys: std::sync::Arc<DerivedKeyset>,
}

pub struct KeysetWithKeys {
    pub keyset: database::queries::keysets::Keyset,
    pub keys: std::sync::Arc<DerivedKeyset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum BootOutcome {
    CreatedInitial(database::queries::keysets::ActiveKeyset),
    Verified { count: usize },
}

#[derive(Debug)]
pub enum BootError {
    Database(database::Error),
    Derivation(KeysetDerivationError),
    NoActiveSatKeyset,
}

impl std::fmt::Display for BootError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "booting keysets: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::NoActiveSatKeyset => {
                formatter.write_str("database has sat keysets, but none is active")
            },
        }
    }
}

impl std::error::Error for BootError {}

enum BootWrite {
    Created(database::queries::keysets::ActiveKeyset),
    Existing(Vec<database::queries::keysets::Keyset>),
    AlreadyBooted,
}

pub async fn boot(
    database: &database::Pool,
    mint_keys: &MintKeys,
) -> Result<BootOutcome, BootError> {
    let initial_unit = database::queries::keysets::MintUnit::Sat;
    let initial_fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;
    let (initial_id, initial_derived) = mint_keys
        .derive_keyset(
            initial_unit,
            database::queries::keysets::DerivationIndex::INITIAL,
            initial_fee,
        )
        .map_err(BootError::Derivation)?;

    let written = database
        .write(async |connection| {
            let existing = database::queries::keysets::list(connection).await?;
            if existing.is_empty() {
                let created = database::queries::keysets::create_initial(
                    connection,
                    initial_id,
                    initial_unit,
                    initial_fee,
                )
                .await?;
                return Ok(match created {
                    Some(created) => BootWrite::Created(created),
                    None => BootWrite::AlreadyBooted,
                });
            }
            Ok(BootWrite::Existing(existing))
        })
        .await
        .map_err(BootError::Database)?;

    let existing = match written {
        BootWrite::Created(created) => {
            drop(mint_keys.cache_insert(initial_id, initial_derived));
            return Ok(BootOutcome::CreatedInitial(created));
        },
        BootWrite::Existing(existing) => existing,
        BootWrite::AlreadyBooted => database
            .read(async |connection| database::queries::keysets::list(connection).await)
            .await
            .map_err(BootError::Database)?,
    };
    drop(initial_derived);
    for keyset in &existing {
        drop(mint_keys.keyset_for(keyset).map_err(BootError::Derivation)?);
    }
    let has_active_sat = existing
        .iter()
        .filter(|keyset| keyset.unit() == database::queries::keysets::MintUnit::Sat)
        .any(database::queries::keysets::Keyset::is_active);
    if has_active_sat {
        Ok(BootOutcome::Verified { count: existing.len() })
    } else {
        Err(BootError::NoActiveSatKeyset)
    }
}

#[derive(Debug)]
pub enum KeysError {
    Database(database::Error),
    Derivation(KeysetDerivationError),
}

impl std::fmt::Display for KeysError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => std::fmt::Display::fmt(error, formatter),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for KeysError {}

#[must_use]
pub enum ActiveKeysOutcome {
    Found(Vec<ActiveKeysetWithKeys>),
}

pub async fn active_keys(
    database: &database::Pool,
    mint_keys: &MintKeys,
) -> Result<ActiveKeysOutcome, KeysError> {
    let rows = database
        .read(async move |connection| database::queries::keysets::list_active(connection).await)
        .await
        .map_err(KeysError::Database)?;
    let mut keysets = Vec::with_capacity(rows.len());
    for keyset in rows {
        let keys = mint_keys.active_keyset_for(&keyset).map_err(KeysError::Derivation)?;
        keysets.push(ActiveKeysetWithKeys { keyset, keys });
    }
    Ok(ActiveKeysOutcome::Found(keysets))
}

#[must_use]
pub enum KeysByIdOutcome {
    Found(KeysetWithKeys),
    NotFound,
}

pub async fn keys_by_id(
    database: &database::Pool,
    mint_keys: &MintKeys,
    keyset_id: cashu::KeysetId,
) -> Result<KeysByIdOutcome, KeysError> {
    let Ok(v2_id) = database::queries::keysets::KeysetIdV2::try_from(keyset_id) else {
        return Ok(KeysByIdOutcome::NotFound);
    };
    let found = database
        .read(async move |connection| {
            database::queries::keysets::find_by_keyset_id(connection, v2_id).await
        })
        .await
        .map_err(KeysError::Database)?;
    let Some(keyset) = found else {
        return Ok(KeysByIdOutcome::NotFound);
    };
    let keys = mint_keys.keyset_for(&keyset).map_err(KeysError::Derivation)?;
    Ok(KeysByIdOutcome::Found(KeysetWithKeys { keyset, keys }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListOutcome {
    Listed(Vec<database::queries::keysets::Keyset>),
}

pub async fn list(database: &database::Pool) -> Result<ListOutcome, database::Error> {
    let rows = database
        .read(async move |connection| database::queries::keysets::list(connection).await)
        .await?;
    Ok(ListOutcome::Listed(rows))
}


#[cfg(test)]
mod tests {
    const OTHER_SEED_BASE64: &str =
        "ERITFBUWFxgZGhscHR4fICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj9AQUJDREVGR0hJSktMTU5PUQ==";

    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    fn mint_keys() -> std::sync::Arc<crate::keysets::MintKeys> {
        std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap())
    }

    fn other_mint_keys() -> crate::keysets::MintKeys {
        let seed: cashu::Seed = OTHER_SEED_BASE64.parse().unwrap();
        crate::keysets::MintKeys::new(seed).unwrap()
    }

    fn concurrent_pool(setup: &crate::admin_sessions::tests::Setup) -> database::Pool {
        let clock = std::sync::Arc::clone(&setup.clock);
        database::testing::pool_with_clock(
            setup.test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            CONNECTION_WAIT_MAX,
            std::sync::Arc::new(move || *clock.lock().unwrap()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn boot_creates_initial_sat_keyset_verifies_on_restart_and_refuses_wrong_seed() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();

        let first = crate::keysets::boot(&setup.database, &keys).await.unwrap();
        let crate::keysets::BootOutcome::CreatedInitial(initial) = first else {
            panic!("expected CreatedInitial, got {first:?}");
        };
        assert_eq!(initial.unit(), database::queries::keysets::MintUnit::Sat);
        assert_eq!(
            initial.derivation_index(),
            database::queries::keysets::DerivationIndex::INITIAL
        );
        assert_eq!(
            initial.input_fee_parts_per_thousand(),
            database::queries::keysets::InputFeePartsPerThousand::ZERO
        );

        let second = crate::keysets::boot(&setup.database, &keys).await.unwrap();
        assert_eq!(second, crate::keysets::BootOutcome::Verified { count: 1 });

        let wrong_keys = other_mint_keys();
        let wrong = crate::keysets::boot(&setup.database, &wrong_keys).await.unwrap_err();
        assert!(
            matches!(
                wrong,
                crate::keysets::BootError::Derivation(
                    crate::keysets::KeysetDerivationError::SeedMismatch {
                        derivation_index,
                        ..
                    }
                ) if derivation_index == database::queries::keysets::DerivationIndex::INITIAL
            ),
            "{wrong}"
        );
        assert!(wrong.to_string().contains("MINT_SEED"), "{wrong}");

        let wrong_read =
            crate::keysets::active_keys(&setup.database, &wrong_keys).await.err().unwrap();
        assert!(
            matches!(
                wrong_read,
                crate::keysets::KeysError::Derivation(
                    crate::keysets::KeysetDerivationError::SeedMismatch { .. }
                )
            ),
            "{wrong_read}"
        );

        let crate::keysets::ActiveKeysOutcome::Found(active) =
            crate::keysets::active_keys(&setup.database, &keys).await.unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].keyset, initial);
        assert_eq!(active[0].keys.public_keys().len(), crate::keysets::DENOMINATION_COUNT);
        let public_keys: std::collections::BTreeMap<u64, cashu::Point> =
            active[0].keys.public_keys().collect();
        let one_sat_secret = active[0].keys.secret_key(1).unwrap();
        assert_eq!(one_sat_secret.public_key(), public_keys[&1]);
        let largest = 1_u64 << (crate::keysets::DENOMINATION_COUNT - 1);
        assert_eq!(active[0].keys.secret_key(largest).unwrap().public_key(), public_keys[&largest]);
        assert!(active[0].keys.secret_key(3).is_none());
        assert!(active[0].keys.secret_key(0).is_none());
        assert!(active[0].keys.secret_key(largest << 1).is_none());

        let crate::keysets::KeysByIdOutcome::Found(by_id) =
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id().get())
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        assert_eq!(by_id.keyset, database::queries::keysets::Keyset::Active(initial));

        let unknown_id = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let missing = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &keys, unknown_id),
        )
        .await
        .unwrap();
        assert!(matches!(missing, crate::keysets::KeysByIdOutcome::NotFound));
    }

    #[tokio::test]
    async fn boot_refuses_database_with_only_inactive_sat_keyset() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        setup
            .client
            .batch_execute(&format!(
                "INSERT INTO admin_user_auth_attempts (
                   admin_user_id, kind, method, outcome, client_address, at
                 )
                 SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
                   '2026-11-29 12:01:00+00'
                 FROM admin_users WHERE public_id = '{}';
                 UPDATE keysets SET
                   deactivated_at = '2026-11-29 12:01:00+00',
                   deactivated_by_admin_user_id = (
                     SELECT id FROM admin_users WHERE public_id = '{}'
                   ),
                   deactivated_by_attempt_id = (SELECT max(id) FROM admin_user_auth_attempts)
                 WHERE id = {}",
                *first_admin.public_id,
                *first_admin.public_id,
                *initial.id(),
            ))
            .await
            .unwrap();

        let refused = crate::keysets::boot(&setup.database, &keys).await.unwrap_err();
        assert!(matches!(refused, crate::keysets::BootError::NoActiveSatKeyset), "{refused}");
        assert!(refused.to_string().contains("none is active"), "{refused}");
    }

    #[tokio::test]
    async fn two_pods_booting_together_on_empty_database_agree() {
        let setup = crate::admin_sessions::tests::setup().await;
        let pool_a = concurrent_pool(&setup);
        let pool_b = concurrent_pool(&setup);
        let keys_a = mint_keys();
        let keys_b = mint_keys();

        let (one, two) = tokio::join!(
            crate::keysets::boot(&pool_a, &keys_a),
            crate::keysets::boot(&pool_b, &keys_b),
        );
        let outcomes = [one.unwrap(), two.unwrap()];
        let created = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, crate::keysets::BootOutcome::CreatedInitial(_)))
            .count();
        let verified = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, crate::keysets::BootOutcome::Verified { count: 1 }))
            .count();
        assert_eq!((created, verified), (1, 1), "{outcomes:?}");

        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database).await.unwrap();
        assert_eq!(all.len(), 1);
    }
}
