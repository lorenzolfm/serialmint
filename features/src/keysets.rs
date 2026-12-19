pub const DENOMINATION_COUNT: usize = 32;

pub const ARRAY_LENGTH_MAX: u32 = 100;

#[expect(
    clippy::as_conversions,
    reason = "ARRAY_LENGTH_MAX is 100, which fits in usize on every target; `TryFrom` is not const"
)]
pub const ARRAY_LENGTH_MAX_USIZE: usize = ARRAY_LENGTH_MAX as usize;

const IDENTITY_KEY_UNIT: &str = "mint";

const ACTIVE_METADATA_AGE_MAX: std::time::Duration = std::time::Duration::from_secs(5);

const _: () = assert!(DENOMINATION_COUNT > 0);
const _: () = assert!(DENOMINATION_COUNT < 63);
const _: () = assert!(DENOMINATION_COUNT <= cashu::KEYSET_KEYS_MAX);
const _: () = assert!((1_u64 << (DENOMINATION_COUNT - 1)) == database::queries::DENOMINATION_MAX);
const _: () = assert!(ARRAY_LENGTH_MAX_USIZE == 100);
const _: () = assert!(!ACTIVE_METADATA_AGE_MAX.is_zero());

pub(crate) type KeysetLookupBatch = database::queries::NonEmptyBatch<
    database::queries::keysets::KeysetIdV2,
    { database::queries::keysets::KEYSET_COUNT_MAX_USIZE },
>;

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

pub struct DerivedKeyset {
    denominations: Box<[cashu::Keypair; DENOMINATION_COUNT]>,
}

impl zeroize::ZeroizeOnDrop for DerivedKeyset {}

impl DerivedKeyset {
    pub fn public_keys(&self) -> impl ExactSizeIterator<Item = (u64, cashu::Point)> + '_ {
        self.denominations
            .iter()
            .enumerate()
            .map(|(index, keypair)| (amount_of(index).get(), keypair.public_key()))
    }

    #[must_use]
    pub fn keypair(&self, amount: database::queries::Denomination) -> &cashu::Keypair {
        let index = amount.bit_index();
        let keypair = &self.denominations[index];
        assert_eq!(amount_of(index).get(), amount.get());
        keypair
    }

    #[must_use]
    pub fn secret_key(&self, amount: database::queries::Denomination) -> &cashu::SecretKey {
        self.keypair(amount).secret_key()
    }

    #[must_use]
    pub fn public_key(&self, amount: database::queries::Denomination) -> cashu::Point {
        self.keypair(amount).public_key()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InactiveKeysetMetadata {
    Demoted {
        id: database::types::KeysetRowId,
        keyset_id: database::queries::keysets::KeysetIdV2,
        unit: database::queries::keysets::MintUnit,
        derivation_index: database::queries::keysets::DerivationIndex,
        input_fee_parts_per_thousand: database::queries::keysets::InputFeePartsPerThousand,
        created_at: time::OffsetDateTime,
    },
    Deactivated(database::queries::keysets::DeactivatedKeyset),
}

impl InactiveKeysetMetadata {
    const fn from_active(active: database::queries::keysets::ActiveKeyset) -> Self {
        Self::Demoted {
            id: active.id(),
            keyset_id: active.keyset_id(),
            unit: active.unit(),
            derivation_index: active.derivation_index(),
            input_fee_parts_per_thousand: active.input_fee_parts_per_thousand(),
            created_at: active.created_at(),
        }
    }

    const fn from_deactivated(deactivated: database::queries::keysets::DeactivatedKeyset) -> Self {
        Self::Deactivated(deactivated)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachedKeyset {
    Active(database::queries::keysets::ActiveKeyset),
    Inactive(InactiveKeysetMetadata),
}

impl CachedKeyset {
    const fn from_keyset(keyset: database::queries::keysets::Keyset) -> Self {
        match keyset {
            database::queries::keysets::Keyset::Active(active) => Self::Active(active),
            database::queries::keysets::Keyset::Deactivated(deactivated) => {
                Self::Inactive(InactiveKeysetMetadata::from_deactivated(deactivated))
            },
        }
    }

    const fn into_inactive(self) -> Self {
        match self {
            Self::Active(active) => Self::Inactive(InactiveKeysetMetadata::from_active(active)),
            Self::Inactive(inactive) => Self::Inactive(inactive),
        }
    }

    #[must_use]
    pub(crate) const fn id(&self) -> database::types::KeysetRowId {
        match self {
            Self::Active(active) => active.id(),
            Self::Inactive(InactiveKeysetMetadata::Demoted { id, .. }) => *id,
            Self::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => deactivated.id(),
        }
    }

    #[must_use]
    pub(crate) const fn keyset_id(&self) -> database::queries::keysets::KeysetIdV2 {
        match self {
            Self::Active(active) => active.keyset_id(),
            Self::Inactive(InactiveKeysetMetadata::Demoted { keyset_id, .. }) => *keyset_id,
            Self::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => {
                deactivated.keyset_id()
            },
        }
    }

    #[must_use]
    pub(crate) const fn unit(&self) -> database::queries::keysets::MintUnit {
        match self {
            Self::Active(active) => active.unit(),
            Self::Inactive(InactiveKeysetMetadata::Demoted { unit, .. }) => *unit,
            Self::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => deactivated.unit(),
        }
    }

    #[must_use]
    pub(crate) const fn derivation_index(&self) -> database::queries::keysets::DerivationIndex {
        match self {
            Self::Active(active) => active.derivation_index(),
            Self::Inactive(InactiveKeysetMetadata::Demoted { derivation_index, .. }) => {
                *derivation_index
            },
            Self::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => {
                deactivated.derivation_index()
            },
        }
    }

    #[must_use]
    pub(crate) const fn input_fee_parts_per_thousand(
        &self,
    ) -> database::queries::keysets::InputFeePartsPerThousand {
        match self {
            Self::Active(active) => active.input_fee_parts_per_thousand(),
            Self::Inactive(InactiveKeysetMetadata::Demoted {
                input_fee_parts_per_thousand,
                ..
            }) => *input_fee_parts_per_thousand,
            Self::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => {
                deactivated.input_fee_parts_per_thousand()
            },
        }
    }

    #[must_use]
    const fn created_at(&self) -> time::OffsetDateTime {
        match self {
            Self::Active(active) => active.created_at(),
            Self::Inactive(InactiveKeysetMetadata::Demoted { created_at, .. }) => *created_at,
            Self::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => {
                deactivated.created_at()
            },
        }
    }
}

macro_rules! assert_matching_immutable_fields {
    ($existing:expr, $incoming:expr) => {{
        let existing = $existing;
        let incoming = $incoming;
        assert_eq!(existing.keyset_id(), incoming.keyset_id());
        assert_eq!(existing.id(), incoming.id());
        assert_eq!(existing.unit(), incoming.unit());
        assert_eq!(existing.derivation_index(), incoming.derivation_index());
        assert_eq!(
            existing.input_fee_parts_per_thousand(),
            incoming.input_fee_parts_per_thousand()
        );
        assert_eq!(existing.created_at(), incoming.created_at());
        if let (
            CachedKeyset::Inactive(InactiveKeysetMetadata::Deactivated(existing_deactivated)),
            CachedKeyset::Inactive(InactiveKeysetMetadata::Deactivated(incoming_deactivated)),
        ) = (existing, incoming)
        {
            assert_eq!(existing_deactivated, incoming_deactivated);
        }
    }};
}

const fn needs_cache_update(existing: CachedKeyset, incoming: CachedKeyset) -> bool {
    matches!(
        (existing, incoming),
        (CachedKeyset::Active(_), CachedKeyset::Inactive(_))
            | (
                CachedKeyset::Inactive(InactiveKeysetMetadata::Demoted { .. }),
                CachedKeyset::Inactive(InactiveKeysetMetadata::Deactivated(_)),
            )
    )
}

#[derive(Debug, Clone, Copy)]
struct ActiveMetadataRead {
    invalidation_epoch: u64,
    observed_at: tokio::time::Instant,
}

#[derive(Debug, Clone, Copy)]
enum MetadataRefresh {
    Active(ActiveMetadataRead),
    FullList(ActiveMetadataRead),
    PreserveList(ActiveMetadataRead),
}

impl MetadataRefresh {
    const fn read(self) -> ActiveMetadataRead {
        match self {
            Self::Active(read) | Self::FullList(read) | Self::PreserveList(read) => read,
        }
    }
}

struct MetadataCache {
    entries: std::collections::HashMap<database::queries::keysets::KeysetIdV2, CachedKeyset>,
    active_refreshed_at: Option<tokio::time::Instant>,
    list_refreshed_at: Option<tokio::time::Instant>,
    invalidation_epoch: u64,
}

impl MetadataCache {
    fn is_active_fresh(&self, now: tokio::time::Instant) -> bool {
        self.active_refreshed_at.is_some_and(|refreshed_at| {
            now.saturating_duration_since(refreshed_at) < ACTIVE_METADATA_AGE_MAX
        })
    }

    fn is_list_fresh(&self, now: tokio::time::Instant) -> bool {
        self.list_refreshed_at.is_some_and(|refreshed_at| {
            now.saturating_duration_since(refreshed_at) < ACTIVE_METADATA_AGE_MAX
        })
    }
}

macro_rules! assert_metadata_invariants {
    ($metadata:expr) => {{
        let metadata: &MetadataCache = $metadata;
        assert!(
            metadata.entries.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE,
            "keyset metadata cache count {} exceeds KEYSET_COUNT_MAX",
            metadata.entries.len()
        );
        for (&key, entry) in &metadata.entries {
            assert_eq!(entry.keyset_id(), key, "metadata cache key mismatch");
        }
        if metadata.list_refreshed_at.is_some() {
            assert!(
                metadata.active_refreshed_at.is_some(),
                "fresh list metadata cache requires active metadata freshness"
            );
            for entry in metadata.entries.values() {
                assert!(
                    !matches!(
                        entry,
                        CachedKeyset::Inactive(InactiveKeysetMetadata::Demoted { .. })
                    ),
                    "fresh list metadata cache cannot contain demoted keyset without \
                     deactivated_at"
                );
            }
        }
        for unit in database::queries::keysets::MintUnit::ALL {
            let mut active_index: Option<u32> = None;
            let mut max_inactive_index: Option<u32> = None;
            for entry in metadata.entries.values() {
                if entry.unit() != unit {
                    continue;
                }
                let index = entry.derivation_index().get();
                match entry {
                    CachedKeyset::Active(_) => {
                        assert!(
                            active_index.replace(index).is_none(),
                            "keysets_one_active_per_unit: {unit}"
                        );
                    },
                    CachedKeyset::Inactive(_) => {
                        max_inactive_index =
                            Some(max_inactive_index.map_or(index, |current| current.max(index)));
                    },
                }
            }
            if metadata.active_refreshed_at.is_some() {
                assert!(
                    active_index.is_some(),
                    "fresh active metadata cache is missing active keyset for {unit}"
                );
            }
            if let (Some(active), Some(max_inactive)) = (active_index, max_inactive_index) {
                assert!(
                    max_inactive < active,
                    "every inactive keyset for {unit} must precede the active keyset's \
                     derivation_index"
                );
            }
        }
    }};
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
    metadata: std::sync::RwLock<MetadataCache>,
}

impl zeroize::ZeroizeOnDrop for MintKeys {}

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}
const _: fn(&MintKeys) = |keys| wipes(&keys.seed);
const _: fn(&cashu::Keypair) = wipes;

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
            metadata: std::sync::RwLock::new(MetadataCache {
                entries: std::collections::HashMap::new(),
                active_refreshed_at: None,
                list_refreshed_at: None,
                invalidation_epoch: 0,
            }),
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
            denominations.push(cashu::Keypair::from_secret_key(secret_key));
        }
        let denominations: Box<[cashu::Keypair; DENOMINATION_COUNT]> = denominations
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!("the loop derives DENOMINATION_COUNT keys"));
        let keyset_keys = cashu::KeysetKeys::new(
            denominations
                .iter()
                .enumerate()
                .map(|(index, keypair)| (amount_of(index), keypair.public_key()))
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

    #[cfg(test)]
    #[must_use]
    pub(crate) fn cached_keyset(
        &self,
        keyset_id: cashu::KeysetId,
    ) -> Option<std::sync::Arc<DerivedKeyset>> {
        let v2_id = database::queries::keysets::KeysetIdV2::try_from(keyset_id).ok()?;
        self.cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&v2_id)
            .map(std::sync::Arc::clone)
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

    pub(crate) fn cached_keyset_for(
        &self,
        keyset: &CachedKeyset,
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

    pub(crate) fn cached_metadata(
        &self,
        keyset_ids: &[database::queries::keysets::KeysetIdV2],
    ) -> (
        std::collections::HashMap<database::queries::keysets::KeysetIdV2, CachedKeyset>,
        Vec<database::queries::keysets::KeysetIdV2>,
    ) {
        assert!(
            keyset_ids.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE,
            "keyset lookup count {} exceeds KEYSET_COUNT_MAX",
            keyset_ids.len()
        );
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut seen = std::collections::HashSet::with_capacity(keyset_ids.len());
        let mut found = std::collections::HashMap::with_capacity(keyset_ids.len());
        let mut missing = Vec::new();
        for &keyset_id in keyset_ids {
            assert!(seen.insert(keyset_id), "duplicate keyset_id in cached_metadata lookup");
            match metadata.entries.get(&keyset_id).copied() {
                Some(keyset) => {
                    assert!(found.insert(keyset_id, keyset).is_none());
                },
                None => missing.push(keyset_id),
            }
        }
        assert_eq!(found.len() + missing.len(), keyset_ids.len());
        (found, missing)
    }

    pub(crate) fn cached_metadata_by_row_ids(
        &self,
        row_ids: &[database::types::KeysetRowId],
    ) -> (
        std::collections::HashMap<database::types::KeysetRowId, CachedKeyset>,
        Vec<database::types::KeysetRowId>,
    ) {
        assert!(
            row_ids.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE,
            "keyset row lookup count {} exceeds KEYSET_COUNT_MAX",
            row_ids.len()
        );
        let mut seen = std::collections::HashSet::with_capacity(row_ids.len());
        for &row_id in row_ids {
            assert!(*row_id > 0, "keysets.id is GENERATED ALWAYS AS IDENTITY starting at 1");
            assert!(seen.insert(row_id), "duplicate row_id in cached_metadata_by_row_ids lookup");
        }
        if row_ids.is_empty() {
            return (std::collections::HashMap::new(), Vec::new());
        }
        let mut found = std::collections::HashMap::with_capacity(row_ids.len());
        {
            let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
            assert!(
                metadata.entries.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE,
                "keyset metadata cache count {} exceeds KEYSET_COUNT_MAX",
                metadata.entries.len()
            );
            for &entry in metadata.entries.values() {
                if seen.contains(&entry.id()) {
                    assert!(
                        found.insert(entry.id(), entry).is_none(),
                        "distinct keyset_ids share primary key id"
                    );
                }
            }
        }
        let mut missing = Vec::new();
        for &row_id in row_ids {
            if !found.contains_key(&row_id) {
                missing.push(row_id);
            }
        }
        assert_eq!(found.len() + missing.len(), row_ids.len());
        (found, missing)
    }

    fn begin_active_read(&self) -> ActiveMetadataRead {
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        ActiveMetadataRead {
            invalidation_epoch: metadata.invalidation_epoch,
            observed_at: tokio::time::Instant::now(),
        }
    }

    pub(crate) fn cache_metadata(&self, keysets: &[database::queries::keysets::Keyset]) {
        self.cache_metadata_inner(keysets, None);
    }

    fn cache_metadata_and_refresh_active(
        &self,
        keysets: &[database::queries::keysets::Keyset],
        read: ActiveMetadataRead,
    ) {
        assert!(
            keysets.iter().any(database::queries::keysets::Keyset::is_active),
            "refreshing active metadata requires at least one active keyset"
        );
        self.cache_metadata_inner(keysets, Some(MetadataRefresh::Active(read)));
    }

    fn cache_metadata_and_refresh_list(
        &self,
        keysets: &[database::queries::keysets::Keyset],
        read: ActiveMetadataRead,
    ) {
        self.cache_metadata_inner(keysets, Some(MetadataRefresh::FullList(read)));
    }

    fn cache_metadata_and_preserve_list(
        &self,
        keysets: &[database::queries::keysets::Keyset],
        read: ActiveMetadataRead,
    ) {
        assert!(
            keysets.iter().any(database::queries::keysets::Keyset::is_active),
            "refreshing active metadata requires at least one active keyset"
        );
        self.cache_metadata_inner(keysets, Some(MetadataRefresh::PreserveList(read)));
    }

    fn cache_metadata_inner(
        &self,
        keysets: &[database::queries::keysets::Keyset],
        refresh: Option<MetadataRefresh>,
    ) {
        let count_max = database::queries::keysets::KEYSET_COUNT_MAX_USIZE;
        assert!(
            keysets.len() <= count_max,
            "keysets batch {} exceeds KEYSET_COUNT_MAX",
            keysets.len()
        );
        if keysets.is_empty() {
            return;
        }
        if refresh.is_none() {
            let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut needs_write = false;
            for &keyset in keysets {
                let incoming = CachedKeyset::from_keyset(keyset);
                if let Some(&existing) = metadata.entries.get(&incoming.keyset_id()) {
                    assert_matching_immutable_fields!(existing, incoming);
                    if needs_cache_update(existing, incoming) {
                        needs_write = true;
                        break;
                    }
                } else {
                    needs_write = true;
                    break;
                }
            }
            if !needs_write {
                return;
            }
        }
        let mut metadata = self.metadata.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            metadata.entries.len() <= count_max,
            "keyset metadata cache count {} exceeds KEYSET_COUNT_MAX",
            metadata.entries.len()
        );
        let mut inserted_unseen = false;
        for &keyset in keysets {
            let incoming = CachedKeyset::from_keyset(keyset);
            let incoming_id = incoming.keyset_id();
            let incoming_unit = incoming.unit();
            let incoming_index = incoming.derivation_index().get();

            let mut has_newer_for_unit = false;
            for (&other_id, other) in &mut metadata.entries {
                if other_id == incoming_id {
                    continue;
                }
                assert_ne!(other.id(), incoming.id(), "distinct keyset_ids share primary key id");
                if other.unit() == incoming_unit {
                    let other_index = other.derivation_index().get();
                    match other_index.cmp(&incoming_index) {
                        std::cmp::Ordering::Less => *other = other.into_inactive(),
                        std::cmp::Ordering::Greater => has_newer_for_unit = true,
                        std::cmp::Ordering::Equal => {
                            unreachable!(
                                "keysets_derivation_index_unique: ({incoming_unit}, \
                                 {incoming_index})"
                            );
                        },
                    }
                }
            }

            let effective = if has_newer_for_unit { incoming.into_inactive() } else { incoming };
            let count = metadata.entries.len();
            match metadata.entries.entry(incoming_id) {
                std::collections::hash_map::Entry::Occupied(mut occupied) => {
                    let existing = *occupied.get();
                    assert_matching_immutable_fields!(existing, effective);
                    if needs_cache_update(existing, effective) {
                        occupied.insert(effective);
                    }
                },
                std::collections::hash_map::Entry::Vacant(vacant) => {
                    assert!(count < count_max, "keyset metadata cache is full at KEYSET_COUNT_MAX");
                    vacant.insert(effective);
                    inserted_unseen = true;
                },
            }
        }
        let all_units_active = database::queries::keysets::MintUnit::ALL.iter().all(|&unit| {
            metadata
                .entries
                .values()
                .any(|entry| entry.unit() == unit && matches!(entry, CachedKeyset::Active(_)))
        });
        let has_demoted = metadata.entries.values().any(|entry| {
            matches!(entry, CachedKeyset::Inactive(InactiveKeysetMetadata::Demoted { .. }))
        });
        if all_units_active {
            let is_partial = matches!(refresh, None | Some(MetadataRefresh::Active(_)));
            if has_demoted || (is_partial && inserted_unseen) {
                metadata.list_refreshed_at = None;
            }
            if let Some(refresh) = refresh {
                let read = refresh.read();
                let incoming_active_still_active =
                    keysets.iter().filter(|keyset| keyset.is_active()).all(|keyset| {
                        matches!(
                            metadata.entries.get(&keyset.keyset_id()),
                            Some(CachedKeyset::Active(_))
                        )
                    });
                if metadata.invalidation_epoch == read.invalidation_epoch
                    && incoming_active_still_active
                {
                    metadata.active_refreshed_at = Some(match metadata.active_refreshed_at {
                        Some(existing) => existing.max(read.observed_at),
                        None => read.observed_at,
                    });
                    let refresh_list = match refresh {
                        MetadataRefresh::Active(_) => false,
                        MetadataRefresh::FullList(_) => !has_demoted,
                        MetadataRefresh::PreserveList(_) => metadata.list_refreshed_at.is_some(),
                    };
                    if refresh_list {
                        metadata.list_refreshed_at = Some(match metadata.list_refreshed_at {
                            Some(existing) => existing.max(read.observed_at),
                            None => read.observed_at,
                        });
                    }
                }
            }
        } else {
            metadata.active_refreshed_at = None;
            metadata.list_refreshed_at = None;
            metadata.invalidation_epoch = metadata
                .invalidation_epoch
                .checked_add(1)
                .unwrap_or_else(|| unreachable!("invalidation_epoch cannot overflow u64"));
        }
        assert_metadata_invariants!(&metadata);
    }

    pub(crate) fn mark_inactive_metadata(&self, keyset_id: database::queries::keysets::KeysetIdV2) {
        let mut metadata = self.metadata.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = metadata.entries.get_mut(&keyset_id) {
            *entry = entry.into_inactive();
        }
        metadata.active_refreshed_at = None;
        metadata.list_refreshed_at = None;
        metadata.invalidation_epoch = metadata
            .invalidation_epoch
            .checked_add(1)
            .unwrap_or_else(|| unreachable!("invalidation_epoch cannot overflow u64"));
        assert_metadata_invariants!(&metadata);
    }

    #[cfg(test)]
    fn active_metadata_is_fresh(&self) -> bool {
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        metadata.is_active_fresh(tokio::time::Instant::now())
    }

    #[cfg(test)]
    fn list_metadata_is_fresh(&self) -> bool {
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        metadata.is_list_fresh(tokio::time::Instant::now())
    }

    fn cached_keysets(&self) -> Option<Vec<database::queries::keysets::Keyset>> {
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !metadata.is_list_fresh(tokio::time::Instant::now()) {
            return None;
        }
        assert!(
            metadata.entries.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE,
            "keyset metadata cache count {} exceeds KEYSET_COUNT_MAX",
            metadata.entries.len()
        );
        let mut keysets = Vec::with_capacity(metadata.entries.len());
        for &entry in metadata.entries.values() {
            let keyset = match entry {
                CachedKeyset::Active(active) => database::queries::keysets::Keyset::Active(active),
                CachedKeyset::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => {
                    database::queries::keysets::Keyset::Deactivated(deactivated)
                },
                CachedKeyset::Inactive(InactiveKeysetMetadata::Demoted { .. }) => {
                    unreachable!(
                        "fresh list metadata cache cannot contain demoted keyset without \
                         deactivated_at"
                    );
                },
            };
            keysets.push(keyset);
        }
        keysets.sort_by_key(|keyset| *keyset.id());
        Some(keysets)
    }

    fn cached_active_keysets(&self) -> Option<Vec<database::queries::keysets::ActiveKeyset>> {
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !metadata.is_active_fresh(tokio::time::Instant::now()) {
            return None;
        }
        assert!(
            metadata.entries.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE,
            "keyset metadata cache count {} exceeds KEYSET_COUNT_MAX",
            metadata.entries.len()
        );
        let mut active = Vec::with_capacity(database::queries::keysets::MintUnit::ALL.len());
        for entry in metadata.entries.values() {
            if let CachedKeyset::Active(keyset) = *entry {
                active.push(keyset);
            }
        }
        assert_eq!(
            active.len(),
            database::queries::keysets::MintUnit::ALL.len(),
            "fresh active metadata cache must hold one active keyset per unit"
        );
        active.sort_by_key(|keyset| *keyset.id());
        Some(active)
    }

    fn cached_keyset_for_lookup(
        &self,
        keyset_id: database::queries::keysets::KeysetIdV2,
    ) -> Option<database::queries::keysets::Keyset> {
        let metadata = self.metadata.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let found = match *metadata.entries.get(&keyset_id)? {
            CachedKeyset::Active(active) => {
                if metadata.is_active_fresh(tokio::time::Instant::now()) {
                    Some(database::queries::keysets::Keyset::Active(active))
                } else {
                    None
                }
            },
            CachedKeyset::Inactive(InactiveKeysetMetadata::Deactivated(deactivated)) => {
                Some(database::queries::keysets::Keyset::Deactivated(deactivated))
            },
            CachedKeyset::Inactive(InactiveKeysetMetadata::Demoted { .. }) => None,
        };
        if let Some(keyset) = found {
            assert_eq!(keyset.keyset_id(), keyset_id);
        }
        found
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

fn cache_and_refresh_metadata(
    mint_keys: &MintKeys,
    distinct_keyset_ids: &KeysetLookupBatch,
    cached: std::collections::HashMap<database::queries::keysets::KeysetIdV2, CachedKeyset>,
    loaded: &[database::queries::keysets::Keyset],
) -> std::collections::HashMap<database::queries::keysets::KeysetIdV2, CachedKeyset> {
    let missing_count = distinct_keyset_ids
        .len()
        .checked_sub(cached.len())
        .unwrap_or_else(|| unreachable!("cached keysets are a subset of distinct_keyset_ids"));
    assert!(missing_count > 0);
    assert!(loaded.len() <= missing_count);
    if loaded.is_empty() {
        return cached;
    }
    mint_keys.cache_metadata(loaded);
    let (refreshed, _) = mint_keys.cached_metadata(distinct_keyset_ids);
    let expected_min = cached
        .len()
        .checked_add(loaded.len())
        .unwrap_or_else(|| unreachable!("cached + loaded fits within distinct_keyset_ids"));
    assert!(refreshed.len() >= expected_min);
    assert!(refreshed.len() <= distinct_keyset_ids.len());
    refreshed
}

pub(crate) async fn resolve_metadata_on_connection(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &MintKeys,
    distinct_keyset_ids: &KeysetLookupBatch,
) -> Result<
    std::collections::HashMap<database::queries::keysets::KeysetIdV2, CachedKeyset>,
    database::Error,
> {
    let (cached, missing) = mint_keys.cached_metadata(distinct_keyset_ids);
    let Ok(missing) = KeysetLookupBatch::try_from_vec(missing) else {
        assert_eq!(cached.len(), distinct_keyset_ids.len());
        return Ok(cached);
    };
    assert_eq!(cached.len() + missing.len(), distinct_keyset_ids.len());
    let loaded = database::queries::keysets::find_by_keyset_ids(connection, &missing).await?;
    Ok(cache_and_refresh_metadata(mint_keys, distinct_keyset_ids, cached, &loaded))
}

pub(crate) async fn resolve_metadata(
    database: &database::Pool,
    mint_keys: &MintKeys,
    distinct_keyset_ids: &KeysetLookupBatch,
) -> Result<
    std::collections::HashMap<database::queries::keysets::KeysetIdV2, CachedKeyset>,
    database::Error,
> {
    let (cached, missing) = mint_keys.cached_metadata(distinct_keyset_ids);
    let Ok(missing) = KeysetLookupBatch::try_from_vec(missing) else {
        assert_eq!(cached.len(), distinct_keyset_ids.len());
        return Ok(cached);
    };
    assert_eq!(cached.len() + missing.len(), distinct_keyset_ids.len());
    let loaded = database
        .read(async move |connection| {
            database::queries::keysets::find_by_keyset_ids(connection, &missing).await
        })
        .await?;
    Ok(cache_and_refresh_metadata(mint_keys, distinct_keyset_ids, cached, &loaded))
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

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum AdminListOutcome {
    Listed(Vec<database::queries::keysets::Keyset>),
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl From<crate::admin_permissions::PermissionRefused> for AdminListOutcome {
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

pub async fn list_for_admin(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
) -> Result<AdminListOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::LIST_KEYSETS;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(refused.into());
            }
            let keysets = database::queries::keysets::list(connection).await?;
            Ok(AdminListOutcome::Listed(keysets))
        })
        .await
}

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

    let read = mint_keys.begin_active_read();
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
            mint_keys.cache_metadata_and_refresh_list(
                &[database::queries::keysets::Keyset::Active(created)],
                read,
            );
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
    match verify_existing(mint_keys, &existing) {
        Ok(()) => {
            mint_keys.cache_metadata_and_refresh_list(&existing, read);
            Ok(BootOutcome::Verified { count: existing.len() })
        },
        Err(error) => {
            if matches!(error, BootError::NoActiveSatKeyset) {
                mint_keys.cache_metadata(&existing);
            }
            Err(error)
        },
    }
}

pub fn verify_existing(
    mint_keys: &MintKeys,
    existing: &[database::queries::keysets::Keyset],
) -> Result<(), BootError> {
    assert!(existing.len() <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE);
    for keyset in existing {
        drop(mint_keys.keyset_for(keyset).map_err(BootError::Derivation)?);
    }
    let has_active_sat = existing
        .iter()
        .filter(|keyset| keyset.unit() == database::queries::keysets::MintUnit::Sat)
        .any(database::queries::keysets::Keyset::is_active);
    if has_active_sat { Ok(()) } else { Err(BootError::NoActiveSatKeyset) }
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
    if let Some(cached) = mint_keys.cached_active_keysets() {
        assert!(cached.len() <= database::queries::keysets::MintUnit::ALL.len());
        let mut keysets = Vec::with_capacity(cached.len());
        for keyset in cached {
            let keys = mint_keys.active_keyset_for(&keyset).map_err(KeysError::Derivation)?;
            keysets.push(ActiveKeysetWithKeys { keyset, keys });
        }
        return Ok(ActiveKeysOutcome::Found(keysets));
    }
    let read = mint_keys.begin_active_read();
    let rows = database
        .read(async move |connection| database::queries::keysets::list_active(connection).await)
        .await
        .map_err(KeysError::Database)?;
    assert!(rows.len() <= database::queries::keysets::MintUnit::ALL.len());
    let mut keysets = Vec::with_capacity(rows.len());
    let mut cached = Vec::with_capacity(rows.len());
    for keyset in rows {
        let keys = mint_keys.active_keyset_for(&keyset).map_err(KeysError::Derivation)?;
        cached.push(database::queries::keysets::Keyset::Active(keyset));
        keysets.push(ActiveKeysetWithKeys { keyset, keys });
    }
    if !cached.is_empty() {
        mint_keys.cache_metadata_and_refresh_active(&cached, read);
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
    if let Some(keyset) = mint_keys.cached_keyset_for_lookup(v2_id) {
        assert_eq!(keyset.keyset_id(), v2_id);
        let keys = mint_keys.keyset_for(&keyset).map_err(KeysError::Derivation)?;
        return Ok(KeysByIdOutcome::Found(KeysetWithKeys { keyset, keys }));
    }
    let read = mint_keys.begin_active_read();
    let found = database
        .read(async move |connection| {
            database::queries::keysets::find_by_keyset_id(connection, v2_id).await
        })
        .await
        .map_err(KeysError::Database)?;
    let Some(keyset) = found else {
        return Ok(KeysByIdOutcome::NotFound);
    };
    assert_eq!(keyset.keyset_id(), v2_id);
    let keys = mint_keys.keyset_for(&keyset).map_err(KeysError::Derivation)?;
    match keyset {
        database::queries::keysets::Keyset::Active(_) => {
            mint_keys.cache_metadata_and_refresh_active(&[keyset], read);
        },
        database::queries::keysets::Keyset::Deactivated(_) => {
            mint_keys.cache_metadata(&[keyset]);
        },
    }
    Ok(KeysByIdOutcome::Found(KeysetWithKeys { keyset, keys }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListOutcome {
    Listed(Vec<database::queries::keysets::Keyset>),
}

pub async fn list(
    database: &database::Pool,
    mint_keys: &MintKeys,
) -> Result<ListOutcome, database::Error> {
    if let Some(cached) = mint_keys.cached_keysets() {
        return Ok(ListOutcome::Listed(cached));
    }
    let read = mint_keys.begin_active_read();
    let rows = database
        .read(async move |connection| database::queries::keysets::list(connection).await)
        .await?;
    if !rows.is_empty() {
        mint_keys.cache_metadata_and_refresh_list(&rows, read);
    }
    Ok(ListOutcome::Listed(rows))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotate {
    pub unit: database::queries::keysets::MintUnit,
    pub input_fee_parts_per_thousand: database::queries::keysets::InputFeePartsPerThousand,
    pub expected_active_keyset_id: database::queries::keysets::KeysetIdV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum RotateOutcome {
    Rotated(database::queries::keysets::ActiveKeyset),
    Refused(crate::admin_permissions::Refused),
    NoActiveKeyset,
    ActiveKeysetChanged,
    DerivationIndexExhausted,
}

#[derive(Debug)]
pub enum RotateError {
    Session(crate::admin_sessions::Error),
    Database(database::Error),
    Derivation(KeysetDerivationError),
}

impl std::fmt::Display for RotateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session(error) => std::fmt::Display::fmt(error, formatter),
            Self::Database(error) => std::fmt::Display::fmt(error, formatter),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for RotateError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotRotated {
    Refused(crate::admin_permissions::Refused),
    NoActiveKeyset,
    ActiveKeysetChanged,
    DerivationIndexExhausted,
}

impl NotRotated {
    const fn outcome(self) -> RotateOutcome {
        match self {
            Self::Refused(refused) => RotateOutcome::Refused(refused),
            Self::NoActiveKeyset => RotateOutcome::NoActiveKeyset,
            Self::ActiveKeysetChanged => RotateOutcome::ActiveKeysetChanged,
            Self::DerivationIndexExhausted => RotateOutcome::DerivationIndexExhausted,
        }
    }
}

enum RotateWrite {
    Rotated { rotated: database::queries::keysets::RotatedKeyset, derived: DerivedKeyset },
    NotRotated(NotRotated),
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
    let read = mint_keys.begin_active_read();
    let result = database
        .write(async move |connection| {
            record_rotate(connection, &owned_mint_keys, &digest, &fresh, rotate).await
        })
        .await
        .map_err(RotateError::Database)?;

    match result {
        std::ops::ControlFlow::Continue(RotateWrite::Rotated { rotated, derived }) => {
            mint_keys.cache_metadata_and_preserve_list(
                &[
                    database::queries::keysets::Keyset::Deactivated(rotated.deactivated),
                    database::queries::keysets::Keyset::Active(rotated.active),
                ],
                read,
            );
            drop(mint_keys.cache_insert(rotated.active.keyset_id(), derived));
            Ok(RotateOutcome::Rotated(rotated.active))
        },
        std::ops::ControlFlow::Continue(RotateWrite::NotRotated(not_rotated)) => {
            Ok(not_rotated.outcome())
        },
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
    let not_rotated = |reason| Ok(std::ops::ControlFlow::Continue(RotateWrite::NotRotated(reason)));
    let rotating = match crate::admin_permissions::fresh_admin(
        connection,
        digest,
        fresh,
        crate::admin_permissions::Permission::ROTATE_KEYSET,
    )
    .await?
    {
        std::ops::ControlFlow::Continue(rotating) => rotating,
        std::ops::ControlFlow::Break(refused) => return not_rotated(NotRotated::Refused(refused)),
    };
    let passed = match crate::admin_step_up::judge_rotation(connection, &rotating).await? {
        std::ops::ControlFlow::Continue(passed) => passed,
        std::ops::ControlFlow::Break(refused) => {
            return not_rotated(NotRotated::Refused(crate::admin_permissions::Refused::StepUp(
                refused,
            )));
        },
    };
    let Some(current) = database::queries::keysets::find_active(connection, rotate.unit).await?
    else {
        return not_rotated(NotRotated::NoActiveKeyset);
    };
    if current.keyset_id() != rotate.expected_active_keyset_id {
        return not_rotated(NotRotated::ActiveKeysetChanged);
    }
    let Some(next_index) = current.derivation_index().next() else {
        return not_rotated(NotRotated::DerivationIndexExhausted);
    };
    let (new_keyset_id, derived) = match mint_keys.derive_keyset(
        rotate.unit,
        next_index.as_derivation_index(),
        rotate.input_fee_parts_per_thousand,
    ) {
        Ok(pair) => pair,
        Err(error) => return Ok(std::ops::ControlFlow::Break(error)),
    };
    let recorded = crate::admin_step_up::record_rotation(connection, passed).await?;
    let rotated = database::queries::keysets::rotate(
        connection,
        &current,
        next_index,
        new_keyset_id,
        rotate.input_fee_parts_per_thousand,
        &recorded,
    )
    .await?;
    Ok(std::ops::ControlFlow::Continue(RotateWrite::Rotated { rotated, derived }))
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
        let one_sat = database::queries::Denomination::new(1).unwrap();
        let one_sat_secret = active[0].keys.secret_key(one_sat);
        assert_eq!(one_sat_secret.public_key(), public_keys[&1]);
        assert_eq!(active[0].keys.public_key(one_sat), public_keys[&1]);
        let largest = 1_u64 << (crate::keysets::DENOMINATION_COUNT - 1);
        let largest_denomination = database::queries::Denomination::new(largest).unwrap();
        assert_eq!(
            active[0].keys.secret_key(largest_denomination).public_key(),
            public_keys[&largest]
        );
        assert_eq!(active[0].keys.public_key(largest_denomination), public_keys[&largest]);
        assert!(database::queries::Denomination::new(3).is_err());
        assert!(database::queries::Denomination::new(0).is_err());
        assert!(database::queries::Denomination::new(largest << 1).is_err());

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
            crate::keysets::list(&setup.database, &keys_a).await.unwrap();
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
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::new(100).unwrap(),
            expected_active_keyset_id: initial.keyset_id(),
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
        assert_eq!(second.derivation_index().get(), 1);
        assert_eq!(second.input_fee_parts_per_thousand().get(), 100);
        assert_ne!(second.keyset_id(), initial.keyset_id());

        let stale_retry = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            request,
        )
        .await
        .unwrap();
        assert_eq!(stale_retry, crate::keysets::RotateOutcome::ActiveKeysetChanged);

        let crate::keysets::ActiveKeysOutcome::Found(active) =
            crate::keysets::active_keys(&setup.database, &keys).await.unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].keyset.keyset_id(), second.keyset_id());

        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database, &keys).await.unwrap();
        assert_eq!(all.len(), 2);
        assert!(!all[0].is_active());
        assert!(all[1].is_active());

        let crate::keysets::KeysByIdOutcome::Found(old_found) =
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id().get())
                .await
                .unwrap()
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
        let (max_id, _) = keys
            .derive_keyset(
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::DerivationIndex::new(
                    database::queries::keysets::DERIVATION_INDEX_MAX,
                )
                .unwrap(),
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .unwrap();
        let request = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            expected_active_keyset_id: max_id,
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

        setup
            .client
            .batch_execute(&format!(
                "DO $$
                 DECLARE
                   admin_id INT := (SELECT id FROM admin_users WHERE public_id = '{admin}');
                   at_base TIMESTAMPTZ := '2026-11-29 12:00:00+00';
                   attempt BIGINT;
                   idx INT;
                   ts TIMESTAMPTZ;
                 BEGIN
                   INSERT INTO keysets (
                     keyset_id, unit, derivation_index, input_fee_parts_per_thousand, created_at
                   ) VALUES (
                     decode('01' || lpad(to_hex(0), 64, '0'), 'hex'), 'sat', 0, 0, at_base
                   );
                   FOR idx IN 1..{max_idx} LOOP
                     ts := at_base + make_interval(secs => idx);
                     INSERT INTO admin_user_auth_attempts (
                       admin_user_id, kind, method, outcome, client_address, at
                     ) VALUES (
                       admin_id, 'rotate_keyset', 'password', 'succeeded', '203.0.113.7', ts
                     ) RETURNING id INTO attempt;
                     UPDATE keysets SET
                       deactivated_at = ts,
                       deactivated_by_admin_user_id = admin_id,
                       deactivated_by_attempt_id = attempt
                     WHERE unit = 'sat' AND derivation_index = idx - 1;
                     INSERT INTO keysets (
                       keyset_id, unit, derivation_index, input_fee_parts_per_thousand,
                       created_at, created_by_admin_user_id, created_by_attempt_id
                     ) VALUES (
                       CASE WHEN idx = {max_idx}
                         THEN decode('{max_id}', 'hex')
                         ELSE decode('01' || lpad(to_hex(idx), 64, '0'), 'hex')
                       END,
                       'sat', idx, 0, ts, admin_id, attempt
                     );
                   END LOOP;
                 END $$",
                admin = *first_admin.public_id,
                max_idx = database::queries::keysets::DERIVATION_INDEX_MAX,
                max_id = max_id,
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
    async fn two_rotations_of_the_same_active_keyset_at_once_rotate_only_once() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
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

        let pool_a = concurrent_pool(&setup);
        let pool_b = concurrent_pool(&setup);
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
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::new(50).unwrap(),
            expected_active_keyset_id: initial.keyset_id(),
        };
        let request_b = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::new(75).unwrap(),
            expected_active_keyset_id: initial.keyset_id(),
        };

        let (outcome_a, outcome_b) = tokio::join!(
            crate::keysets::rotate(
                &pool_a,
                &step_up_keys_a,
                &keys,
                &operator_a.token,
                password_proof(crate::admin_sessions::tests::NEW),
                request_a,
            ),
            crate::keysets::rotate(
                &pool_b,
                &step_up_keys_b,
                &keys,
                &operator_b.token,
                password_proof(crate::admin_sessions::tests::NEW),
                request_b,
            ),
        );

        let outcomes = [outcome_a.unwrap(), outcome_b.unwrap()];
        let rotated: Vec<_> = outcomes
            .iter()
            .filter_map(|outcome| match outcome {
                crate::keysets::RotateOutcome::Rotated(keyset) => Some(*keyset),
                _ => None,
            })
            .collect();
        let changed = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, crate::keysets::RotateOutcome::ActiveKeysetChanged))
            .count();
        assert_eq!((rotated.len(), changed), (1, 1), "{outcomes:?}");
        assert_eq!(rotated[0].derivation_index().get(), 1);

        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database, &keys).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all.iter().filter(|keyset| keyset.is_active()).count(), 1);
        assert_eq!(all[1].derivation_index().get(), 1);
        assert!(all[1].is_active());
    }

    #[tokio::test]
    async fn rotate_with_passkey_checks_challenge_records_attempt_and_advances_counter() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "operator@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;

        let mut authenticator =
            crate::admin_passkeys::tests::first_passkey(&setup, &operator.token, "YubiKey").await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_passkeys::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let request = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::new(50).unwrap(),
            expected_active_keyset_id: initial.keyset_id(),
        };

        let unissued = webauthn::Challenge::generate().unwrap();
        let missing = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            crate::admin_step_up::Proof::Passkey(crate::admin_step_up::PasskeyProof {
                asserted: crate::admin_passkeys::tests::asserted(&mut authenticator, &unissued),
                client_address: crate::admin_sessions::tests::client_address(),
            }),
            request,
        )
        .await
        .unwrap();
        assert_eq!(
            missing,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::NoChallenge,
            ))
        );

        let expired_proof =
            crate::admin_passkeys::tests::by_passkey(&setup, &operator.token, &mut authenticator)
                .await;
        setup.pass(std::time::Duration::from_mins(6));
        let expired = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            expired_proof,
            request,
        )
        .await
        .unwrap();
        assert_eq!(
            expired,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::ChallengeExpired,
            ))
        );

        let mut stranger = crate::admin_passkeys::tests::authenticator();
        let wrong_proof =
            crate::admin_passkeys::tests::by_passkey(&setup, &operator.token, &mut stranger).await;
        let wrong = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            wrong_proof,
            request,
        )
        .await
        .unwrap();
        assert_eq!(
            wrong,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::WrongPasskey,
            ))
        );
        assert_eq!(
            crate::admin_passkeys::tests::last_attempt(&setup).await,
            "rotate_keyset passkey wrong_passkey"
        );

        let counter_before: i64 = setup
            .client
            .query_one("SELECT counter FROM admin_user_passkeys WHERE removed_at IS NULL", &[])
            .await
            .unwrap()
            .get(0);
        let valid_proof =
            crate::admin_passkeys::tests::by_passkey(&setup, &operator.token, &mut authenticator)
                .await;
        let rotated = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            valid_proof,
            request,
        )
        .await
        .unwrap();
        let crate::keysets::RotateOutcome::Rotated(second) = rotated else {
            panic!("expected Rotated, got {rotated:?}");
        };
        assert_eq!(second.derivation_index().get(), 1);
        assert_eq!(
            crate::admin_passkeys::tests::last_attempt(&setup).await,
            "rotate_keyset passkey succeeded"
        );
        let counter_after: i64 = setup
            .client
            .query_one("SELECT counter FROM admin_user_passkeys WHERE removed_at IS NULL", &[])
            .await
            .unwrap()
            .get(0);
        assert!(counter_after > counter_before, "{counter_after} <= {counter_before}");
    }

    #[tokio::test]
    async fn rotate_with_totp_spends_code_and_locks_out_after_repeated_failures() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "operator@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let secret = crate::admin_passkeys::tests::totp_on(&setup, &operator.token).await;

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
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::new(25).unwrap(),
            expected_active_keyset_id: initial.keyset_id(),
        };

        let missing_code = crate::keysets::rotate(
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
            missing_code,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::WrongCredentials,
            ))
        );

        let credentials = crate::admin_passkeys::tests::by_code(&setup, &secret);
        let step = crate::admin_totp::tests::now_step(&setup);
        let same_code = totp::testing::code(&secret, step);
        let rotated = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            crate::admin_step_up::Proof::Password(credentials),
            request,
        )
        .await
        .unwrap();
        let crate::keysets::RotateOutcome::Rotated(second) = rotated else {
            panic!("expected Rotated, got {rotated:?}");
        };
        assert_eq!(second.derivation_index().get(), 1);

        let next_request = crate::keysets::Rotate {
            unit: database::queries::keysets::MintUnit::Sat,
            input_fee_parts_per_thousand:
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            expected_active_keyset_id: second.keyset_id(),
        };
        let replayed = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            crate::admin_step_up::Proof::Password(crate::admin_passkeys::tests::credentials(
                crate::admin_sessions::tests::NEW,
                crate::admin_totp::Offered::Totp(same_code),
            )),
            next_request,
        )
        .await
        .unwrap();
        assert_eq!(
            replayed,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::WrongCredentials,
            ))
        );

        for _ in 1..database::queries::admin_user_auth_attempts::FAILURES_TO_LOCK_OUT {
            let wrong = crate::keysets::rotate(
                &setup.database,
                &step_up_keys,
                &keys,
                &operator.token,
                password_proof("not-the-operators-password-1"),
                next_request,
            )
            .await
            .unwrap();
            assert_eq!(
                wrong,
                crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                    crate::admin_step_up::Refused::WrongCredentials,
                ))
            );
        }

        let fresh_credentials = crate::admin_passkeys::tests::by_code(&setup, &secret);
        let locked = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            crate::admin_step_up::Proof::Password(fresh_credentials),
            next_request,
        )
        .await
        .unwrap();
        assert_eq!(
            locked,
            crate::keysets::RotateOutcome::Refused(crate::admin_permissions::Refused::StepUp(
                crate::admin_step_up::Refused::LockedOut,
            ))
        );
    }

    #[tokio::test]
    async fn metadata_cache_is_monotonic_and_supersedes_older_active_entries() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let (found, missing) = keys.cached_metadata(&[initial.keyset_id()]);
        assert_eq!(
            found.get(&initial.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(initial))
        );
        assert_eq!(missing, Vec::new());

        let (empty_rows, empty_missing_rows) = keys.cached_metadata_by_row_ids(&[]);
        assert!(empty_rows.is_empty());
        assert_eq!(empty_missing_rows, Vec::new());

        let (found_rows, missing_rows) = keys.cached_metadata_by_row_ids(&[initial.id()]);
        assert_eq!(
            found_rows.get(&initial.id()),
            Some(&crate::keysets::CachedKeyset::Active(initial))
        );
        assert_eq!(missing_rows, Vec::new());

        let cold_rows = mint_keys();
        let (cold_found_rows, cold_missing_rows) =
            cold_rows.cached_metadata_by_row_ids(&[initial.id()]);
        assert!(cold_found_rows.is_empty());
        assert_eq!(cold_missing_rows, vec![initial.id()]);

        let cold_active = mint_keys();
        let crate::keysets::ActiveKeysOutcome::Found(active) =
            crate::keysets::active_keys(&setup.database, &cold_active).await.unwrap();
        assert_eq!(active.len(), 1);
        let (found_active, missing_active) = cold_active.cached_metadata(&[initial.keyset_id()]);
        assert_eq!(
            found_active.get(&initial.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(initial))
        );
        assert_eq!(missing_active, Vec::new());

        let cold_by_id = mint_keys();
        let crate::keysets::KeysByIdOutcome::Found(_) =
            crate::keysets::keys_by_id(&setup.database, &cold_by_id, initial.keyset_id().get())
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        let (found_by_id, missing_by_id) = cold_by_id.cached_metadata(&[initial.keyset_id()]);
        assert_eq!(
            found_by_id.get(&initial.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(initial))
        );
        assert_eq!(missing_by_id, Vec::new());

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "cache-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let (after_rotate, missing_after) =
            keys.cached_metadata(&[initial.keyset_id(), second.keyset_id()]);
        assert_eq!(missing_after, Vec::new());
        assert!(matches!(
            after_rotate.get(&initial.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));
        assert_eq!(
            after_rotate.get(&second.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(second))
        );

        keys.cache_metadata(&[database::queries::keysets::Keyset::Active(initial)]);
        let (still_inactive, _) = keys.cached_metadata(&[initial.keyset_id()]);
        assert!(matches!(
            still_inactive.get(&initial.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));

        keys.mark_inactive_metadata(second.keyset_id());
        keys.cache_metadata(&[database::queries::keysets::Keyset::Active(second)]);
        let (after_mark, missing_mark) =
            keys.cached_metadata(&[initial.keyset_id(), second.keyset_id()]);
        assert_eq!(missing_mark, Vec::new());
        assert!(matches!(
            after_mark.get(&initial.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));
        assert!(matches!(
            after_mark.get(&second.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));

        cold_active.cache_metadata(&[database::queries::keysets::Keyset::Active(second)]);
        let (superseded, missing_superseded) =
            cold_active.cached_metadata(&[initial.keyset_id(), second.keyset_id()]);
        assert_eq!(missing_superseded, Vec::new());
        assert!(matches!(
            superseded.get(&initial.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));
        assert_eq!(
            superseded.get(&second.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(second))
        );

        let reverse_order = mint_keys();
        reverse_order.cache_metadata(&[database::queries::keysets::Keyset::Active(second)]);
        reverse_order.cache_metadata(&[database::queries::keysets::Keyset::Active(initial)]);
        let (reconciled, missing_reconciled) =
            reverse_order.cached_metadata(&[initial.keyset_id(), second.keyset_id()]);
        assert_eq!(missing_reconciled, Vec::new());
        assert!(matches!(
            reconciled.get(&initial.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));
        assert_eq!(
            reconciled.get(&second.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(second))
        );
    }

    #[tokio::test]
    async fn list_for_admin_enforces_session_and_permission() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let boot = crate::keysets::boot(&setup.database, &keys).await.unwrap();
        assert!(matches!(boot, crate::keysets::BootOutcome::CreatedInitial(_)));

        let unauthed = crate::admin_sessions::Token::generate().unwrap();
        assert_eq!(
            crate::keysets::list_for_admin(&setup.database, &unauthed).await.unwrap(),
            crate::keysets::AdminListOutcome::NoSession,
        );

        let token = setup.signed_in(setup.password.expose()).await.token;
        assert_eq!(
            crate::keysets::list_for_admin(&setup.database, &token).await.unwrap(),
            crate::keysets::AdminListOutcome::MustChangePassword,
        );

        *setup.clock.lock().unwrap() += time::Duration::seconds(1);
        let changed = setup
            .change_with(
                &token,
                setup.password.expose(),
                crate::admin_totp::Offered::Nothing,
                crate::admin_sessions::tests::NEW,
            )
            .await;
        assert!(matches!(changed, crate::admin_sessions::ChangePasswordOutcome::Changed));

        assert_eq!(
            crate::keysets::list_for_admin(&setup.database, &token).await.unwrap(),
            crate::keysets::AdminListOutcome::Forbidden,
        );

        setup
            .client
            .execute(
                "INSERT INTO admin_user_permissions (admin_user_id, method, granted_at) \
                 SELECT id, '/serialmint.admin.v1.AdminService/ListKeysets', \
                        '2020-01-01T00:00:00Z'::timestamptz \
                 FROM admin_users",
                &[],
            )
            .await
            .unwrap();

        let crate::keysets::AdminListOutcome::Listed(listed) =
            crate::keysets::list_for_admin(&setup.database, &token).await.unwrap()
        else {
            panic!("expected Listed");
        };
        assert_eq!(listed.len(), 1);
        assert!(listed[0].is_active());
    }

    #[tokio::test]
    async fn warm_active_keys_and_keys_by_id_use_zero_database_queries_and_handle_invalidation() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let crate::keysets::ActiveKeysOutcome::Found(warm_active) = database::within(
            database::Budget::of(0),
            crate::keysets::active_keys(&setup.database, &keys),
        )
        .await
        .unwrap();
        assert_eq!(warm_active.len(), 1);
        assert_eq!(warm_active[0].keyset, initial);

        let crate::keysets::KeysByIdOutcome::Found(warm_by_id) = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert_eq!(warm_by_id.keyset, database::queries::keysets::Keyset::Active(initial));

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "warm-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let crate::keysets::ActiveKeysOutcome::Found(rotated_active) = database::within(
            database::Budget::of(0),
            crate::keysets::active_keys(&setup.database, &keys),
        )
        .await
        .unwrap();
        assert_eq!(rotated_active.len(), 1);
        assert_eq!(rotated_active[0].keyset, second);

        let crate::keysets::KeysByIdOutcome::Found(rotated_inactive) = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert!(!rotated_inactive.keyset.is_active());
        assert!(rotated_inactive.keyset.deactivated_at().is_some());

        let follower = mint_keys();
        let crate::keysets::ActiveKeysOutcome::Found(follower_initial) = database::within(
            database::Budget::of(1),
            crate::keysets::active_keys(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(follower_initial[0].keyset, second);

        let crate::keysets::RotateOutcome::Rotated(third) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: second.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        follower.mark_inactive_metadata(second.keyset_id());
        assert!(!follower.active_metadata_is_fresh());

        let crate::keysets::KeysByIdOutcome::Found(demoted_loaded) = database::within(
            database::Budget::of(1),
            crate::keysets::keys_by_id(&setup.database, &follower, second.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert!(!demoted_loaded.keyset.is_active());
        assert!(demoted_loaded.keyset.deactivated_at().is_some());
        assert!(!follower.active_metadata_is_fresh());

        let crate::keysets::KeysByIdOutcome::Found(demoted_cached) = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &follower, second.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert_eq!(demoted_cached.keyset, demoted_loaded.keyset);

        let crate::keysets::ActiveKeysOutcome::Found(refreshed) = database::within(
            database::Budget::of(1),
            crate::keysets::active_keys(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].keyset, third);

        let crate::keysets::ActiveKeysOutcome::Found(refreshed_cached) = database::within(
            database::Budget::of(0),
            crate::keysets::active_keys(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(refreshed_cached.len(), 1);
        assert_eq!(refreshed_cached[0].keyset, third);
    }

    #[tokio::test]
    async fn follower_picks_up_rotation_after_active_metadata_ttl_expires() {
        let setup = crate::admin_sessions::tests::setup().await;
        tokio::time::pause();

        let leader = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &leader).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let follower = mint_keys();
        let booted = crate::keysets::boot(&setup.database, &follower).await.unwrap();
        assert_eq!(booted, crate::keysets::BootOutcome::Verified { count: 1 });

        let follower_by_id = mint_keys();
        let booted_by_id = crate::keysets::boot(&setup.database, &follower_by_id).await.unwrap();
        assert_eq!(booted_by_id, crate::keysets::BootOutcome::Verified { count: 1 });

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "ttl-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &leader,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let crate::keysets::ActiveKeysOutcome::Found(before_expiry) = database::within(
            database::Budget::of(0),
            crate::keysets::active_keys(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(before_expiry.len(), 1);
        assert_eq!(before_expiry[0].keyset, initial);

        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;

        let crate::keysets::ActiveKeysOutcome::Found(after_expiry) = database::within(
            database::Budget::of(1),
            crate::keysets::active_keys(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(after_expiry.len(), 1);
        assert_eq!(after_expiry[0].keyset, second);

        let crate::keysets::ActiveKeysOutcome::Found(warm_after_expiry) = database::within(
            database::Budget::of(0),
            crate::keysets::active_keys(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(warm_after_expiry[0].keyset, second);

        let crate::keysets::KeysByIdOutcome::Found(stale_turned_inactive) = database::within(
            database::Budget::of(1),
            crate::keysets::keys_by_id(&setup.database, &follower_by_id, initial.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert!(!stale_turned_inactive.keyset.is_active());

        let crate::keysets::KeysByIdOutcome::Found(new_active_loaded) = database::within(
            database::Budget::of(1),
            crate::keysets::keys_by_id(&setup.database, &follower_by_id, second.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert_eq!(new_active_loaded.keyset, database::queries::keysets::Keyset::Active(second));

        let crate::keysets::KeysByIdOutcome::Found(new_active_cached) = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &follower_by_id, second.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert_eq!(new_active_cached.keyset, database::queries::keysets::Keyset::Active(second));

        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;

        let crate::keysets::KeysByIdOutcome::Found(deactivated_permanent) = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &follower_by_id, initial.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert_eq!(deactivated_permanent.keyset, stale_turned_inactive.keyset);
    }

    #[tokio::test]
    async fn no_op_cache_metadata_succeeds_while_metadata_read_guard_is_held() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "lock-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };
        let crate::keysets::RotateOutcome::Rotated(third) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: second.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database, &keys).await.unwrap();
        assert_eq!(all.len(), 3);

        let read_guard = keys.metadata.read().unwrap();
        keys.cache_metadata(&[]);
        keys.cache_metadata(&[database::queries::keysets::Keyset::Active(third)]);
        keys.cache_metadata(&all);
        keys.cache_metadata(&[database::queries::keysets::Keyset::Active(initial)]);
        drop(read_guard);

        let crate::keysets::KeysByIdOutcome::Found(cached_deactivated) = database::within(
            database::Budget::of(0),
            crate::keysets::keys_by_id(&setup.database, &keys, initial.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert!(!cached_deactivated.keyset.is_active());
        assert!(cached_deactivated.keyset.deactivated_at().is_some());
    }

    #[tokio::test]
    async fn active_freshness_rejects_stale_reads_and_clears_on_deactivation() {
        let setup = crate::admin_sessions::tests::setup().await;
        tokio::time::pause();

        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "race-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };
        let crate::keysets::ListOutcome::Listed(all) =
            crate::keysets::list(&setup.database, &keys).await.unwrap();
        let initial_deactivated = all[0];
        assert!(!initial_deactivated.is_active());

        let deactivated_observer = mint_keys();
        let initial_read = deactivated_observer.begin_active_read();
        deactivated_observer.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(initial)],
            initial_read,
        );
        assert!(deactivated_observer.active_metadata_is_fresh());
        deactivated_observer.cache_metadata(&[initial_deactivated]);
        assert!(!deactivated_observer.active_metadata_is_fresh());

        let stale_epoch_cache = mint_keys();
        let before_invalidation = stale_epoch_cache.begin_active_read();
        stale_epoch_cache.mark_inactive_metadata(initial.keyset_id());
        stale_epoch_cache.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(second)],
            before_invalidation,
        );
        assert!(!stale_epoch_cache.active_metadata_is_fresh());

        let superseded_cache = mint_keys();
        let second_read = superseded_cache.begin_active_read();
        superseded_cache.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(second)],
            second_read,
        );
        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;
        assert!(!superseded_cache.active_metadata_is_fresh());
        let same_epoch_read = superseded_cache.begin_active_read();
        superseded_cache.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(initial)],
            same_epoch_read,
        );
        assert!(!superseded_cache.active_metadata_is_fresh());

        let monotonic_cache = mint_keys();
        let older_read = monotonic_cache.begin_active_read();
        tokio::time::advance(std::time::Duration::from_secs(3)).await;
        let newer_read = monotonic_cache.begin_active_read();
        monotonic_cache.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(second)],
            newer_read,
        );
        monotonic_cache.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(second)],
            older_read,
        );
        tokio::time::advance(std::time::Duration::from_secs(3)).await;
        assert!(monotonic_cache.active_metadata_is_fresh());

        let slow_read_cache = mint_keys();
        let slow_read = slow_read_cache.begin_active_read();
        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;
        slow_read_cache.cache_metadata_and_refresh_active(
            &[database::queries::keysets::Keyset::Active(second)],
            slow_read,
        );
        assert!(!slow_read_cache.active_metadata_is_fresh());
    }

    #[tokio::test]
    async fn warm_list_uses_zero_database_queries_preserves_order_and_handles_partial_cache() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        assert!(keys.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(after_boot) =
            database::within(database::Budget::of(0), crate::keysets::list(&setup.database, &keys))
                .await
                .unwrap();
        assert_eq!(after_boot, vec![database::queries::keysets::Keyset::Active(initial)]);

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "list-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };
        let crate::keysets::RotateOutcome::Rotated(third) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: second.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let crate::keysets::ListOutcome::Listed(after_rotate) =
            database::within(database::Budget::of(0), crate::keysets::list(&setup.database, &keys))
                .await
                .unwrap();
        assert_eq!(after_rotate.len(), 3);
        assert_eq!(after_rotate[0].keyset_id(), initial.keyset_id());
        assert_eq!(after_rotate[1].keyset_id(), second.keyset_id());
        assert_eq!(after_rotate[2].keyset_id(), third.keyset_id());
        assert!(!after_rotate[0].is_active());
        assert!(!after_rotate[1].is_active());
        assert!(after_rotate[2].is_active());
        assert!(*after_rotate[0].id() < *after_rotate[1].id());
        assert!(*after_rotate[1].id() < *after_rotate[2].id());

        let cold_list = mint_keys();
        assert!(!cold_list.list_metadata_is_fresh());
        let crate::keysets::ListOutcome::Listed(loaded_cold) = database::within(
            database::Budget::of(1),
            crate::keysets::list(&setup.database, &cold_list),
        )
        .await
        .unwrap();
        assert_eq!(loaded_cold, after_rotate);
        assert!(cold_list.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(warm_cold) = database::within(
            database::Budget::of(0),
            crate::keysets::list(&setup.database, &cold_list),
        )
        .await
        .unwrap();
        assert_eq!(warm_cold, after_rotate);

        let partial = mint_keys();
        let crate::keysets::ActiveKeysOutcome::Found(active_only) = database::within(
            database::Budget::of(1),
            crate::keysets::active_keys(&setup.database, &partial),
        )
        .await
        .unwrap();
        assert_eq!(active_only.len(), 1);
        assert_eq!(active_only[0].keyset, third);
        assert!(partial.active_metadata_is_fresh());
        assert!(!partial.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(from_partial) = database::within(
            database::Budget::of(1),
            crate::keysets::list(&setup.database, &partial),
        )
        .await
        .unwrap();
        assert_eq!(from_partial, after_rotate);
        assert!(partial.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(warm_partial) = database::within(
            database::Budget::of(0),
            crate::keysets::list(&setup.database, &partial),
        )
        .await
        .unwrap();
        assert_eq!(warm_partial, after_rotate);

        let cold_rotator = mint_keys();
        let crate::keysets::RotateOutcome::Rotated(fourth) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &cold_rotator,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: third.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };
        assert!(cold_rotator.active_metadata_is_fresh());
        assert!(!cold_rotator.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(all_four) = database::within(
            database::Budget::of(1),
            crate::keysets::list(&setup.database, &cold_rotator),
        )
        .await
        .unwrap();
        assert_eq!(all_four.len(), 4);
        assert_eq!(all_four[3], database::queries::keysets::Keyset::Active(fourth));
    }

    #[tokio::test]
    async fn follower_list_picks_up_rotation_after_ttl_expires_and_rejects_stale_epochs() {
        let setup = crate::admin_sessions::tests::setup().await;
        tokio::time::pause();

        let leader = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &leader).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let follower = mint_keys();
        let booted = crate::keysets::boot(&setup.database, &follower).await.unwrap();
        assert_eq!(booted, crate::keysets::BootOutcome::Verified { count: 1 });
        assert!(follower.list_metadata_is_fresh());

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator =
            crate::admin_permissions::tests::other(&setup, "list-ttl-op@example.com").await;
        grant_rotate(&setup, &first_admin, operator.public_id).await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &leader,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let crate::keysets::ListOutcome::Listed(before_expiry) = database::within(
            database::Budget::of(0),
            crate::keysets::list(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(before_expiry, vec![database::queries::keysets::Keyset::Active(initial)]);

        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;
        assert!(!follower.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(after_expiry) = database::within(
            database::Budget::of(1),
            crate::keysets::list(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(after_expiry.len(), 2);
        assert!(!after_expiry[0].is_active());
        assert_eq!(after_expiry[1], database::queries::keysets::Keyset::Active(second));

        let crate::keysets::ListOutcome::Listed(warm_after_expiry) = database::within(
            database::Budget::of(0),
            crate::keysets::list(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(warm_after_expiry, after_expiry);

        let crate::keysets::RotateOutcome::Rotated(third) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &leader,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: second.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let crate::keysets::KeysByIdOutcome::Found(seen_third) = database::within(
            database::Budget::of(1),
            crate::keysets::keys_by_id(&setup.database, &follower, third.keyset_id().get()),
        )
        .await
        .unwrap() else {
            panic!("expected Found");
        };
        assert_eq!(seen_third.keyset, database::queries::keysets::Keyset::Active(third));
        assert!(!follower.list_metadata_is_fresh());

        let crate::keysets::ListOutcome::Listed(all_three) = database::within(
            database::Budget::of(1),
            crate::keysets::list(&setup.database, &follower),
        )
        .await
        .unwrap();
        assert_eq!(all_three.len(), 3);
        assert!(follower.list_metadata_is_fresh());

        let stale_epoch_read = follower.begin_active_read();
        follower.mark_inactive_metadata(third.keyset_id());
        assert!(!follower.list_metadata_is_fresh());
        follower.cache_metadata_and_refresh_list(&all_three, stale_epoch_read);
        assert!(!follower.list_metadata_is_fresh());

        let deactivated_observer = mint_keys();
        let initial_read = deactivated_observer.begin_active_read();
        deactivated_observer.cache_metadata_and_refresh_list(
            &[database::queries::keysets::Keyset::Active(initial)],
            initial_read,
        );
        assert!(deactivated_observer.list_metadata_is_fresh());
        deactivated_observer.cache_metadata(&[all_three[0]]);
        assert!(!deactivated_observer.list_metadata_is_fresh());

        let superseded_cache = mint_keys();
        let full_read = superseded_cache.begin_active_read();
        superseded_cache.cache_metadata_and_refresh_list(&all_three, full_read);
        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;
        assert!(!superseded_cache.list_metadata_is_fresh());
        let same_epoch_read = superseded_cache.begin_active_read();
        superseded_cache.cache_metadata_and_refresh_list(
            &[database::queries::keysets::Keyset::Active(initial)],
            same_epoch_read,
        );
        assert!(!superseded_cache.list_metadata_is_fresh());

        let monotonic_cache = mint_keys();
        let older_read = monotonic_cache.begin_active_read();
        tokio::time::advance(std::time::Duration::from_secs(3)).await;
        let newer_read = monotonic_cache.begin_active_read();
        monotonic_cache.cache_metadata_and_refresh_list(&all_three, newer_read);
        monotonic_cache.cache_metadata_and_refresh_list(&all_three, older_read);
        tokio::time::advance(std::time::Duration::from_secs(3)).await;
        assert!(monotonic_cache.list_metadata_is_fresh());

        let partial_unseen_cache = mint_keys();
        let active_third_read = partial_unseen_cache.begin_active_read();
        partial_unseen_cache.cache_metadata_and_refresh_list(
            &[database::queries::keysets::Keyset::Active(third)],
            active_third_read,
        );
        assert!(partial_unseen_cache.list_metadata_is_fresh());
        partial_unseen_cache.cache_metadata(&[all_three[0]]);
        assert!(!partial_unseen_cache.list_metadata_is_fresh());

        let preserve_cache = mint_keys();
        let preserve_initial_read = preserve_cache.begin_active_read();
        preserve_cache.cache_metadata_and_refresh_list(
            &[database::queries::keysets::Keyset::Active(initial)],
            preserve_initial_read,
        );
        tokio::time::advance(std::time::Duration::from_secs(3)).await;
        let preserve_rotate_read = preserve_cache.begin_active_read();
        preserve_cache.cache_metadata_and_preserve_list(
            &[all_three[0], database::queries::keysets::Keyset::Active(second)],
            preserve_rotate_read,
        );
        tokio::time::advance(std::time::Duration::from_secs(3)).await;
        assert!(preserve_cache.list_metadata_is_fresh());

        let slow_read_cache = mint_keys();
        let slow_read = slow_read_cache.begin_active_read();
        tokio::time::advance(crate::keysets::ACTIVE_METADATA_AGE_MAX).await;
        slow_read_cache.cache_metadata_and_refresh_list(&all_three, slow_read);
        assert!(!slow_read_cache.list_metadata_is_fresh());
    }
}
