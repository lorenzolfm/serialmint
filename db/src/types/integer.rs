//! Integers above zero, and integers of zero or above, at each of Postgres's three widths. Each
//! width is a domain of its own, so a column of one takes that type and no other:
//!
//! ```compile_fail,E0277
//! use db::{prelude::*, schema::samples, types::NonNegBigint};
//!
//! let zero = NonNegBigint::try_from(0).unwrap();
//! let _ = samples::pos_bigint.eq(zero);
//! ```
//!
//! The six differ only in their width and their rule, so one macro writes them. cargo-mutants can't
//! mutate what a macro writes, so the tests of each one are what hold its rule.

use std::{fmt, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::{BigInt, Integer, SmallInt},
};

use crate::schema::sql_types;

/// Why an integer isn't one of the types above zero: it is zero, or below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotPositive;

impl fmt::Display for NotPositive {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is not positive")
    }
}

impl std::error::Error for NotPositive {}

/// Why an integer isn't one of the types of zero or above: it is below zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Negative;

impl fmt::Display for Negative {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is negative")
    }
}

impl std::error::Error for Negative {}

/// A type for the domain `$domain` over the base type `$base`, held as `$int`, which takes a value
/// of `$min` or above and refuses the rest with `$error`. `$name` is also the name that diesel
/// prints for the domain in `schema::sql_types`.
macro_rules! integer {
    (
        $(#[$doc:meta])*
        $name:ident($int:ty) as $domain:literal over $base:ty, at least $min:literal or $error:ident
    ) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow,
        )]
        #[diesel(sql_type = sql_types::$name)]
        pub struct $name($int);

        impl Deref for $name {
            type Target = $int;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl TryFrom<$int> for $name {
            type Error = $error;

            fn try_from(value: $int) -> Result<Self, Self::Error> {
                if value < $min {
                    return Err($error);
                }
                Ok(Self(value))
            }
        }

        impl ToSql<sql_types::$name, Pg> for $name {
            fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
                ToSql::<$base, Pg>::to_sql(&self.0, &mut out.reborrow())
            }
        }

        /// A row that breaks the rule fails to decode, and is never one of these that holds it.
        impl FromSql<sql_types::$name, Pg> for $name {
            fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
                let value: $int = FromSql::<$base, Pg>::from_sql(bytes)?;
                Self::try_from(value)
                    .map_err(|error| format!(concat!("a ", $domain, " that {}"), error).into())
            }
        }
    };
}

integer! {
    /// A smallint above zero, the `pos_smallint` domain.
    ///
    /// The column takes this and no raw integer:
    ///
    /// ```compile_fail,E0277
    /// use db::{prelude::*, schema::samples};
    ///
    /// let _ = samples::pos_smallint.eq(1_i16);
    /// ```
    ///
    /// [`TryFrom`] is the only way to one, as the field is private:
    ///
    /// ```compile_fail,E0423
    /// let _ = db::types::PosSmallint(0);
    /// ```
    PosSmallint(i16) as "pos_smallint" over SmallInt, at least 1 or NotPositive
}

integer! {
    /// An integer above zero, the `pos_int` domain.
    ///
    /// The column takes this and no raw integer:
    ///
    /// ```compile_fail,E0277
    /// use db::{prelude::*, schema::samples};
    ///
    /// let _ = samples::pos_int.eq(1_i32);
    /// ```
    ///
    /// [`TryFrom`] is the only way to one, as the field is private:
    ///
    /// ```compile_fail,E0423
    /// let _ = db::types::PosInt(0);
    /// ```
    PosInt(i32) as "pos_int" over Integer, at least 1 or NotPositive
}

integer! {
    /// A bigint above zero, the `pos_bigint` domain.
    ///
    /// The column takes this and no raw integer:
    ///
    /// ```compile_fail,E0277
    /// use db::{prelude::*, schema::samples};
    ///
    /// let _ = samples::pos_bigint.eq(1_i64);
    /// ```
    ///
    /// [`TryFrom`] is the only way to one, as the field is private:
    ///
    /// ```compile_fail,E0423
    /// let _ = db::types::PosBigint(0);
    /// ```
    PosBigint(i64) as "pos_bigint" over BigInt, at least 1 or NotPositive
}

integer! {
    /// A smallint of zero or above, the `non_neg_smallint` domain.
    ///
    /// The column takes this and no raw integer:
    ///
    /// ```compile_fail,E0277
    /// use db::{prelude::*, schema::samples};
    ///
    /// let _ = samples::non_neg_smallint.eq(0_i16);
    /// ```
    ///
    /// [`TryFrom`] is the only way to one, as the field is private:
    ///
    /// ```compile_fail,E0423
    /// let _ = db::types::NonNegSmallint(-1);
    /// ```
    NonNegSmallint(i16) as "non_neg_smallint" over SmallInt, at least 0 or Negative
}

integer! {
    /// An integer of zero or above, the `non_neg_int` domain.
    ///
    /// The column takes this and no raw integer:
    ///
    /// ```compile_fail,E0277
    /// use db::{prelude::*, schema::samples};
    ///
    /// let _ = samples::non_neg_int.eq(0_i32);
    /// ```
    ///
    /// [`TryFrom`] is the only way to one, as the field is private:
    ///
    /// ```compile_fail,E0423
    /// let _ = db::types::NonNegInt(-1);
    /// ```
    NonNegInt(i32) as "non_neg_int" over Integer, at least 0 or Negative
}

integer! {
    /// A bigint of zero or above, the `non_neg_bigint` domain.
    ///
    /// The column takes this and no raw integer:
    ///
    /// ```compile_fail,E0277
    /// use db::{prelude::*, schema::samples};
    ///
    /// let _ = samples::non_neg_bigint.eq(0_i64);
    /// ```
    ///
    /// [`TryFrom`] is the only way to one, as the field is private:
    ///
    /// ```compile_fail,E0423
    /// let _ = db::types::NonNegBigint(-1);
    /// ```
    NonNegBigint(i64) as "non_neg_bigint" over BigInt, at least 0 or Negative
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each type's edges: the least it takes, the one below that, and both ends of its width.
    #[test]
    fn each_takes_its_least_and_above_and_refuses_below() {
        assert_eq!(PosSmallint::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(PosSmallint::try_from(i16::MAX).map(|value| *value), Ok(i16::MAX));
        assert_eq!(PosSmallint::try_from(0), Err(NotPositive));
        assert_eq!(PosSmallint::try_from(i16::MIN), Err(NotPositive));

        assert_eq!(PosInt::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(PosInt::try_from(i32::MAX).map(|value| *value), Ok(i32::MAX));
        assert_eq!(PosInt::try_from(0), Err(NotPositive));
        assert_eq!(PosInt::try_from(i32::MIN), Err(NotPositive));

        assert_eq!(PosBigint::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(PosBigint::try_from(i64::MAX).map(|value| *value), Ok(i64::MAX));
        assert_eq!(PosBigint::try_from(0), Err(NotPositive));
        assert_eq!(PosBigint::try_from(i64::MIN), Err(NotPositive));

        assert_eq!(NonNegSmallint::try_from(0).map(|value| *value), Ok(0));
        assert_eq!(NonNegSmallint::try_from(i16::MAX).map(|value| *value), Ok(i16::MAX));
        assert_eq!(NonNegSmallint::try_from(-1), Err(Negative));
        assert_eq!(NonNegSmallint::try_from(i16::MIN), Err(Negative));

        assert_eq!(NonNegInt::try_from(0).map(|value| *value), Ok(0));
        assert_eq!(NonNegInt::try_from(i32::MAX).map(|value| *value), Ok(i32::MAX));
        assert_eq!(NonNegInt::try_from(-1), Err(Negative));
        assert_eq!(NonNegInt::try_from(i32::MIN), Err(Negative));

        assert_eq!(NonNegBigint::try_from(0).map(|value| *value), Ok(0));
        assert_eq!(NonNegBigint::try_from(i64::MAX).map(|value| *value), Ok(i64::MAX));
        assert_eq!(NonNegBigint::try_from(-1), Err(Negative));
        assert_eq!(NonNegBigint::try_from(i64::MIN), Err(Negative));
    }
}
