//! Bytes that the store limits.

use std::{fmt, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Binary,
};

use crate::schema::sql_types;

/// Bytes, at least one, the `non_empty_bytea` domain. Any byte, NUL too, as a bytea holds every
/// byte, where [`super::NonEmptyText`] has to refuse a NUL.
///
/// The column takes this and no raw bytes:
///
/// ```compile_fail,E0277
/// use db::{prelude::*, schema::samples};
///
/// let _ = samples::non_empty_bytea.eq(vec![1_u8]);
/// ```
///
/// [`TryFrom`] is the only way to one, as the field is private:
///
/// ```compile_fail,E0423
/// let _ = db::types::NonEmptyBytea(Vec::new());
/// ```
#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::NonEmptyBytea)]
pub struct NonEmptyBytea(Vec<u8>);

impl Deref for NonEmptyBytea {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl NonEmptyBytea {
    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

/// Why bytes aren't a [`NonEmptyBytea`]: there are none.
#[derive(Debug, PartialEq)]
pub struct NonEmptyByteaError;

impl fmt::Display for NonEmptyByteaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is empty")
    }
}

impl std::error::Error for NonEmptyByteaError {}

impl TryFrom<Vec<u8>> for NonEmptyBytea {
    type Error = NonEmptyByteaError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        if bytes.is_empty() {
            return Err(NonEmptyByteaError);
        }
        Ok(Self(bytes))
    }
}

impl ToSql<sql_types::NonEmptyBytea, Pg> for NonEmptyBytea {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Binary, Pg>::to_sql(self.0.as_slice(), &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `NonEmptyBytea` that holds it.
impl FromSql<sql_types::NonEmptyBytea, Pg> for NonEmptyBytea {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let bytes: Vec<u8> = FromSql::<Binary, Pg>::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a non_empty_bytea that {error}").into())
    }
}

/// Bytes in the shape of a ciphertext, the `sealed_bytea` domain: more than the
/// [`seal::OVERHEAD_BYTES`] of an id, a nonce and a tag, and a NUL first, as every key's id
/// starts with one and no text does. So a value written in the clear is refused, though bytes of
/// that shape that no key sealed aren't: only a `seal::Open` tells, and it says which key, if
/// any, sealed them.
///
/// A column of sealed values is written from a [`seal::Ciphertext`], with [`From`], and so holds
/// what a cipher sealed. [`TryFrom`] is for what a row gives back, which can be anything that the
/// domain lets through.
///
/// The column takes this and no raw bytes:
///
/// ```compile_fail,E0277
/// use db::{prelude::*, schema::samples};
///
/// let _ = samples::secret.eq(vec![0_u8; 31]);
/// ```
///
/// and the field is private:
///
/// ```compile_fail,E0423
/// let _ = db::types::SealedBytea(Vec::new());
/// ```
#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::SealedBytea)]
pub struct SealedBytea(Vec<u8>);

impl Deref for SealedBytea {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl SealedBytea {
    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }

    /// The domain's rule: the length first, so that bytes of none have no first byte to read.
    fn rule(bytes: &[u8]) -> Result<(), SealedByteaError> {
        if bytes.len() <= seal::OVERHEAD_BYTES {
            return Err(SealedByteaError::TooShort(bytes.len()));
        }
        if bytes[0] != 0 {
            return Err(SealedByteaError::NoKeyId);
        }
        Ok(())
    }
}

/// Why bytes aren't a [`SealedBytea`].
#[derive(Debug, PartialEq)]
pub enum SealedByteaError {
    /// This many bytes, no more than an id, a nonce and a tag, so with nothing sealed.
    TooShort(usize),
    /// A first byte that no key's id starts with, as text in the clear has.
    NoKeyId,
}

impl fmt::Display for SealedByteaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort(bytes) => write!(
                formatter,
                "is {bytes} bytes, where a ciphertext is more than {}",
                seal::OVERHEAD_BYTES
            ),
            Self::NoKeyId => formatter.write_str("doesn't start with a key's id"),
        }
    }
}

impl std::error::Error for SealedByteaError {}

impl TryFrom<Vec<u8>> for SealedBytea {
    type Error = SealedByteaError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        Self::rule(&bytes)?;
        Ok(Self(bytes))
    }
}

/// What a column of sealed values is written with, of any class: the column's own query says
/// which it takes.
impl<C: seal::Class> From<&seal::Ciphertext<C>> for SealedBytea {
    fn from(ciphertext: &seal::Ciphertext<C>) -> Self {
        let bytes = ciphertext.as_bytes();
        // What `seal` makes holds the rule, which is what this relies on.
        assert_eq!(Self::rule(bytes), Ok(()), "{} bytes", bytes.len());
        Self(bytes.to_vec())
    }
}

impl ToSql<sql_types::SealedBytea, Pg> for SealedBytea {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Binary, Pg>::to_sql(self.0.as_slice(), &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `SealedBytea` that holds it.
impl FromSql<sql_types::SealedBytea, Pg> for SealedBytea {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let bytes: Vec<u8> = FromSql::<Binary, Pg>::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a sealed_bytea that {error}").into())
    }
}

/// A blind index's tag, the `bidx` domain: exactly the [`bidx::TAG_BYTES`] of an HMAC-SHA256, so a
/// short one is refused, and so is a ciphertext, which is always longer. Bytes of that length that
/// no key made aren't, as only the key tells.
///
/// A column of tags is written from a [`bidx::Tag`], with [`From`], and so holds what an index
/// made. [`TryFrom`] is for what a row gives back, which can be anything that the domain lets
/// through. Each column's own query takes the tag type of its index, so a tag of another index
/// doesn't compile there.
///
/// The column takes this and no raw bytes:
///
/// ```compile_fail,E0277
/// use db::{prelude::*, schema::samples};
///
/// let _ = samples::secret_bidx.eq([0_u8; 32]);
/// ```
///
/// and the field is private:
///
/// ```compile_fail,E0423
/// let _ = db::types::Bidx([0; 32]);
/// ```
#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::Bidx)]
pub struct Bidx([u8; bidx::TAG_BYTES]);

impl Deref for Bidx {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Why bytes aren't a [`Bidx`]: there are this many, which isn't 32.
#[derive(Debug, PartialEq)]
pub struct BidxError(pub usize);

impl fmt::Display for BidxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(bytes) = self;
        write!(formatter, "is {bytes} bytes, where a tag is {}", bidx::TAG_BYTES)
    }
}

impl std::error::Error for BidxError {}

impl TryFrom<Vec<u8>> for Bidx {
    type Error = BidxError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        let tag = <[u8; bidx::TAG_BYTES]>::try_from(bytes.as_slice());
        tag.map(Self).map_err(|_| BidxError(bytes.len()))
    }
}

/// What a column of tags is written with, of any index: the column's own query says which it
/// takes.
impl<T: bidx::Tag> From<&T> for Bidx {
    fn from(tag: &T) -> Self {
        Self(*tag.as_bytes())
    }
}

impl ToSql<sql_types::Bidx, Pg> for Bidx {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Binary, Pg>::to_sql(self.0.as_slice(), &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `Bidx` that holds it.
impl FromSql<sql_types::Bidx, Pg> for Bidx {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let bytes: Vec<u8> = FromSql::<Binary, Pg>::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a bidx that {error}").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_any_bytes_but_none() {
        for bytes in [&[0][..], &[1], &[0, 0], &[0xff, 0, 0x7f]] {
            let taken = NonEmptyBytea::try_from(bytes.to_vec()).unwrap();

            assert_eq!(&*taken, bytes);
            assert_eq!(taken.into_vec(), bytes);
        }
        assert_eq!(NonEmptyBytea::try_from(Vec::new()), Err(NonEmptyByteaError));
    }

    /// The fewest bytes that hold something sealed, a NUL first, and the edges either side.
    #[test]
    fn takes_more_than_an_id_a_nonce_and_a_tag_with_a_nul_first() {
        let least = seal::OVERHEAD_BYTES + 1;
        for bytes in [vec![0; least], [vec![0, 1], vec![0xff; least]].concat()] {
            let taken = SealedBytea::try_from(bytes.clone()).unwrap();

            assert_eq!(&*taken, bytes.as_slice());
            assert_eq!(taken.into_vec(), bytes);
        }
        let short = SealedBytea::try_from(vec![0; least - 1]);
        assert_eq!(short, Err(SealedByteaError::TooShort(least - 1)));
        assert_eq!(SealedBytea::try_from(Vec::new()), Err(SealedByteaError::TooShort(0)));
        let text = SealedBytea::try_from(vec![b'1'; least]);
        assert_eq!(text, Err(SealedByteaError::NoKeyId));
    }

    #[test]
    fn takes_a_ciphertext_of_each_class_as_it_is() {
        use seal::{Regular, Seal, Sensitive};

        let cipher = seal::testing::cipher();
        let sensitive = cipher.seal::<Sensitive>(b"a").unwrap();
        assert_eq!(&*SealedBytea::from(&sensitive), sensitive.as_bytes());
        let regular = cipher.seal::<Regular>(b"a").unwrap();
        assert_eq!(&*SealedBytea::from(&regular), regular.as_bytes());
    }

    /// Exactly 32 bytes, of any value, and the edges either side.
    #[test]
    fn takes_32_bytes_and_no_other_count() {
        for bytes in [vec![0; 32], (0..32).collect()] {
            assert_eq!(&*Bidx::try_from(bytes.clone()).unwrap(), bytes.as_slice());
        }
        for count in [0, 1, 31, 33, 64] {
            assert_eq!(Bidx::try_from(vec![0; count]), Err(BidxError(count)), "{count}");
        }
    }

    #[test]
    fn takes_a_tag_as_it_is() {
        use bidx::{SampleSecretLowerBidx, Tag};

        let tag = SampleSecretLowerBidx::generate(&bidx::testing::indexes(), "a");
        assert_eq!(&*Bidx::from(&tag), tag.as_bytes());
    }
}
