pub const DENOMINATION_COUNT: u32 = 32;

pub const MAX_ARRAY_LENGTH: u32 = 100;

pub const INPUT_FEE_PARTS_PER_THOUSAND_MAX: u32 = 100_000;

const IDENTITY_KEY_UNIT: &str = "mint";

const _: () = assert!(DENOMINATION_COUNT < 63);
const _: () = assert!(INPUT_FEE_PARTS_PER_THOUSAND_MAX <= i32::MAX.unsigned_abs());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputFeeOutOfRange {
    pub value: u32,
}

impl std::fmt::Display for InputFeeOutOfRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "input_fee_parts_per_thousand {} exceeds maximum {INPUT_FEE_PARTS_PER_THOUSAND_MAX}",
            self.value,
        )
    }
}

impl std::error::Error for InputFeeOutOfRange {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputFeePartsPerThousand(u32);

impl InputFeePartsPerThousand {
    pub const ZERO: Self = Self(0);

    pub const fn new(value: u32) -> Result<Self, InputFeeOutOfRange> {
        if value > INPUT_FEE_PARTS_PER_THOUSAND_MAX {
            return Err(InputFeeOutOfRange { value });
        }
        Ok(Self(value))
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysetDerivationError {
    Derive(cashu::DeriveKeyError),
    KeysetId(cashu::KeysetIdError),
    SeedMismatch {
        unit: database::queries::keysets::MintUnit,
        derivation_index: u32,
        stored: cashu::KeysetId,
        derived: cashu::KeysetId,
    },
}

impl std::fmt::Display for KeysetDerivationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Derive(error) => write!(formatter, "deriving keyset keys: {error}"),
            Self::KeysetId(error) => write!(formatter, "deriving keyset id: {error}"),
            Self::SeedMismatch { unit, derivation_index, stored, derived } => write!(
                formatter,
                "MINT_SEED: keyset ({unit}, index {derivation_index}) in database has id {stored}, \
                 but MINT_SEED derives {derived}"
            ),
        }
    }
}

impl std::error::Error for KeysetDerivationError {}

pub struct DerivedKeyset {
    public_keys: std::collections::BTreeMap<u64, cashu::Point>,
    secret_keys: std::collections::BTreeMap<u64, cashu::SecretKey>,
}

impl Drop for DerivedKeyset {
    fn drop(&mut self) {
        self.secret_keys.clear();
    }
}

impl zeroize::ZeroizeOnDrop for DerivedKeyset {}

impl DerivedKeyset {
    #[must_use]
    pub const fn public_keys(&self) -> &std::collections::BTreeMap<u64, cashu::Point> {
        &self.public_keys
    }

    #[must_use]
    pub fn secret_key(&self, amount: u64) -> Option<&cashu::SecretKey> {
        self.secret_keys.get(&amount)
    }
}

pub struct MintKeys {
    seed: cashu::Seed,
    mint_public_key: cashu::Point,
    cache: std::sync::RwLock<
        std::collections::HashMap<cashu::KeysetId, std::sync::Arc<DerivedKeyset>>,
    >,
}

impl zeroize::ZeroizeOnDrop for MintKeys {}

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}
const _: fn(&MintKeys) = |keys| wipes(&keys.seed);
const _: fn(&DerivedKeyset) = |keyset| wipes(keyset);

impl MintKeys {
    pub fn new(seed: cashu::Seed) -> Result<Self, cashu::DeriveKeyError> {
        assert_ne!(
            IDENTITY_KEY_UNIT,
            database::queries::keysets::MintUnit::Sat.as_str(),
            "identity key domain must be distinct from mint currency units"
        );
        let identity = seed.derive_secret_key(IDENTITY_KEY_UNIT, 0, 1)?;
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
        derivation_index: u32,
        input_fee_parts_per_thousand: u32,
    ) -> Result<(cashu::KeysetId, DerivedKeyset), KeysetDerivationError> {
        let mut public_keys = std::collections::BTreeMap::new();
        let mut secret_keys = std::collections::BTreeMap::new();
        for shift in 0..DENOMINATION_COUNT {
            let amount = 1_u64 << shift;
            let secret_key = self
                .seed
                .derive_secret_key(unit.as_str(), derivation_index, amount)
                .map_err(KeysetDerivationError::Derive)?;
            let public_key = secret_key.public_key();
            let previous_public = public_keys.insert(amount, public_key);
            assert_eq!(previous_public, None);
            let previous_secret = secret_keys.insert(amount, secret_key);
            assert!(previous_secret.is_none());
        }
        assert_eq!(
            public_keys.len(),
            usize::try_from(DENOMINATION_COUNT)
                .unwrap_or_else(|_| unreachable!("DENOMINATION_COUNT fits in usize"))
        );
        let keyset_id = cashu::KeysetId::derive_v2(
            &public_keys,
            unit.as_str(),
            input_fee_parts_per_thousand,
            None,
        )
        .map_err(KeysetDerivationError::KeysetId)?;
        Ok((keyset_id, DerivedKeyset { public_keys, secret_keys }))
    }

    #[must_use]
    pub fn cached_keyset(
        &self,
        keyset_id: cashu::KeysetId,
    ) -> Option<std::sync::Arc<DerivedKeyset>> {
        self.cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&keyset_id)
            .map(std::sync::Arc::clone)
    }

    pub fn keyset_for(
        &self,
        keyset: &database::queries::keysets::Keyset,
    ) -> Result<std::sync::Arc<DerivedKeyset>, KeysetDerivationError> {
        if let Some(cached) = self
            .cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&keyset.keyset_id())
        {
            return Ok(std::sync::Arc::clone(cached));
        }
        let (derived_id, derived) = self.derive_keyset(
            keyset.unit(),
            keyset.derivation_index(),
            keyset.input_fee_parts_per_thousand(),
        )?;
        if derived_id != keyset.keyset_id() {
            return Err(KeysetDerivationError::SeedMismatch {
                unit: keyset.unit(),
                derivation_index: keyset.derivation_index(),
                stored: keyset.keyset_id(),
                derived: derived_id,
            });
        }
        Ok(self.cache_insert(keyset.keyset_id(), derived))
    }

    fn cache_insert(
        &self,
        keyset_id: cashu::KeysetId,
        derived: DerivedKeyset,
    ) -> std::sync::Arc<DerivedKeyset> {
        let mut cache = self.cache.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = std::sync::Arc::clone(
            cache.entry(keyset_id).or_insert_with(|| std::sync::Arc::new(derived)),
        );
        assert!(
            cache.len() <= usize::from(database::queries::keysets::KEYSETS_MAX.get()),
            "keyset cache length {} exceeded KEYSETS_MAX",
            cache.len()
        );
        entry
    }
}

pub struct KeysetWithKeys {
    pub keyset: database::queries::keysets::Keyset,
    pub keys: std::sync::Arc<DerivedKeyset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum BootOutcome {
    CreatedInitial(database::queries::keysets::Keyset),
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
    Created(database::queries::keysets::Keyset),
    Existing(Vec<database::queries::keysets::Keyset>),
}

pub async fn boot(
    database: &database::Pool,
    mint_keys: &MintKeys,
) -> Result<BootOutcome, BootError> {
    let initial_fee = database::types::NonNegativeInteger::try_from(0)
        .unwrap_or_else(|_| unreachable!("zero is non-negative"));
    let (initial_id, initial_derived) = mint_keys
        .derive_keyset(database::queries::keysets::MintUnit::Sat, 0, 0)
        .map_err(BootError::Derivation)?;

    let written = database
        .write(async |connection| {
            let existing = database::queries::keysets::list(connection).await?;
            if !existing.is_empty() {
                return Ok(BootWrite::Existing(existing));
            }
            if let Some(created) = database::queries::keysets::create_initial(
                connection,
                initial_id,
                database::queries::keysets::MintUnit::Sat,
                initial_fee,
            )
            .await?
            {
                return Ok(BootWrite::Created(created));
            }
            let existing = database::queries::keysets::list(connection).await?;
            Ok(BootWrite::Existing(existing))
        })
        .await
        .map_err(BootError::Database)?;

    match written {
        BootWrite::Created(created) => {
            drop(mint_keys.cache_insert(initial_id, initial_derived));
            Ok(BootOutcome::CreatedInitial(created))
        },
        BootWrite::Existing(existing) => {
            let mut initial_derived = Some(initial_derived);
            let mut has_active_sat = false;
            for keyset in &existing {
                if keyset.unit() == database::queries::keysets::MintUnit::Sat
                    && keyset.derivation_index() == 0
                    && keyset.input_fee_parts_per_thousand() == 0
                {
                    if keyset.keyset_id() != initial_id {
                        return Err(BootError::Derivation(KeysetDerivationError::SeedMismatch {
                            unit: keyset.unit(),
                            derivation_index: keyset.derivation_index(),
                            stored: keyset.keyset_id(),
                            derived: initial_id,
                        }));
                    }
                    if let Some(derived) = initial_derived.take() {
                        drop(mint_keys.cache_insert(initial_id, derived));
                    }
                } else {
                    drop(mint_keys.keyset_for(keyset).map_err(BootError::Derivation)?);
                }
                if keyset.unit() == database::queries::keysets::MintUnit::Sat && keyset.is_active()
                {
                    has_active_sat = true;
                }
            }
            if !has_active_sat {
                return Err(BootError::NoActiveSatKeyset);
            }
            Ok(BootOutcome::Verified { count: existing.len() })
        },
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
    Found(Vec<KeysetWithKeys>),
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
        let keys = mint_keys.keyset_for(&keyset).map_err(KeysError::Derivation)?;
        keysets.push(KeysetWithKeys { keyset, keys });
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
    let found = database
        .read(async move |connection| {
            database::queries::keysets::find_by_keyset_id(connection, keyset_id).await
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotate {
    pub unit: database::queries::keysets::MintUnit,
    pub input_fee_parts_per_thousand: InputFeePartsPerThousand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum RotateOutcome {
    Rotated(database::queries::keysets::Keyset),
    Refused(crate::admin_permissions::Refused),
    NoActiveKeyset,
    DerivationIndexExhausted,
}

#[derive(Debug)]
pub enum RotateError {
    Session(crate::admin_sessions::Error),
    Derivation(KeysetDerivationError),
}

impl std::fmt::Display for RotateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session(error) => std::fmt::Display::fmt(error, formatter),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for RotateError {}

enum RotateWrite {
    Rotated { keyset: database::queries::keysets::Keyset, derived: DerivedKeyset },
    NotRotated(RotateOutcome),
}

pub async fn rotate(
    database: &database::Pool,
    keys: &crate::admin_step_up::Keys<'_, impl seal::Open>,
    mint_keys: &std::sync::Arc<MintKeys>,
    token: &crate::admin_sessions::Token,
    proof: crate::admin_step_up::Proof,
    rotate: Rotate,
) -> Result<RotateOutcome, RotateError> {
    let fresh = match crate::admin_step_up::prove(database, keys, token, proof)
        .await
        .map_err(RotateError::Session)?
    {
        std::ops::ControlFlow::Continue(fresh) => fresh,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(refused)));
        },
    };
    let digest = token.digest();
    let owned_mint_keys = std::sync::Arc::clone(mint_keys);
    let result = database
        .write(async move |connection| {
            record_rotate(connection, &owned_mint_keys, &digest, &fresh, rotate).await
        })
        .await
        .map_err(|error| RotateError::Session(crate::admin_sessions::Error::Database(error)))?;

    match result {
        std::ops::ControlFlow::Continue(RotateWrite::Rotated { keyset, derived }) => {
            drop(mint_keys.cache_insert(keyset.keyset_id(), derived));
            Ok(RotateOutcome::Rotated(keyset))
        },
        std::ops::ControlFlow::Continue(RotateWrite::NotRotated(outcome)) => Ok(outcome),
        std::ops::ControlFlow::Break(error) => Err(RotateError::Derivation(error)),
    }
}

async fn record_rotate(
    connection: &mut database::WriteConnection<'_>,
    mint_keys: &MintKeys,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &crate::admin_step_up::Fresh,
    rotate: Rotate,
) -> Result<std::ops::ControlFlow<KeysetDerivationError, RotateWrite>, database::Error> {
    let rotating = match crate::admin_permissions::fresh_admin(
        connection,
        digest,
        fresh,
        crate::admin_permissions::Permission::ROTATE_KEYSET,
    )
    .await?
    {
        std::ops::ControlFlow::Continue(rotating) => rotating,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(std::ops::ControlFlow::Continue(RotateWrite::NotRotated(
                RotateOutcome::Refused(refused),
            )));
        },
    };
    let step_up = database::queries::admin_user_auth_attempts::StepUp::RotateKeyset;
    let passed = match crate::admin_step_up::judge(connection, &rotating, step_up).await? {
        std::ops::ControlFlow::Continue(passed) => passed,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(std::ops::ControlFlow::Continue(RotateWrite::NotRotated(
                RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(refused)),
            )));
        },
    };
    let fee_value = rotate.input_fee_parts_per_thousand.get();
    let fee_i32 = i32::try_from(fee_value)
        .unwrap_or_else(|_| unreachable!("INPUT_FEE_PARTS_PER_THOUSAND_MAX fits in i32"));
    let fee = database::types::NonNegativeInteger::try_from(fee_i32)
        .unwrap_or_else(|_| unreachable!("u32 converted to i32 is non-negative"));
    let Some(current) = database::queries::keysets::find_active(connection, rotate.unit).await?
    else {
        return Ok(std::ops::ControlFlow::Continue(RotateWrite::NotRotated(
            RotateOutcome::NoActiveKeyset,
        )));
    };
    let Some(next_index) = current.derivation_index().checked_add(1) else {
        return Ok(std::ops::ControlFlow::Continue(RotateWrite::NotRotated(
            RotateOutcome::DerivationIndexExhausted,
        )));
    };
    if next_index > database::queries::keysets::DERIVATION_INDEX_MAX {
        return Ok(std::ops::ControlFlow::Continue(RotateWrite::NotRotated(
            RotateOutcome::DerivationIndexExhausted,
        )));
    }
    let next_index_i32 = i32::try_from(next_index)
        .unwrap_or_else(|_| unreachable!("DERIVATION_INDEX_MAX fits in i32"));
    let next_index_positive = database::types::PositiveInteger::try_from(next_index_i32)
        .unwrap_or_else(|_| unreachable!("derivation_index + 1 is positive"));
    let (new_keyset_id, derived) = match mint_keys.derive_keyset(rotate.unit, next_index, fee_value)
    {
        Ok(pair) => pair,
        Err(error) => return Ok(std::ops::ControlFlow::Break(error)),
    };
    let admin_id = rotating.admin().id();
    let attempt_id = crate::admin_step_up::record_passed(connection, passed).await?;
    database::queries::keysets::deactivate(connection, current.id(), admin_id, attempt_id).await?;
    let created = database::queries::keysets::create_rotated(
        connection,
        new_keyset_id,
        rotate.unit,
        next_index_positive,
        fee,
        admin_id,
        attempt_id,
    )
    .await?;
    assert_eq!(created.derivation_index(), next_index);
    assert!(created.is_active());
    Ok(std::ops::ControlFlow::Continue(RotateWrite::Rotated { keyset: created, derived }))
}

#[cfg(test)]
mod tests {
    const OTHER_SEED_BASE64: &str =
        "ERITFBUWFxgZGhscHR4fICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj9AQUJDREVGR0hJSktMTU5PUQ==";

    fn mint_keys() -> std::sync::Arc<crate::keysets::MintKeys> {
        std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap())
    }

    fn other_mint_keys() -> crate::keysets::MintKeys {
        let seed: cashu::Seed = OTHER_SEED_BASE64.parse().unwrap();
        crate::keysets::MintKeys::new(seed).unwrap()
    }

    fn password_proof(password: &str) -> crate::admin_step_up::Proof {
        crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
            password: password::Password::try_from(password.to_owned()).unwrap(),
            offered: crate::admin_totp::Offered::Nothing,
            client_address: crate::admin_sessions::tests::client_address(),
        })
    }

    async fn grant_rotate(
        setup: &crate::admin_sessions::tests::Setup,
        granter: &crate::admin_permissions::tests::Signed,
        target: database::types::Uuidv7,
    ) {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let grant = crate::admin_permissions::Grant {
            admin: target,
            permission: crate::admin_permissions::Permission::ROTATE_KEYSET,
            expiry: database::queries::admin_user_permissions::Expiry::Never,
        };
        let outcome = crate::admin_permissions::grant(
            &setup.database,
            &keys,
            &granter.token,
            password_proof(crate::admin_sessions::tests::NEW),
            grant,
        )
        .await
        .unwrap();
        assert_eq!(outcome, crate::admin_permissions::GrantOutcome::Granted);
    }

    #[test]
    fn input_fee_parts_per_thousand_enforces_bounds() {
        assert_eq!(crate::keysets::InputFeePartsPerThousand::ZERO.get(), 0);
        let at_max = crate::keysets::InputFeePartsPerThousand::new(
            crate::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX,
        )
        .unwrap();
        assert_eq!(at_max.get(), crate::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX);
        let over = crate::keysets::InputFeePartsPerThousand::new(
            crate::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX + 1,
        )
        .unwrap_err();
        assert_eq!(over.value, crate::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX + 1);
        assert!(over.to_string().contains("100001"), "{over}");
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
        assert_eq!(initial.derivation_index(), 0);
        assert_eq!(initial.input_fee_parts_per_thousand(), 0);
        assert!(initial.is_active());

        let second = crate::keysets::boot(&setup.database, &keys).await.unwrap();
        assert_eq!(second, crate::keysets::BootOutcome::Verified { count: 1 });

        let wrong_keys = other_mint_keys();
        let wrong = crate::keysets::boot(&setup.database, &wrong_keys).await.unwrap_err();
        assert!(
            matches!(
                wrong,
                crate::keysets::BootError::Derivation(
                    crate::keysets::KeysetDerivationError::SeedMismatch { derivation_index: 0, .. }
                )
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
        assert_eq!(
            active[0].keys.public_keys().len(),
            usize::try_from(crate::keysets::DENOMINATION_COUNT).unwrap()
        );
        let one_sat_secret = active[0].keys.secret_key(1).unwrap();
        assert_eq!(one_sat_secret.public_key(), active[0].keys.public_keys()[&1]);
        assert!(active[0].keys.secret_key(3).is_none());

        let crate::keysets::KeysByIdOutcome::Found(by_id) =
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id()).await.unwrap()
        else {
            panic!("expected Found");
        };
        assert_eq!(by_id.keyset, initial);

        let unknown_id = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let missing = crate::keysets::keys_by_id(&setup.database, &keys, unknown_id).await.unwrap();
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
        let keys_a = mint_keys();
        let keys_b = mint_keys();

        let (one, two) = tokio::join!(
            crate::keysets::boot(&setup.database, &keys_a),
            crate::keysets::boot(&setup.database, &keys_b),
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

    #[tokio::test]
    async fn rotate_requires_permission_and_step_up_and_transitions_active_keyset() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "operator@example.com").await;

        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let request = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand: crate::keysets::InputFeePartsPerThousand::new(100)
                .unwrap(),
        };

        let forbidden = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            request,
        )
        .await
        .unwrap();
        assert_eq!(
            forbidden,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::Forbidden)
        );

        grant_rotate(&setup, &first_admin, operator.public_id).await;

        let wrong_password = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof("not-the-operators-password-1"),
            request,
        )
        .await
        .unwrap();
        assert_eq!(
            wrong_password,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::WrongCredentials
            ))
        );

        let rotated = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            request,
        )
        .await
        .unwrap();
        let crate::keysets::RotateOutcome::Rotated(second) = rotated else {
            panic!("expected Rotated, got {rotated:?}");
        };
        assert_eq!(second.derivation_index(), 1);
        assert_eq!(second.input_fee_parts_per_thousand(), 100);
        assert!(second.is_active());
        assert_ne!(second.keyset_id(), initial.keyset_id());

        let crate::keysets::ActiveKeysOutcome::Found(active) =
            crate::keysets::active_keys(&setup.database, &keys).await.unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].keyset.keyset_id(), second.keyset_id());

        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database).await.unwrap();
        assert_eq!(all.len(), 2);
        assert!(!all[0].is_active());
        assert!(all[1].is_active());

        let crate::keysets::KeysByIdOutcome::Found(old_found) =
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id()).await.unwrap()
        else {
            panic!("expected inactive keyset to remain queryable by id");
        };
        assert!(!old_found.keyset.is_active());
    }

    #[tokio::test]
    async fn rotate_reports_no_active_keyset_and_derivation_index_exhausted() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "operator@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;

        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let request = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand: crate::keysets::InputFeePartsPerThousand::ZERO,
        };

        let none = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            request,
        )
        .await
        .unwrap();
        assert_eq!(none, crate::keysets::RotateOutcome::NoActiveKeyset);

        let (max_id, _) = keys
            .derive_keyset(
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::DERIVATION_INDEX_MAX,
                0,
            )
            .unwrap();
        setup
            .client
            .batch_execute(&format!(
                "INSERT INTO admin_user_auth_attempts (
                   admin_user_id, kind, method, outcome, client_address, at
                 )
                 SELECT id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7',
                   '2026-11-29 12:01:00+00'
                 FROM admin_users WHERE public_id = '{}';
                 INSERT INTO keysets (
                   keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at,
                   created_by_admin_user_id, created_by_attempt_id
                 )
                 SELECT decode('{}', 'hex'), 'sat', {}, 0, '2026-11-29 12:01:00+00',
                   id, (SELECT max(id) FROM admin_user_auth_attempts)
                 FROM admin_users WHERE public_id = '{}'",
                *first_admin.public_id,
                max_id,
                database::queries::keysets::DERIVATION_INDEX_MAX,
                *first_admin.public_id,
            ))
            .await
            .unwrap();

        let exhausted = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            request,
        )
        .await
        .unwrap();
        assert_eq!(exhausted, crate::keysets::RotateOutcome::DerivationIndexExhausted);
    }

    #[tokio::test]
    async fn two_rotations_at_once_serialize_into_consecutive_indices() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(_) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator_a =
            crate::admin_permissions::tests::other(&setup, "operator-a@example.com").await;
        let operator_b =
            crate::admin_permissions::tests::other(&setup, "operator-b@example.com").await;
        grant_rotate(&setup, &first_admin, operator_a.public_id).await;
        grant_rotate(&setup, &first_admin, operator_b.public_id).await;

        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let hasher_a = password::Hasher::new(std::num::NonZeroU8::MIN);
        let hasher_b = password::Hasher::new(std::num::NonZeroU8::MIN);
        let step_up_keys_a = crate::admin_step_up::Keys {
            hasher: &hasher_a,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let step_up_keys_b = crate::admin_step_up::Keys {
            hasher: &hasher_b,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let request_a = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand: crate::keysets::InputFeePartsPerThousand::new(50)
                .unwrap(),
        };
        let request_b = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand: crate::keysets::InputFeePartsPerThousand::new(75)
                .unwrap(),
        };

        let (outcome_a, outcome_b) = tokio::join!(
            crate::keysets::rotate(
                &setup.database,
                &step_up_keys_a,
                &keys,
                &operator_a.token,
                password_proof(crate::admin_sessions::tests::NEW),
                request_a,
            ),
            crate::keysets::rotate(
                &setup.database,
                &step_up_keys_b,
                &keys,
                &operator_b.token,
                password_proof(crate::admin_sessions::tests::NEW),
                request_b,
            ),
        );

        let crate::keysets::RotateOutcome::Rotated(first_rotated) = outcome_a.unwrap() else {
            panic!("expected Rotated");
        };
        let crate::keysets::RotateOutcome::Rotated(second_rotated) = outcome_b.unwrap() else {
            panic!("expected Rotated");
        };
        let mut indices = [first_rotated.derivation_index(), second_rotated.derivation_index()];
        indices.sort_unstable();
        assert_eq!(indices, [1, 2]);

        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database).await.unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all.iter().filter(|keyset| keyset.is_active()).count(), 1);
        assert_eq!(all[2].derivation_index(), 2);
        assert!(all[2].is_active());
    }
}
