use std::io::Write as _;

pub const DENOMINATION_MAX: u64 = 1_u64 << 31;

const _: () = assert!(DENOMINATION_MAX.is_power_of_two());
const _: () = assert!(DENOMINATION_MAX <= i64::MAX.unsigned_abs());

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
    pub const fn new(amount: u64) -> Result<Self, InvalidDenomination> {
        if amount.is_power_of_two() && amount <= DENOMINATION_MAX {
            Ok(Self(amount))
        } else {
            Err(InvalidDenomination { amount })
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
pub struct BatchTooLarge {
    pub length: usize,
    pub max: usize,
}

impl std::fmt::Display for BatchTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "batch length {} exceeds maximum {}", self.length, self.max)
    }
}

impl std::error::Error for BatchTooLarge {}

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

impl<T, const MAX: usize> BoundedBatch<T, MAX> {
    pub fn try_from_vec(items: Vec<T>) -> Result<Self, BatchTooLarge> {
        if items.len() > MAX {
            return Err(BatchTooLarge { length: items.len(), max: MAX });
        }
        Ok(Self(items))
    }

    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        assert!(self.0.len() <= MAX);
        &self.0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }

    #[must_use]
    pub fn map_into<U>(self, f: impl FnMut(T) -> U) -> BoundedBatch<U, MAX> {
        let mapped: Vec<U> = self.0.into_iter().map(f).collect();
        assert!(mapped.len() <= MAX);
        BoundedBatch(mapped)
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

impl<'batch, T, const MAX: usize> IntoIterator for &'batch BoundedBatch<T, MAX> {
    type Item = &'batch T;
    type IntoIter = std::slice::Iter<'batch, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T, const MAX: usize> TryFrom<Vec<T>> for BoundedBatch<T, MAX> {
    type Error = BatchTooLarge;

    fn try_from(items: Vec<T>) -> Result<Self, Self::Error> {
        Self::try_from_vec(items)
    }
}

impl<T, const MAX: usize> From<NonEmptyBatch<T, MAX>> for BoundedBatch<T, MAX> {
    fn from(batch: NonEmptyBatch<T, MAX>) -> Self {
        Self(batch.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonEmptyBatch<T, const MAX: usize>(Vec<T>);

impl<T, const MAX: usize> NonEmptyBatch<T, MAX> {
    pub fn try_from_vec(items: Vec<T>) -> Result<Self, NonEmptyBatchError> {
        const {
            assert!(MAX > 0);
        }
        if items.is_empty() {
            return Err(NonEmptyBatchError::Empty);
        }
        if items.len() > MAX {
            return Err(NonEmptyBatchError::TooLarge { length: items.len(), max: MAX });
        }
        Ok(Self(items))
    }

    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        assert!(!self.0.is_empty());
        assert!(self.0.len() <= MAX);
        &self.0
    }

    #[expect(
        clippy::len_without_is_empty,
        reason = "NonEmptyBatch is guaranteed non-empty by construction"
    )]
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn first(&self) -> &T {
        self.0.first().unwrap_or_else(|| unreachable!("NonEmptyBatch is never empty"))
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }

    pub fn sort_unstable_by_key<K: Ord>(&mut self, f: impl FnMut(&T) -> K) {
        self.0.sort_unstable_by_key(f);
    }

    #[must_use]
    pub fn map_into<U>(self, f: impl FnMut(T) -> U) -> NonEmptyBatch<U, MAX> {
        let mapped: Vec<U> = self.0.into_iter().map(f).collect();
        assert!(!mapped.is_empty());
        assert!(mapped.len() <= MAX);
        NonEmptyBatch(mapped)
    }

    pub fn try_map_into<U, E>(
        self,
        f: impl FnMut(T) -> Result<U, E>,
    ) -> Result<NonEmptyBatch<U, MAX>, E> {
        let mapped: Vec<U> = self.0.into_iter().map(f).collect::<Result<_, _>>()?;
        assert!(!mapped.is_empty());
        assert!(mapped.len() <= MAX);
        Ok(NonEmptyBatch(mapped))
    }
}

impl<'batch, T, const MAX: usize> IntoIterator for &'batch NonEmptyBatch<T, MAX> {
    type Item = &'batch T;
    type IntoIter = std::slice::Iter<'batch, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T, const MAX: usize> TryFrom<Vec<T>> for NonEmptyBatch<T, MAX> {
    type Error = NonEmptyBatchError;

    fn try_from(items: Vec<T>) -> Result<Self, Self::Error> {
        Self::try_from_vec(items)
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
