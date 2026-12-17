use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const DERIVATION_INDEX_MAX: u32 = 999;

pub const INPUT_FEE_PARTS_PER_THOUSAND_MAX: u32 = 100_000;

pub const KEYSET_COUNT_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const KEYSET_COUNT_MAX_USIZE: usize = 1000;

#[expect(
    clippy::as_conversions,
    reason = "a u32, a usize and a u16 to a u64, which widen, as `From` isn't const"
)]
const _: () = assert!(
    (DERIVATION_INDEX_MAX as u64 + 1) * (MintUnit::ALL.len() as u64)
        <= KEYSET_COUNT_MAX.get() as u64
);
#[expect(
    clippy::as_conversions,
    reason = "KEYSET_COUNT_MAX is 1000, which fits in usize on every target; `From` isn't const"
)]
const _: () = assert!(KEYSET_COUNT_MAX.get() as usize == KEYSET_COUNT_MAX_USIZE);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotV2KeysetId;

impl std::fmt::Display for NotV2KeysetId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("keyset id must be a v2 keyset id")
    }
}

impl std::error::Error for NotV2KeysetId {}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::CashuKeysetId)]
pub struct KeysetIdV2(cashu::KeysetId);

impl KeysetIdV2 {
    #[must_use]
    pub const fn get(self) -> cashu::KeysetId {
        self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        self.0.to_hex()
    }
}

impl TryFrom<cashu::KeysetId> for KeysetIdV2 {
    type Error = NotV2KeysetId;

    fn try_from(keyset_id: cashu::KeysetId) -> Result<Self, Self::Error> {
        match keyset_id.version() {
            cashu::KeysetIdVersion::V2 => Ok(Self(keyset_id)),
            cashu::KeysetIdVersion::V1 => Err(NotV2KeysetId),
        }
    }
}

impl From<KeysetIdV2> for cashu::KeysetId {
    fn from(keyset_id: KeysetIdV2) -> Self {
        keyset_id.0
    }
}

impl std::fmt::Display for KeysetIdV2 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

crate::types::sql::delegate_to_sql!(
    KeysetIdV2 as crate::schema::sql_types::CashuKeysetId => Binary,
    |value| value.0.as_bytes(),
);

crate::types::sql::delegate_from_sql!(
    KeysetIdV2 as crate::schema::sql_types::CashuKeysetId => Binary(Vec<u8>),
    |raw| {
        let keyset_id = cashu::KeysetId::from_bytes(&raw)
            .map_err(|error| format!("a cashu_keyset_id that is invalid: {error}"))?;
        Self::try_from(keyset_id)
            .map_err(|error| format!("a stored keyset id that is invalid: {error}").into())
    },
);

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::MintUnit)]
pub enum MintUnit {
    Sat,
}

impl MintUnit {
    pub const ALL: [Self; 1] = [Self::Sat];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sat => "sat",
        }
    }
}

impl std::fmt::Display for MintUnit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownMintUnit;

impl std::fmt::Display for UnknownMintUnit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("unit must be sat")
    }
}

impl std::error::Error for UnknownMintUnit {}

impl std::str::FromStr for MintUnit {
    type Err = UnknownMintUnit;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "sat" => Ok(Self::Sat),
            _ => Err(UnknownMintUnit),
        }
    }
}

crate::types::sql::enum_to_sql!(MintUnit as crate::schema::sql_types::MintUnit, |unit| unit
    .as_str(),);

crate::types::sql::delegate_from_sql!(
    MintUnit as crate::schema::sql_types::MintUnit => Text(String),
    |text| text.parse().map_err(|error| format!("a mint_unit that is invalid: {error}").into()),
);

macro_rules! bounded_u32 {
    (
        $name:ident,
        error: $error:ident,
        max: $max:ident,
        field: $field:literal,
        sql_type: $sql_type:path,
        domain: $domain:literal $(,)?
    ) => {
        const _: () = assert!($max <= i32::MAX.unsigned_abs());

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $error {
            pub value: u32,
        }

        impl std::fmt::Display for $error {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(formatter, concat!($field, " {} exceeds maximum {}"), self.value, $max)
            }
        }

        impl std::error::Error for $error {}

        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            diesel::expression::AsExpression,
            diesel::deserialize::FromSqlRow,
        )]
        #[diesel(sql_type = $sql_type)]
        pub struct $name(u32);

        impl $name {
            pub const fn new(value: u32) -> Result<Self, $error> {
                if value <= $max { Ok(Self(value)) } else { Err($error { value }) }
            }

            #[must_use]
            pub const fn get(self) -> u32 {
                self.0
            }
        }

        crate::types::sql::delegate_to_sql!(
            $name as $sql_type => Integer,
            |value| &i32::try_from(value.0)
                .unwrap_or_else(|_| unreachable!(concat!(stringify!($max), " fits in i32"))),
        );

        crate::types::sql::delegate_from_sql!(
            $name as $sql_type => Integer(i32),
            |raw| {
                let value = u32::try_from(raw)
                    .map_err(|_| format!(concat!("a ", $domain, " that is negative: {}"), raw))?;
                Self::new(value).map_err(|error| {
                    format!(concat!("a ", $domain, " that is invalid: {}"), error).into()
                })
            },
        );
    };
}

bounded_u32! {
    DerivationIndex,
    error: DerivationIndexOutOfRange,
    max: DERIVATION_INDEX_MAX,
    field: "derivation_index",
    sql_type: crate::schema::sql_types::KeysetDerivationIndex,
    domain: "keyset_derivation_index",
}

impl DerivationIndex {
    pub const INITIAL: Self = Self(0);

    #[must_use]
    pub const fn next(self) -> Option<RotatedDerivationIndex> {
        if self.0 < DERIVATION_INDEX_MAX { Some(RotatedDerivationIndex(self.0 + 1)) } else { None }
    }
}

impl std::fmt::Display for DerivationIndex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RotatedDerivationIndex(u32);

impl RotatedDerivationIndex {
    pub const fn new(value: u32) -> Result<Self, DerivationIndexOutOfRange> {
        if value >= 1 && value <= DERIVATION_INDEX_MAX {
            Ok(Self(value))
        } else {
            Err(DerivationIndexOutOfRange { value })
        }
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    #[must_use]
    pub const fn as_derivation_index(self) -> DerivationIndex {
        DerivationIndex(self.0)
    }
}

impl From<RotatedDerivationIndex> for DerivationIndex {
    fn from(index: RotatedDerivationIndex) -> Self {
        index.as_derivation_index()
    }
}

bounded_u32! {
    InputFeePartsPerThousand,
    error: InputFeeOutOfRange,
    max: INPUT_FEE_PARTS_PER_THOUSAND_MAX,
    field: "input_fee_parts_per_thousand",
    sql_type: crate::schema::sql_types::KeysetInputFeePartsPerThousand,
    domain: "keyset_input_fee_parts_per_thousand",
}

impl InputFeePartsPerThousand {
    pub const ZERO: Self = Self(0);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeysetCore {
    id: crate::types::KeysetRowId,
    cashu_id: KeysetIdV2,
    unit: MintUnit,
    derivation_index: DerivationIndex,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    created_at: time::OffsetDateTime,
}

macro_rules! keyset_core_accessors {
    ($self:ident => $core:expr) => {
        #[must_use]
        pub const fn id(&$self) -> crate::types::KeysetRowId {
            $core.id
        }

        #[must_use]
        pub const fn keyset_id(&$self) -> KeysetIdV2 {
            $core.cashu_id
        }

        #[must_use]
        pub const fn unit(&$self) -> MintUnit {
            $core.unit
        }

        #[must_use]
        pub const fn derivation_index(&$self) -> DerivationIndex {
            $core.derivation_index
        }

        #[must_use]
        pub const fn input_fee_parts_per_thousand(&$self) -> InputFeePartsPerThousand {
            $core.input_fee_parts_per_thousand
        }

        #[must_use]
        pub const fn created_at(&$self) -> time::OffsetDateTime {
            $core.created_at
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveKeyset {
    core: KeysetCore,
}

impl ActiveKeyset {
    keyset_core_accessors!(self => self.core);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeactivatedKeyset {
    core: KeysetCore,
    deactivated_at: time::OffsetDateTime,
}

impl DeactivatedKeyset {
    keyset_core_accessors!(self => self.core);

    #[must_use]
    pub const fn deactivated_at(&self) -> time::OffsetDateTime {
        self.deactivated_at
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyset {
    Active(ActiveKeyset),
    Deactivated(DeactivatedKeyset),
}

impl From<ActiveKeyset> for Keyset {
    fn from(active: ActiveKeyset) -> Self {
        Self::Active(active)
    }
}

impl Keyset {
    const fn core(&self) -> &KeysetCore {
        match self {
            Self::Active(active) => &active.core,
            Self::Deactivated(deactivated) => &deactivated.core,
        }
    }

    keyset_core_accessors!(self => self.core());

    #[must_use]
    pub const fn deactivated_at(&self) -> Option<time::OffsetDateTime> {
        match self {
            Self::Active(_) => None,
            Self::Deactivated(deactivated) => Some(deactivated.deactivated_at),
        }
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Active(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotatedKeyset {
    pub deactivated: DeactivatedKeyset,
    pub active: ActiveKeyset,
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::keysets, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::KeysetRowId,
    keyset_id: KeysetIdV2,
    unit: MintUnit,
    derivation_index: DerivationIndex,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    created_at: time::OffsetDateTime,
    deactivated_at: Option<time::OffsetDateTime>,
    active: Option<crate::types::Tautology>,
}

impl Row {
    fn into_keyset(self) -> Keyset {
        let Self {
            id,
            keyset_id,
            unit,
            derivation_index,
            input_fee_parts_per_thousand,
            created_at,
            deactivated_at,
            active,
        } = self;
        let core = KeysetCore {
            id,
            cashu_id: keyset_id,
            unit,
            derivation_index,
            input_fee_parts_per_thousand,
            created_at,
        };
        match (deactivated_at, active) {
            (None, Some(_)) => Keyset::Active(ActiveKeyset { core }),
            (Some(deactivated_at), None) => {
                assert!(deactivated_at >= core.created_at, "keysets_deactivated_after_created");
                Keyset::Deactivated(DeactivatedKeyset { core, deactivated_at })
            },
            (None, None) | (Some(_), Some(_)) => {
                unreachable!("active is generated from deactivated_at IS NULL")
            },
        }
    }

    fn into_active(self) -> ActiveKeyset {
        let Keyset::Active(active) = self.into_keyset() else {
            unreachable!("active keyset query returns active rows");
        };
        active
    }
}

fn assert_at_most_one_active_per_unit(keysets: &[Keyset]) {
    for unit in MintUnit::ALL {
        assert!(
            keysets.iter().filter(|keyset| keyset.unit() == unit && keyset.is_active()).count()
                <= 1,
            "keysets_one_active_per_unit: {unit}"
        );
    }
}

pub async fn list(connection: &mut crate::ReadConnection<'_>) -> Result<Vec<Keyset>, crate::Error> {
    let rows: Vec<Row> = crate::schema::keysets::table
        .order(crate::schema::keysets::id.asc())
        .select(Row::as_select())
        .load_at_most(connection, KEYSET_COUNT_MAX.get())
        .await?;
    let keysets: Vec<Keyset> = rows.into_iter().map(Row::into_keyset).collect();
    assert_at_most_one_active_per_unit(&keysets);
    Ok(keysets)
}

pub async fn list_active(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Vec<ActiveKeyset>, crate::Error> {
    let rows: Vec<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::active.is_not_null())
        .order(crate::schema::keysets::id.asc())
        .select(Row::as_select())
        .load_at_most(connection, KEYSET_COUNT_MAX.get())
        .await?;
    let keysets: Vec<ActiveKeyset> = rows.into_iter().map(Row::into_active).collect();
    assert!(keysets.len() <= MintUnit::ALL.len(), "keysets_one_active_per_unit");
    for (index, keyset) in keysets.iter().enumerate() {
        assert!(
            keysets[..index].iter().all(|earlier| earlier.core.unit != keyset.core.unit),
            "keysets_one_active_per_unit: {}",
            keyset.core.unit
        );
    }
    Ok(keysets)
}

pub async fn find_by_keyset_id(
    connection: &mut crate::ReadConnection<'_>,
    keyset_id: KeysetIdV2,
) -> Result<Option<Keyset>, crate::Error> {
    let row: Option<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::keyset_id.eq(keyset_id))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    let keyset = row.map(Row::into_keyset);
    if let Some(keyset) = &keyset {
        assert_eq!(keyset.keyset_id(), keyset_id);
    }
    Ok(keyset)
}

pub async fn find_by_keyset_ids(
    connection: &mut crate::ReadConnection<'_>,
    keyset_ids: &crate::queries::NonEmptyBatch<KeysetIdV2, KEYSET_COUNT_MAX_USIZE>,
) -> Result<Vec<Keyset>, crate::Error> {
    let limit = u16::try_from(keyset_ids.len())
        .unwrap_or_else(|_| unreachable!("KEYSET_COUNT_MAX_USIZE fits in u16"));
    let rows: Vec<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::keyset_id.eq_any(keyset_ids.iter().copied()))
        .select(Row::as_select())
        .load_at_most(connection, limit)
        .await?;
    assert!(
        rows.len() <= keyset_ids.len(),
        "keysets_keyset_id_unique guarantees at most one row per queried keyset_id"
    );
    let keysets: Vec<Keyset> = rows.into_iter().map(Row::into_keyset).collect();
    for keyset in &keysets {
        assert!(
            keyset_ids.contains(&keyset.keyset_id()),
            "returned keyset {} was not in queried keyset_ids",
            keyset.keyset_id()
        );
    }
    assert_at_most_one_active_per_unit(&keysets);
    Ok(keysets)
}

pub async fn find_by_ids(
    connection: &mut crate::ReadConnection<'_>,
    ids: &crate::queries::NonEmptyBatch<crate::types::KeysetRowId, KEYSET_COUNT_MAX_USIZE>,
) -> Result<Vec<Keyset>, crate::Error> {
    let mut queried = std::collections::HashSet::with_capacity(ids.len());
    for &id in ids.iter() {
        assert!(*id > 0, "keysets.id is GENERATED ALWAYS AS IDENTITY starting at 1");
        queried.insert(id);
    }
    let limit = u16::try_from(queried.len())
        .unwrap_or_else(|_| unreachable!("KEYSET_COUNT_MAX_USIZE fits in u16"));
    let rows: Vec<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::id.eq_any(ids.iter().copied()))
        .select(Row::as_select())
        .load_at_most(connection, limit)
        .await?;
    assert!(
        rows.len() <= queried.len(),
        "keysets primary key guarantees at most one row per queried id"
    );
    let keysets: Vec<Keyset> = rows.into_iter().map(Row::into_keyset).collect();
    for keyset in &keysets {
        assert!(
            queried.contains(&keyset.id()),
            "returned keyset id {} was not in queried ids",
            *keyset.id()
        );
    }
    assert_at_most_one_active_per_unit(&keysets);
    Ok(keysets)
}

pub async fn is_active(
    connection: &mut crate::ReadConnection<'_>,
    id: crate::types::KeysetRowId,
) -> Result<bool, crate::Error> {
    assert!(*id > 0, "keysets.id is GENERATED ALWAYS AS IDENTITY starting at 1");
    let active =
        crate::schema::keysets::table.find(id).filter(crate::schema::keysets::active.is_not_null());
    diesel::select(diesel::dsl::exists(active)).load_one(connection).await
}

pub async fn find_active(
    connection: &mut crate::ReadConnection<'_>,
    unit: MintUnit,
) -> Result<Option<ActiveKeyset>, crate::Error> {
    let row: Option<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::unit.eq(unit))
        .filter(crate::schema::keysets::active.is_not_null())
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    let keyset = row.map(Row::into_active);
    if let Some(keyset) = &keyset {
        assert_eq!(keyset.core.unit, unit);
    }
    Ok(keyset)
}

type ActiveInsertValues = (
    diesel::dsl::Eq<crate::schema::keysets::keyset_id, KeysetIdV2>,
    diesel::dsl::Eq<crate::schema::keysets::unit, MintUnit>,
    diesel::dsl::Eq<crate::schema::keysets::derivation_index, DerivationIndex>,
    diesel::dsl::Eq<crate::schema::keysets::input_fee_parts_per_thousand, InputFeePartsPerThousand>,
    diesel::dsl::Eq<crate::schema::keysets::created_at, crate::TransactionAt>,
    diesel::dsl::Eq<
        crate::schema::keysets::created_by_admin_user_id,
        Option<crate::types::AdminUserId>,
    >,
    diesel::dsl::Eq<
        crate::schema::keysets::created_by_attempt_id,
        Option<crate::types::AdminAuthAttemptId>,
    >,
    diesel::dsl::Eq<crate::schema::keysets::deactivated_at, Option<time::OffsetDateTime>>,
    diesel::dsl::Eq<
        crate::schema::keysets::deactivated_by_admin_user_id,
        Option<crate::types::AdminUserId>,
    >,
    diesel::dsl::Eq<
        crate::schema::keysets::deactivated_by_attempt_id,
        Option<crate::types::AdminAuthAttemptId>,
    >,
);

#[derive(Clone, Copy)]
enum NewActiveKeysetOrigin {
    Initial,
    Rotated {
        derivation_index: RotatedDerivationIndex,
        admin_user_id: crate::types::AdminUserId,
        attempt_id: crate::types::AdminAuthAttemptId,
    },
}

impl NewActiveKeysetOrigin {
    const fn derivation_index(self) -> DerivationIndex {
        match self {
            Self::Initial => DerivationIndex::INITIAL,
            Self::Rotated { derivation_index, .. } => derivation_index.as_derivation_index(),
        }
    }
}

#[derive(Clone, Copy)]
struct NewActiveKeyset {
    keyset_id: KeysetIdV2,
    unit: MintUnit,
    origin: NewActiveKeysetOrigin,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    created_at: crate::TransactionAt,
}

impl NewActiveKeyset {
    fn values(self) -> ActiveInsertValues {
        let derivation_index = self.origin.derivation_index();
        let (created_by_admin_user_id, created_by_attempt_id) = match self.origin {
            NewActiveKeysetOrigin::Initial => (None, None),
            NewActiveKeysetOrigin::Rotated { admin_user_id, attempt_id, .. } => {
                (Some(admin_user_id), Some(attempt_id))
            },
        };
        (
            crate::schema::keysets::keyset_id.eq(self.keyset_id),
            crate::schema::keysets::unit.eq(self.unit),
            crate::schema::keysets::derivation_index.eq(derivation_index),
            crate::schema::keysets::input_fee_parts_per_thousand
                .eq(self.input_fee_parts_per_thousand),
            crate::schema::keysets::created_at.eq(self.created_at),
            crate::schema::keysets::created_by_admin_user_id.eq(created_by_admin_user_id),
            crate::schema::keysets::created_by_attempt_id.eq(created_by_attempt_id),
            crate::schema::keysets::deactivated_at.eq(None),
            crate::schema::keysets::deactivated_by_admin_user_id.eq(None),
            crate::schema::keysets::deactivated_by_attempt_id.eq(None),
        )
    }

    fn into_active(self, row: Row) -> ActiveKeyset {
        let active = row.into_active();
        assert_eq!(active.core.cashu_id, self.keyset_id);
        assert_eq!(active.core.unit, self.unit);
        assert_eq!(active.core.derivation_index, self.origin.derivation_index());
        assert_eq!(active.core.input_fee_parts_per_thousand, self.input_fee_parts_per_thousand);
        assert_eq!(active.core.created_at, self.created_at.get());
        active
    }
}

pub async fn create_initial(
    connection: &mut crate::WriteConnection<'_>,
    keyset_id: KeysetIdV2,
    unit: MintUnit,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
) -> Result<Option<ActiveKeyset>, crate::Error> {
    let now = connection.now();
    let new_keyset = NewActiveKeyset {
        keyset_id,
        unit,
        origin: NewActiveKeysetOrigin::Initial,
        input_fee_parts_per_thousand,
        created_at: now,
    };
    let row: Option<Row> = diesel::insert_into(crate::schema::keysets::table)
        .values(new_keyset.values())
        .on_conflict_do_nothing()
        .returning(Row::as_select())
        .get_at_most_one(connection)
        .await?;
    Ok(row.map(|row| new_keyset.into_active(row)))
}

pub async fn rotate(
    connection: &mut crate::WriteConnection<'_>,
    current: &ActiveKeyset,
    next_index: RotatedDerivationIndex,
    new_keyset_id: KeysetIdV2,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    recorded: &crate::queries::admin_user_auth_attempts::RecordedRotation,
) -> Result<RotatedKeyset, crate::Error> {
    assert_eq!(current.core.derivation_index.next(), Some(next_index));
    let now = connection.now();
    assert_eq!(recorded.at(), now);
    let admin_user_id = recorded.admin_user_id();
    let attempt_id = recorded.attempt_id();
    let target = crate::schema::keysets::table
        .find(current.core.id)
        .filter(crate::schema::keysets::deactivated_at.is_null());
    let deactivated_row: Row = diesel::update(target)
        .set((
            crate::schema::keysets::deactivated_at.eq(Some(now)),
            crate::schema::keysets::deactivated_by_admin_user_id.eq(Some(admin_user_id)),
            crate::schema::keysets::deactivated_by_attempt_id.eq(Some(attempt_id)),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    let Keyset::Deactivated(deactivated) = deactivated_row.into_keyset() else {
        unreachable!("rotate sets deactivated_at = Some(now)");
    };
    assert_eq!(deactivated.core.id, current.core.id);
    assert_eq!(deactivated.core.cashu_id, current.core.cashu_id);
    assert_eq!(deactivated.deactivated_at, now.get());
    let new_keyset = NewActiveKeyset {
        keyset_id: new_keyset_id,
        unit: current.core.unit,
        origin: NewActiveKeysetOrigin::Rotated {
            derivation_index: next_index,
            admin_user_id,
            attempt_id,
        },
        input_fee_parts_per_thousand,
        created_at: now,
    };
    let row: Row = diesel::insert_into(crate::schema::keysets::table)
        .values(new_keyset.values())
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    let active = new_keyset.into_active(row);
    Ok(RotatedKeyset { deactivated, active })
}

#[cfg(test)]
mod tests {
    fn sample_row_id(id: i32) -> crate::types::KeysetRowId {
        let lookup = || std::num::NonZeroU32::MIN;
        let bytes = id.to_be_bytes();
        let value = diesel::pg::PgValue::new(&bytes, &lookup);
        <crate::types::KeysetRowId as diesel::deserialize::FromSql<
            diesel::sql_types::Integer,
            diesel::pg::Pg,
        >>::from_sql(value)
        .unwrap()
    }

    fn sample_keyset_id(fill: u8) -> super::KeysetIdV2 {
        let mut bytes = [fill; cashu::KEYSET_ID_V2_BYTES];
        bytes[0] = 0x01;
        let id = cashu::KeysetId::from_bytes(&bytes).unwrap();
        super::KeysetIdV2::try_from(id).unwrap()
    }

    fn sample_core(id: i32, fill: u8, derivation_index: u32) -> super::KeysetCore {
        super::KeysetCore {
            id: sample_row_id(id),
            cashu_id: sample_keyset_id(fill),
            unit: super::MintUnit::Sat,
            derivation_index: super::DerivationIndex::new(derivation_index).unwrap(),
            input_fee_parts_per_thousand: super::InputFeePartsPerThousand::new(100).unwrap(),
            created_at: time::OffsetDateTime::UNIX_EPOCH
                + time::Duration::seconds(i64::from(derivation_index)),
        }
    }

    fn active_keyset(id: i32, fill: u8, derivation_index: u32) -> super::Keyset {
        super::Keyset::Active(super::ActiveKeyset { core: sample_core(id, fill, derivation_index) })
    }

    fn deactivated_keyset(id: i32, fill: u8, derivation_index: u32) -> super::Keyset {
        let core = sample_core(id, fill, derivation_index);
        super::Keyset::Deactivated(super::DeactivatedKeyset {
            core,
            deactivated_at: core.created_at + time::Duration::seconds(1),
        })
    }

    #[test]
    fn keyset_core_accessors_return_core_fields() {
        let core = sample_core(7, 0xaa, 3);
        let active = super::ActiveKeyset { core };
        let deactivated = super::DeactivatedKeyset {
            core,
            deactivated_at: core.created_at + time::Duration::seconds(1),
        };
        for keyset in [super::Keyset::Active(active), super::Keyset::Deactivated(deactivated)] {
            assert_eq!(keyset.id(), core.id);
            assert_eq!(keyset.keyset_id(), core.cashu_id);
            assert_eq!(keyset.unit(), core.unit);
            assert_eq!(keyset.derivation_index(), core.derivation_index);
            assert_eq!(keyset.input_fee_parts_per_thousand(), core.input_fee_parts_per_thousand);
            assert_eq!(keyset.created_at(), core.created_at);
        }
        assert_eq!(active.id(), core.id);
        assert_eq!(active.keyset_id(), core.cashu_id);
        assert_eq!(active.unit(), core.unit);
        assert_eq!(active.derivation_index(), core.derivation_index);
        assert_eq!(active.input_fee_parts_per_thousand(), core.input_fee_parts_per_thousand);
        assert_eq!(active.created_at(), core.created_at);
        assert_eq!(deactivated.id(), core.id);
        assert_eq!(deactivated.keyset_id(), core.cashu_id);
        assert_eq!(deactivated.unit(), core.unit);
        assert_eq!(deactivated.derivation_index(), core.derivation_index);
        assert_eq!(deactivated.input_fee_parts_per_thousand(), core.input_fee_parts_per_thousand);
        assert_eq!(deactivated.created_at(), core.created_at);
    }

    #[test]
    fn query_results_can_contain_zero_or_one_active_keyset_per_unit() {
        let first = deactivated_keyset(1, 0xaa, 0);
        let second = deactivated_keyset(2, 0xbb, 1);
        let current = active_keyset(3, 0xcc, 2);
        super::assert_at_most_one_active_per_unit(&[]);
        super::assert_at_most_one_active_per_unit(&[first, second]);
        super::assert_at_most_one_active_per_unit(&[current]);
        super::assert_at_most_one_active_per_unit(&[first, current, second]);
    }

    #[test]
    #[should_panic = "keysets_one_active_per_unit: sat"]
    fn duplicate_active_keysets_for_the_same_unit_panic() {
        super::assert_at_most_one_active_per_unit(&[
            active_keyset(1, 0xaa, 0),
            active_keyset(2, 0xbb, 1),
        ]);
    }
}
