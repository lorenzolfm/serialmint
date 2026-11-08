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
#[derive(Debug, Clone, PartialEq, Eq, Hash, AsExpression, FromSqlRow)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
}
