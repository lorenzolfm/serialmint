use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;
use std::io::Write as _;

pub const DERIVATION_INDEX_MAX: u32 = 999;

pub const INPUT_FEE_PARTS_PER_THOUSAND_MAX: u32 = 100_000;

pub const KEYSET_COUNT_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const KEYSET_COUNT_MAX_USIZE: usize = 1000;

const _: () = assert!(DERIVATION_INDEX_MAX <= i32::MAX.unsigned_abs());
const _: () = assert!(INPUT_FEE_PARTS_PER_THOUSAND_MAX <= i32::MAX.unsigned_abs());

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

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuKeysetId, diesel::pg::Pg>
    for KeysetIdV2
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_bytes(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::CashuKeysetId, diesel::pg::Pg>
    for KeysetIdV2
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let keyset_id = cashu::KeysetId::from_bytes(&raw)
            .map_err(|error| format!("a cashu_keyset_id that is invalid: {error}"))?;
        Self::try_from(keyset_id)
            .map_err(|error| format!("a stored keyset id that is invalid: {error}").into())
    }
}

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

impl diesel::serialize::ToSql<crate::schema::sql_types::MintUnit, diesel::pg::Pg> for MintUnit {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        out.write_all(self.as_str().as_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::MintUnit, diesel::pg::Pg> for MintUnit {
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let text: String =
            diesel::deserialize::FromSql::<diesel::sql_types::Text, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        text.parse().map_err(|error| format!("a mint_unit that is invalid: {error}").into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DerivationIndexOutOfRange {
    pub value: u32,
}

impl std::fmt::Display for DerivationIndexOutOfRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "derivation_index {} exceeds maximum {DERIVATION_INDEX_MAX}", self.value)
    }
}

impl std::error::Error for DerivationIndexOutOfRange {}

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
#[diesel(sql_type = crate::schema::sql_types::KeysetDerivationIndex)]
pub struct DerivationIndex(u32);

impl DerivationIndex {
    pub const INITIAL: Self = Self(0);

    pub const fn new(value: u32) -> Result<Self, DerivationIndexOutOfRange> {
        if value <= DERIVATION_INDEX_MAX {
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
    pub const fn next(self) -> Option<RotatedDerivationIndex> {
        if self.0 < DERIVATION_INDEX_MAX { Some(RotatedDerivationIndex(self.0 + 1)) } else { None }
    }
}

impl std::fmt::Display for DerivationIndex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::KeysetDerivationIndex, diesel::pg::Pg>
    for DerivationIndex
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        let value = i32::try_from(self.0)
            .unwrap_or_else(|_| unreachable!("DERIVATION_INDEX_MAX fits in i32"));
        diesel::serialize::ToSql::<diesel::sql_types::Integer, diesel::pg::Pg>::to_sql(
            &value,
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::KeysetDerivationIndex, diesel::pg::Pg>
    for DerivationIndex
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: i32 =
            diesel::deserialize::FromSql::<diesel::sql_types::Integer, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let value = u32::try_from(raw)
            .map_err(|_| format!("a keyset_derivation_index that is negative: {raw}"))?;
        Self::new(value)
            .map_err(|error| format!("a keyset_derivation_index that is invalid: {error}").into())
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
#[diesel(sql_type = crate::schema::sql_types::KeysetInputFeePartsPerThousand)]
pub struct InputFeePartsPerThousand(u32);

impl InputFeePartsPerThousand {
    pub const ZERO: Self = Self(0);

    pub const fn new(value: u32) -> Result<Self, InputFeeOutOfRange> {
        if value <= INPUT_FEE_PARTS_PER_THOUSAND_MAX {
            Ok(Self(value))
        } else {
            Err(InputFeeOutOfRange { value })
        }
    }

    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl
    diesel::serialize::ToSql<
        crate::schema::sql_types::KeysetInputFeePartsPerThousand,
        diesel::pg::Pg,
    > for InputFeePartsPerThousand
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        let value = i32::try_from(self.0)
            .unwrap_or_else(|_| unreachable!("INPUT_FEE_PARTS_PER_THOUSAND_MAX fits in i32"));
        diesel::serialize::ToSql::<diesel::sql_types::Integer, diesel::pg::Pg>::to_sql(
            &value,
            &mut out.reborrow(),
        )
    }
}

impl
    diesel::deserialize::FromSql<
        crate::schema::sql_types::KeysetInputFeePartsPerThousand,
        diesel::pg::Pg,
    > for InputFeePartsPerThousand
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: i32 =
            diesel::deserialize::FromSql::<diesel::sql_types::Integer, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let value = u32::try_from(raw).map_err(|_| {
            format!("a keyset_input_fee_parts_per_thousand that is negative: {raw}")
        })?;
        Self::new(value).map_err(|error| {
            format!("a keyset_input_fee_parts_per_thousand that is invalid: {error}").into()
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveKeyset {
    id: crate::types::KeysetRowId,
    cashu_id: KeysetIdV2,
    unit: MintUnit,
    derivation_index: DerivationIndex,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    created_at: time::OffsetDateTime,
}

impl ActiveKeyset {
    #[must_use]
    pub const fn id(&self) -> crate::types::KeysetRowId {
        self.id
    }

    #[must_use]
    pub const fn keyset_id(&self) -> KeysetIdV2 {
        self.cashu_id
    }

    #[must_use]
    pub const fn unit(&self) -> MintUnit {
        self.unit
    }

    #[must_use]
    pub const fn derivation_index(&self) -> DerivationIndex {
        self.derivation_index
    }

    #[must_use]
    pub const fn input_fee_parts_per_thousand(&self) -> InputFeePartsPerThousand {
        self.input_fee_parts_per_thousand
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.created_at
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeactivatedKeyset {
    id: crate::types::KeysetRowId,
    cashu_id: KeysetIdV2,
    unit: MintUnit,
    derivation_index: DerivationIndex,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    created_at: time::OffsetDateTime,
    deactivated_at: time::OffsetDateTime,
}

impl DeactivatedKeyset {
    #[must_use]
    pub const fn id(&self) -> crate::types::KeysetRowId {
        self.id
    }

    #[must_use]
    pub const fn keyset_id(&self) -> KeysetIdV2 {
        self.cashu_id
    }

    #[must_use]
    pub const fn unit(&self) -> MintUnit {
        self.unit
    }

    #[must_use]
    pub const fn derivation_index(&self) -> DerivationIndex {
        self.derivation_index
    }

    #[must_use]
    pub const fn input_fee_parts_per_thousand(&self) -> InputFeePartsPerThousand {
        self.input_fee_parts_per_thousand
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.created_at
    }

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
    #[must_use]
    pub const fn id(&self) -> crate::types::KeysetRowId {
        match self {
            Self::Active(active) => active.id,
            Self::Deactivated(deactivated) => deactivated.id,
        }
    }

    #[must_use]
    pub const fn keyset_id(&self) -> KeysetIdV2 {
        match self {
            Self::Active(active) => active.cashu_id,
            Self::Deactivated(deactivated) => deactivated.cashu_id,
        }
    }

    #[must_use]
    pub const fn unit(&self) -> MintUnit {
        match self {
            Self::Active(active) => active.unit,
            Self::Deactivated(deactivated) => deactivated.unit,
        }
    }

    #[must_use]
    pub const fn derivation_index(&self) -> DerivationIndex {
        match self {
            Self::Active(active) => active.derivation_index,
            Self::Deactivated(deactivated) => deactivated.derivation_index,
        }
    }

    #[must_use]
    pub const fn input_fee_parts_per_thousand(&self) -> InputFeePartsPerThousand {
        match self {
            Self::Active(active) => active.input_fee_parts_per_thousand,
            Self::Deactivated(deactivated) => deactivated.input_fee_parts_per_thousand,
        }
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        match self {
            Self::Active(active) => active.created_at,
            Self::Deactivated(deactivated) => deactivated.created_at,
        }
    }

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
struct KeysetIdRow {
    keyset_id: KeysetIdV2,
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::keysets, check_for_backend(diesel::pg::Pg))]
struct ActiveRow {
    id: crate::types::KeysetRowId,
    keyset_id: KeysetIdV2,
    unit: MintUnit,
    derivation_index: DerivationIndex,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    created_at: time::OffsetDateTime,
}

impl ActiveRow {
    const fn into_active(self) -> ActiveKeyset {
        let Self {
            id,
            keyset_id,
            unit,
            derivation_index,
            input_fee_parts_per_thousand,
            created_at,
        } = self;
        ActiveKeyset {
            id,
            cashu_id: keyset_id,
            unit,
            derivation_index,
            input_fee_parts_per_thousand,
            created_at,
        }
    }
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
        match (deactivated_at, active) {
            (None, Some(_)) => Keyset::Active(ActiveKeyset {
                id,
                cashu_id: keyset_id,
                unit,
                derivation_index,
                input_fee_parts_per_thousand,
                created_at,
            }),
            (Some(deactivated_at), None) => {
                assert!(deactivated_at >= created_at, "keysets_deactivated_after_created");
                Keyset::Deactivated(DeactivatedKeyset {
                    id,
                    cashu_id: keyset_id,
                    unit,
                    derivation_index,
                    input_fee_parts_per_thousand,
                    created_at,
                    deactivated_at,
                })
            },
            (None, None) | (Some(_), Some(_)) => {
                unreachable!("active is generated from deactivated_at IS NULL")
            },
        }
    }
}

pub async fn list(connection: &mut crate::ReadConnection<'_>) -> Result<Vec<Keyset>, crate::Error> {
    let rows: Vec<Row> = crate::schema::keysets::table
        .order(crate::schema::keysets::id.asc())
        .select(Row::as_select())
        .load_at_most(connection, KEYSET_COUNT_MAX.get())
        .await?;
    let keysets: Vec<Keyset> = rows.into_iter().map(Row::into_keyset).collect();
    for unit in MintUnit::ALL {
        assert!(
            keysets.iter().filter(|keyset| keyset.unit() == unit && keyset.is_active()).count()
                <= 1,
            "keysets_one_active_per_unit: {unit}"
        );
    }
    Ok(keysets)
}

pub async fn list_active(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Vec<ActiveKeyset>, crate::Error> {
    let rows: Vec<ActiveRow> = crate::schema::keysets::table
        .filter(crate::schema::keysets::active.is_not_null())
        .order(crate::schema::keysets::id.asc())
        .select(ActiveRow::as_select())
        .load_at_most(connection, KEYSET_COUNT_MAX.get())
        .await?;
    let keysets: Vec<ActiveKeyset> = rows.into_iter().map(ActiveRow::into_active).collect();
    assert!(keysets.len() <= MintUnit::ALL.len(), "keysets_one_active_per_unit");
    for (index, keyset) in keysets.iter().enumerate() {
        assert!(
            keysets[..index].iter().all(|earlier| earlier.unit != keyset.unit),
            "keysets_one_active_per_unit: {}",
            keyset.unit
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
    Ok(rows.into_iter().map(Row::into_keyset).collect())
}

pub async fn find_active_ids_by_keyset_ids(
    connection: &mut crate::ReadConnection<'_>,
    keyset_ids: &crate::queries::NonEmptyBatch<KeysetIdV2, KEYSET_COUNT_MAX_USIZE>,
) -> Result<Vec<KeysetIdV2>, crate::Error> {
    let limit = u16::try_from(keyset_ids.len())
        .unwrap_or_else(|_| unreachable!("KEYSET_COUNT_MAX_USIZE fits in u16"));
    let rows: Vec<KeysetIdRow> = crate::schema::keysets::table
        .filter(crate::schema::keysets::keyset_id.eq_any(keyset_ids.iter().copied()))
        .filter(crate::schema::keysets::active.is_not_null())
        .select(KeysetIdRow::as_select())
        .load_at_most(connection, limit)
        .await?;
    assert!(
        rows.len() <= keyset_ids.len(),
        "keysets_keyset_id_unique guarantees at most one active row per queried keyset_id"
    );
    assert!(rows.len() <= MintUnit::ALL.len(), "keysets_one_active_per_unit");
    Ok(rows.into_iter().map(|row| row.keyset_id).collect())
}

pub async fn find_active(
    connection: &mut crate::ReadConnection<'_>,
    unit: MintUnit,
) -> Result<Option<ActiveKeyset>, crate::Error> {
    let row: Option<ActiveRow> = crate::schema::keysets::table
        .filter(crate::schema::keysets::unit.eq(unit))
        .filter(crate::schema::keysets::active.is_not_null())
        .select(ActiveRow::as_select())
        .load_at_most_one(connection)
        .await?;
    let keyset = row.map(ActiveRow::into_active);
    if let Some(keyset) = &keyset {
        assert_eq!(keyset.unit, unit);
    }
    Ok(keyset)
}

pub async fn create_initial(
    connection: &mut crate::WriteConnection<'_>,
    keyset_id: KeysetIdV2,
    unit: MintUnit,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
) -> Result<Option<ActiveKeyset>, crate::Error> {
    let now = connection.now();
    let row: Option<ActiveRow> = diesel::insert_into(crate::schema::keysets::table)
        .values((
            crate::schema::keysets::keyset_id.eq(keyset_id),
            crate::schema::keysets::unit.eq(unit),
            crate::schema::keysets::derivation_index.eq(DerivationIndex::INITIAL),
            crate::schema::keysets::input_fee_parts_per_thousand.eq(input_fee_parts_per_thousand),
            crate::schema::keysets::created_at.eq(now),
            crate::schema::keysets::created_by_admin_user_id.eq(None::<crate::types::AdminUserId>),
            crate::schema::keysets::created_by_attempt_id
                .eq(None::<crate::types::AdminAuthAttemptId>),
            crate::schema::keysets::deactivated_at.eq(None::<time::OffsetDateTime>),
            crate::schema::keysets::deactivated_by_admin_user_id
                .eq(None::<crate::types::AdminUserId>),
            crate::schema::keysets::deactivated_by_attempt_id
                .eq(None::<crate::types::AdminAuthAttemptId>),
        ))
        .on_conflict_do_nothing()
        .returning(ActiveRow::as_select())
        .get_at_most_one(connection)
        .await?;
    let keyset = row.map(ActiveRow::into_active);
    if let Some(keyset) = &keyset {
        assert_eq!(keyset.cashu_id, keyset_id);
        assert_eq!(keyset.unit, unit);
        assert_eq!(keyset.derivation_index, DerivationIndex::INITIAL);
        assert_eq!(keyset.input_fee_parts_per_thousand, input_fee_parts_per_thousand);
        assert_eq!(keyset.created_at, now.get());
    }
    Ok(keyset)
}

pub async fn rotate(
    connection: &mut crate::WriteConnection<'_>,
    current: &ActiveKeyset,
    next_index: RotatedDerivationIndex,
    new_keyset_id: KeysetIdV2,
    input_fee_parts_per_thousand: InputFeePartsPerThousand,
    recorded: &crate::queries::admin_user_auth_attempts::RecordedRotation,
) -> Result<RotatedKeyset, crate::Error> {
    assert_eq!(current.derivation_index.next(), Some(next_index));
    let now = connection.now();
    assert_eq!(recorded.at(), now);
    let admin_user_id = recorded.admin_user_id();
    let attempt_id = recorded.attempt_id();
    let target = crate::schema::keysets::table
        .find(current.id)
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
    assert_eq!(deactivated.id, current.id);
    assert_eq!(deactivated.cashu_id, current.cashu_id);
    assert_eq!(deactivated.deactivated_at, now.get());
    let next_index_stored = next_index.as_derivation_index();
    let row: ActiveRow = diesel::insert_into(crate::schema::keysets::table)
        .values((
            crate::schema::keysets::keyset_id.eq(new_keyset_id),
            crate::schema::keysets::unit.eq(current.unit),
            crate::schema::keysets::derivation_index.eq(next_index_stored),
            crate::schema::keysets::input_fee_parts_per_thousand.eq(input_fee_parts_per_thousand),
            crate::schema::keysets::created_at.eq(now),
            crate::schema::keysets::created_by_admin_user_id.eq(Some(admin_user_id)),
            crate::schema::keysets::created_by_attempt_id.eq(Some(attempt_id)),
            crate::schema::keysets::deactivated_at.eq(None::<time::OffsetDateTime>),
            crate::schema::keysets::deactivated_by_admin_user_id
                .eq(None::<crate::types::AdminUserId>),
            crate::schema::keysets::deactivated_by_attempt_id
                .eq(None::<crate::types::AdminAuthAttemptId>),
        ))
        .returning(ActiveRow::as_select())
        .get_one(connection)
        .await?;
    let active = row.into_active();
    assert_eq!(active.cashu_id, new_keyset_id);
    assert_eq!(active.unit, current.unit);
    assert_eq!(active.derivation_index, next_index_stored);
    assert_eq!(active.input_fee_parts_per_thousand, input_fee_parts_per_thousand);
    assert_eq!(active.created_at, now.get());
    Ok(RotatedKeyset { deactivated, active })
}
