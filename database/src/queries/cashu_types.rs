use std::io::Write as _;

pub const DENOMINATION_MAX: u64 = 1_u64 << 31;

const _: () = assert!(DENOMINATION_MAX.is_power_of_two());
const _: () = assert!(DENOMINATION_MAX <= i64::MAX.unsigned_abs());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DenominationError {
    pub amount: u64,
}

impl std::fmt::Display for DenominationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "denomination {} must be a power of two at most {DENOMINATION_MAX}",
            self.amount,
        )
    }
}

impl std::error::Error for DenominationError {}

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
#[diesel(sql_type = crate::schema::sql_types::CashuDenomination)]
pub struct Denomination(u64);

impl Denomination {
    pub const fn new(amount: u64) -> Result<Self, DenominationError> {
        if amount.is_power_of_two() && amount <= DENOMINATION_MAX {
            Ok(Self(amount))
        } else {
            Err(DenominationError { amount })
        }
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub fn bit_index(self) -> usize {
        let index = usize::try_from(self.0.trailing_zeros())
            .unwrap_or_else(|_| unreachable!("trailing_zeros is at most 31 and fits in usize"));
        assert!(index < 32);
        assert_eq!(1_u64 << index, self.0);
        index
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuDenomination, diesel::pg::Pg>
    for Denomination
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        let value =
            i64::try_from(self.0).unwrap_or_else(|_| unreachable!("DENOMINATION_MAX fits in i64"));
        diesel::serialize::ToSql::<diesel::sql_types::BigInt, diesel::pg::Pg>::to_sql(
            &value,
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::CashuDenomination, diesel::pg::Pg>
    for Denomination
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: i64 =
            diesel::deserialize::FromSql::<diesel::sql_types::BigInt, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let value = u64::try_from(raw)
            .map_err(|_| format!("a cashu_denomination that is negative: {raw}"))?;
        Self::new(value)
            .map_err(|error| format!("a cashu_denomination that is invalid: {error}").into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchTooLargeError {
    pub length: usize,
    pub max: usize,
}

impl std::fmt::Display for BatchTooLargeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "batch length {} exceeds maximum {}", self.length, self.max)
    }
}

impl std::error::Error for BatchTooLargeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonEmptyBatchError {
    Empty,
    TooLarge { length: usize, max: usize },
}

impl std::fmt::Display for NonEmptyBatchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("batch must not be empty"),
            Self::TooLarge { length, max } => {
                write!(formatter, "batch length {length} exceeds maximum {max}")
            },
        }
    }
}

impl std::error::Error for NonEmptyBatchError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedBatch<T, const MAX: usize>(Vec<T>);

impl<T, const MAX: usize> std::ops::Deref for BoundedBatch<T, MAX> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        assert!(self.0.len() <= MAX);
        &self.0
    }
}

impl<T, const MAX: usize> BoundedBatch<T, MAX> {
    pub fn try_from_vec(items: Vec<T>) -> Result<Self, BatchTooLargeError> {
        if items.len() > MAX {
            return Err(BatchTooLargeError { length: items.len(), max: MAX });
        }
        Ok(Self(items))
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }

    pub fn try_map_into<U, E>(
        self,
        f: impl FnMut(T) -> Result<U, E>,
    ) -> Result<BoundedBatch<U, MAX>, E> {
        let mapped: Vec<U> = self.0.into_iter().map(f).collect::<Result<_, _>>()?;
        assert!(mapped.len() <= MAX);
        Ok(BoundedBatch(mapped))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonEmptyBatch<T, const MAX: usize>(BoundedBatch<T, MAX>);

impl<T, const MAX: usize> std::ops::Deref for NonEmptyBatch<T, MAX> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        assert!(!self.0.is_empty());
        &self.0
    }
}

impl<T, const MAX: usize> NonEmptyBatch<T, MAX> {
    pub fn try_from_vec(items: Vec<T>) -> Result<Self, NonEmptyBatchError> {
        const {
            assert!(MAX > 0);
        }
        if items.is_empty() {
            return Err(NonEmptyBatchError::Empty);
        }
        BoundedBatch::try_from_vec(items).map(Self).map_err(|BatchTooLargeError { length, max }| {
            NonEmptyBatchError::TooLarge { length, max }
        })
    }

    #[must_use]
    pub fn first(&self) -> &T {
        self.0.0.first().unwrap_or_else(|| unreachable!("NonEmptyBatch is never empty"))
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.0.into_vec()
    }

    pub fn sort_unstable_by_key<K: Ord>(&mut self, f: impl FnMut(&T) -> K) {
        self.0.0.sort_unstable_by_key(f);
    }

    pub fn try_map_into<U, E>(
        self,
        f: impl FnMut(T) -> Result<U, E>,
    ) -> Result<NonEmptyBatch<U, MAX>, E> {
        let mapped = self.0.try_map_into(f)?;
        assert!(!mapped.is_empty());
        Ok(NonEmptyBatch(mapped))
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
pub(crate) struct StoredPoint(pub(crate) cashu::Point);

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
pub(crate) struct StoredScalar(pub(crate) cashu::Scalar);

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
