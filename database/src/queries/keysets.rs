use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;
use std::io::Write as _;

pub const KEYSETS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const DERIVATION_INDEX_MAX: u32 = 999;

const _: () = assert!(DERIVATION_INDEX_MAX as usize + 1 == KEYSETS_MAX.get() as usize);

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
struct StoredKeysetId(cashu::KeysetId);

impl StoredKeysetId {
    const fn new(keyset_id: cashu::KeysetId) -> Self {
        Self(keyset_id)
    }

    const fn get(self) -> cashu::KeysetId {
        self.0
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuKeysetId, diesel::pg::Pg>
    for StoredKeysetId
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
    for StoredKeysetId
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        cashu::KeysetId::from_bytes(&raw)
            .map(Self)
            .map_err(|error| format!("a cashu_keyset_id that is invalid: {error}").into())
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
pub struct Keyset {
    id: crate::types::KeysetRowId,
    keyset_id: cashu::KeysetId,
    unit: MintUnit,
    derivation_index: u32,
    input_fee_parts_per_thousand: u32,
    created_at: time::OffsetDateTime,
    deactivated_at: Option<time::OffsetDateTime>,
}

impl Keyset {
    #[must_use]
    pub const fn id(&self) -> crate::types::KeysetRowId {
        self.id
    }

    #[must_use]
    pub const fn keyset_id(&self) -> cashu::KeysetId {
        self.keyset_id
    }

    #[must_use]
    pub const fn unit(&self) -> MintUnit {
        self.unit
    }

    #[must_use]
    pub const fn derivation_index(&self) -> u32 {
        self.derivation_index
    }

    #[must_use]
    pub const fn input_fee_parts_per_thousand(&self) -> u32 {
        self.input_fee_parts_per_thousand
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.created_at
    }

    #[must_use]
    pub const fn deactivated_at(&self) -> Option<time::OffsetDateTime> {
        self.deactivated_at
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.deactivated_at.is_none()
    }
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::keysets, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::KeysetRowId,
    keyset_id: StoredKeysetId,
    unit: MintUnit,
    derivation_index: crate::types::NonNegativeInteger,
    input_fee_parts_per_thousand: crate::types::NonNegativeInteger,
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
        assert_eq!(
            active.is_some(),
            deactivated_at.is_none(),
            "active is generated from deactivated_at IS NULL"
        );
        let derivation_index = u32::try_from(*derivation_index)
            .unwrap_or_else(|_| unreachable!("non_negative_integer fits in u32"));
        let input_fee_parts_per_thousand = u32::try_from(*input_fee_parts_per_thousand)
            .unwrap_or_else(|_| unreachable!("non_negative_integer fits in u32"));
        Keyset {
            id,
            keyset_id: keyset_id.get(),
            unit,
            derivation_index,
            input_fee_parts_per_thousand,
            created_at,
            deactivated_at,
        }
    }
}

pub async fn list(connection: &mut crate::ReadConnection<'_>) -> Result<Vec<Keyset>, crate::Error> {
    let rows: Vec<Row> = crate::schema::keysets::table
        .order(crate::schema::keysets::id.asc())
        .select(Row::as_select())
        .load_at_most(connection, KEYSETS_MAX.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_keyset).collect())
}

pub async fn list_active(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Vec<Keyset>, crate::Error> {
    let rows: Vec<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::active.is_not_null())
        .order(crate::schema::keysets::id.asc())
        .select(Row::as_select())
        .load_at_most(connection, KEYSETS_MAX.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_keyset).collect())
}

pub async fn find_by_keyset_id(
    connection: &mut crate::ReadConnection<'_>,
    keyset_id: cashu::KeysetId,
) -> Result<Option<Keyset>, crate::Error> {
    let row: Option<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::keyset_id.eq(StoredKeysetId::new(keyset_id)))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_keyset))
}

pub async fn find_active(
    connection: &mut crate::ReadConnection<'_>,
    unit: MintUnit,
) -> Result<Option<Keyset>, crate::Error> {
    let row: Option<Row> = crate::schema::keysets::table
        .filter(crate::schema::keysets::unit.eq(unit))
        .filter(crate::schema::keysets::active.is_not_null())
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_keyset))
}

pub async fn create_initial(
    connection: &mut crate::WriteConnection<'_>,
    keyset_id: cashu::KeysetId,
    unit: MintUnit,
    input_fee_parts_per_thousand: crate::types::NonNegativeInteger,
) -> Result<Option<Keyset>, crate::Error> {
    let now = connection.now();
    let derivation_index = crate::types::NonNegativeInteger::try_from(0)
        .unwrap_or_else(|_| unreachable!("zero is non-negative"));
    let row: Option<Row> = diesel::insert_into(crate::schema::keysets::table)
        .values((
            crate::schema::keysets::keyset_id.eq(StoredKeysetId::new(keyset_id)),
            crate::schema::keysets::unit.eq(unit),
            crate::schema::keysets::derivation_index.eq(derivation_index),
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
        .returning(Row::as_select())
        .get_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_keyset))
}

pub async fn deactivate(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::KeysetRowId,
    admin_user_id: crate::types::AdminUserId,
    attempt_id: crate::types::AdminAuthAttemptId,
) -> Result<(), crate::Error> {
    let now = connection.now();
    let target = crate::schema::keysets::table
        .find(id)
        .filter(crate::schema::keysets::deactivated_at.is_null());
    diesel::update(target)
        .set((
            crate::schema::keysets::deactivated_at.eq(Some(now)),
            crate::schema::keysets::deactivated_by_admin_user_id.eq(Some(admin_user_id)),
            crate::schema::keysets::deactivated_by_attempt_id.eq(Some(attempt_id)),
        ))
        .execute_one(connection)
        .await
}

pub async fn create_rotated(
    connection: &mut crate::WriteConnection<'_>,
    keyset_id: cashu::KeysetId,
    unit: MintUnit,
    derivation_index: crate::types::PositiveInteger,
    input_fee_parts_per_thousand: crate::types::NonNegativeInteger,
    admin_user_id: crate::types::AdminUserId,
    attempt_id: crate::types::AdminAuthAttemptId,
) -> Result<Keyset, crate::Error> {
    let now = connection.now();
    let derivation_index = crate::types::NonNegativeInteger::try_from(*derivation_index)
        .unwrap_or_else(|_| unreachable!("positive_integer is non-negative"));
    let row: Row = diesel::insert_into(crate::schema::keysets::table)
        .values((
            crate::schema::keysets::keyset_id.eq(StoredKeysetId::new(keyset_id)),
            crate::schema::keysets::unit.eq(unit),
            crate::schema::keysets::derivation_index.eq(derivation_index),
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
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    Ok(row.into_keyset())
}
