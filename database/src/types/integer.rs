use std::{fmt, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::{BigInt, Integer, SmallInt},
};

use crate::schema::sql_types;

#[derive(Debug, PartialEq)]
pub struct NotPositive;

impl fmt::Display for NotPositive {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is not positive")
    }
}

impl std::error::Error for NotPositive {}

#[derive(Debug, PartialEq)]
pub struct Negative;

impl fmt::Display for Negative {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is negative")
    }
}

impl std::error::Error for Negative {}

macro_rules! integer {
    (
        $(#[$doc:meta])*
        $name:ident($integer:ty) as $domain:literal over $base:ty,
        at least $least:literal or $error:ident
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, AsExpression, FromSqlRow)]
        #[diesel(sql_type = sql_types::$name)]
        pub struct $name($integer);

        impl Deref for $name {
            type Target = $integer;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl TryFrom<$integer> for $name {
            type Error = $error;

            fn try_from(value: $integer) -> Result<Self, Self::Error> {
                if value < $least {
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

        impl FromSql<sql_types::$name, Pg> for $name {
            fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
                let value: $integer = FromSql::<$base, Pg>::from_sql(bytes)?;
                Self::try_from(value)
                    .map_err(|error| format!(concat!("a ", $domain, " that {}"), error).into())
            }
        }
    };
}

integer! {
    PositiveSmallint(i16) as "positive_smallint" over SmallInt, at least 1 or NotPositive
}

integer! {
    PositiveInteger(i32) as "positive_integer" over Integer, at least 1 or NotPositive
}

integer! {
    PositiveBigint(i64) as "positive_bigint" over BigInt, at least 1 or NotPositive
}

integer! {
    NonNegativeSmallint(i16) as "non_negative_smallint" over SmallInt, at least 0 or Negative
}

integer! {
    NonNegativeInteger(i32) as "non_negative_integer" over Integer, at least 0 or Negative
}

integer! {
    NonNegativeBigint(i64) as "non_negative_bigint" over BigInt, at least 0 or Negative
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_takes_its_least_and_above_and_refuses_below() {
        assert_eq!(PositiveSmallint::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(PositiveSmallint::try_from(i16::MAX).map(|value| *value), Ok(i16::MAX));
        assert_eq!(PositiveSmallint::try_from(0), Err(NotPositive));
        assert_eq!(PositiveSmallint::try_from(i16::MIN), Err(NotPositive));

        assert_eq!(PositiveInteger::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(PositiveInteger::try_from(i32::MAX).map(|value| *value), Ok(i32::MAX));
        assert_eq!(PositiveInteger::try_from(0), Err(NotPositive));
        assert_eq!(PositiveInteger::try_from(i32::MIN), Err(NotPositive));

        assert_eq!(PositiveBigint::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(PositiveBigint::try_from(i64::MAX).map(|value| *value), Ok(i64::MAX));
        assert_eq!(PositiveBigint::try_from(0), Err(NotPositive));
        assert_eq!(PositiveBigint::try_from(i64::MIN), Err(NotPositive));

        assert_eq!(NonNegativeSmallint::try_from(0).map(|value| *value), Ok(0));
        assert_eq!(NonNegativeSmallint::try_from(i16::MAX).map(|value| *value), Ok(i16::MAX));
        assert_eq!(NonNegativeSmallint::try_from(-1), Err(Negative));
        assert_eq!(NonNegativeSmallint::try_from(i16::MIN), Err(Negative));

        assert_eq!(NonNegativeInteger::try_from(0).map(|value| *value), Ok(0));
        assert_eq!(NonNegativeInteger::try_from(i32::MAX).map(|value| *value), Ok(i32::MAX));
        assert_eq!(NonNegativeInteger::try_from(-1), Err(Negative));
        assert_eq!(NonNegativeInteger::try_from(i32::MIN), Err(Negative));

        assert_eq!(NonNegativeBigint::try_from(0).map(|value| *value), Ok(0));
        assert_eq!(NonNegativeBigint::try_from(i64::MAX).map(|value| *value), Ok(i64::MAX));
        assert_eq!(NonNegativeBigint::try_from(-1), Err(Negative));
        assert_eq!(NonNegativeBigint::try_from(i64::MIN), Err(Negative));
    }
}
