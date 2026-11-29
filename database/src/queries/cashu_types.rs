use std::io::Write as _;

pub const DENOMINATION_MAX: u64 = 1_u64 << 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidDenomination {
    pub amount: u64,
}

impl std::fmt::Display for InvalidDenomination {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "denomination {} must be a power of two at most {DENOMINATION_MAX}",
            self.amount,
        )
    }
}

impl std::error::Error for InvalidDenomination {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Denomination(crate::types::PositiveBigint);

impl Denomination {
    pub fn new(amount: u64) -> Result<Self, InvalidDenomination> {
        if !amount.is_power_of_two() || amount > DENOMINATION_MAX {
            return Err(InvalidDenomination { amount });
        }
        let amount_i64 =
            i64::try_from(amount).unwrap_or_else(|_| unreachable!("DENOMINATION_MAX fits in i64"));
        let positive = crate::types::PositiveBigint::try_from(amount_i64)
            .unwrap_or_else(|_| unreachable!("power of two is positive"));
        Ok(Self(positive))
    }

    #[must_use]
    pub fn get(self) -> u64 {
        u64::try_from(*self.0).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"))
    }

    pub(crate) const fn as_positive_bigint(self) -> crate::types::PositiveBigint {
        self.0
    }
}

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
pub(crate) struct StoredKeysetId(cashu::KeysetId);

impl StoredKeysetId {
    pub(crate) const fn new(keyset_id: cashu::KeysetId) -> Self {
        Self(keyset_id)
    }

    pub(crate) const fn get(self) -> cashu::KeysetId {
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
        out.write_all(self.0.as_bytes())?;
        Ok(diesel::serialize::IsNull::No)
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
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::CashuPoint)]
pub(crate) struct StoredPoint(cashu::Point);

impl StoredPoint {
    pub(crate) const fn new(point: cashu::Point) -> Self {
        Self(point)
    }

    pub(crate) const fn get(self) -> cashu::Point {
        self.0
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuPoint, diesel::pg::Pg>
    for StoredPoint
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        out.write_all(&self.0.to_compressed_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::CashuPoint, diesel::pg::Pg>
    for StoredPoint
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        cashu::Point::from_compressed_bytes(&raw)
            .map(Self)
            .map_err(|error| format!("a cashu_point that is invalid: {error}").into())
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::CashuScalar)]
pub(crate) struct StoredScalar(cashu::Scalar);

impl StoredScalar {
    pub(crate) const fn new(scalar: cashu::Scalar) -> Self {
        Self(scalar)
    }

    pub(crate) const fn get(self) -> cashu::Scalar {
        self.0
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuScalar, diesel::pg::Pg>
    for StoredScalar
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        out.write_all(&self.0.to_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::CashuScalar, diesel::pg::Pg>
    for StoredScalar
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        cashu::Scalar::from_bytes(&raw)
            .map(Self)
            .map_err(|error| format!("a cashu_scalar that is invalid: {error}").into())
    }
}

pub const REQUEST_DIGEST_BYTES: usize = 32;

#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::Sha256)]
pub struct RequestDigest([u8; REQUEST_DIGEST_BYTES]);

impl std::fmt::Debug for RequestDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RequestDigest(..)")
    }
}

impl RequestDigest {
    #[must_use]
    pub const fn new(bytes: [u8; REQUEST_DIGEST_BYTES]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; REQUEST_DIGEST_BYTES] {
        &self.0
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::Sha256, diesel::pg::Pg> for RequestDigest {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_slice(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::Sha256, diesel::pg::Pg>
    for RequestDigest
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let array: [u8; REQUEST_DIGEST_BYTES] = raw.try_into().map_err(|raw: Vec<u8>| {
            format!(
                "a request_digest of {} bytes, where sha256 is {REQUEST_DIGEST_BYTES}",
                raw.len()
            )
        })?;
        Ok(Self(array))
    }
}
