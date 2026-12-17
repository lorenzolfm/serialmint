#[derive(Debug, PartialEq)]
pub struct NotPositive;

impl std::fmt::Display for NotPositive {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not positive")
    }
}

impl std::error::Error for NotPositive {}

#[derive(Debug, PartialEq)]
pub struct Negative;

impl std::fmt::Display for Negative {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is negative")
    }
}

impl std::error::Error for Negative {}

macro_rules! integer {
    (
        $(#[$doc:meta])*
        $name:ident($integer:ty) as $domain:literal over $base:ident,
        at least $least:literal or $error:ident
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        #[derive(diesel::expression::AsExpression, diesel::deserialize::FromSqlRow)]
        #[diesel(sql_type = crate::schema::sql_types::$name)]
        pub struct $name($integer);

        impl std::ops::Deref for $name {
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

        crate::types::sql::delegate_to_sql!(
            $name as crate::schema::sql_types::$name => $base,
            |value| &value.0,
        );

        crate::types::sql::delegate_from_sql!(
            $name as crate::schema::sql_types::$name => $base($integer),
            |value| Self::try_from(value)
                .map_err(|error| format!(concat!("a ", $domain, " that {}"), error).into()),
        );
    };
}

integer! {
    PositiveSmallint(i16) as "positive_smallint" over SmallInt,
    at least 1 or NotPositive
}

integer! {
    PositiveInteger(i32) as "positive_integer" over Integer,
    at least 1 or NotPositive
}

integer! {
    PositiveBigint(i64) as "positive_bigint" over BigInt,
    at least 1 or NotPositive
}

integer! {
    NonNegativeSmallint(i16) as "non_negative_smallint" over SmallInt,
    at least 0 or Negative
}

integer! {
    NonNegativeInteger(i32) as "non_negative_integer" over Integer,
    at least 0 or Negative
}

integer! {
    NonNegativeBigint(i64) as "non_negative_bigint" over BigInt,
    at least 0 or Negative
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_takes_its_least_and_above_and_refuses_below() {
        assert_eq!(crate::types::integer::PositiveSmallint::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(
            crate::types::integer::PositiveSmallint::try_from(i16::MAX).map(|value| *value),
            Ok(i16::MAX)
        );
        assert_eq!(
            crate::types::integer::PositiveSmallint::try_from(0),
            Err(crate::types::integer::NotPositive)
        );
        assert_eq!(
            crate::types::integer::PositiveSmallint::try_from(i16::MIN),
            Err(crate::types::integer::NotPositive)
        );

        assert_eq!(crate::types::integer::PositiveInteger::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(
            crate::types::integer::PositiveInteger::try_from(i32::MAX).map(|value| *value),
            Ok(i32::MAX)
        );
        assert_eq!(
            crate::types::integer::PositiveInteger::try_from(0),
            Err(crate::types::integer::NotPositive)
        );
        assert_eq!(
            crate::types::integer::PositiveInteger::try_from(i32::MIN),
            Err(crate::types::integer::NotPositive)
        );

        assert_eq!(crate::types::integer::PositiveBigint::try_from(1).map(|value| *value), Ok(1));
        assert_eq!(
            crate::types::integer::PositiveBigint::try_from(i64::MAX).map(|value| *value),
            Ok(i64::MAX)
        );
        assert_eq!(
            crate::types::integer::PositiveBigint::try_from(0),
            Err(crate::types::integer::NotPositive)
        );
        assert_eq!(
            crate::types::integer::PositiveBigint::try_from(i64::MIN),
            Err(crate::types::integer::NotPositive)
        );

        assert_eq!(
            crate::types::integer::NonNegativeSmallint::try_from(0).map(|value| *value),
            Ok(0)
        );
        assert_eq!(
            crate::types::integer::NonNegativeSmallint::try_from(i16::MAX).map(|value| *value),
            Ok(i16::MAX)
        );
        assert_eq!(
            crate::types::integer::NonNegativeSmallint::try_from(-1),
            Err(crate::types::integer::Negative)
        );
        assert_eq!(
            crate::types::integer::NonNegativeSmallint::try_from(i16::MIN),
            Err(crate::types::integer::Negative)
        );

        assert_eq!(
            crate::types::integer::NonNegativeInteger::try_from(0).map(|value| *value),
            Ok(0)
        );
        assert_eq!(
            crate::types::integer::NonNegativeInteger::try_from(i32::MAX).map(|value| *value),
            Ok(i32::MAX)
        );
        assert_eq!(
            crate::types::integer::NonNegativeInteger::try_from(-1),
            Err(crate::types::integer::Negative)
        );
        assert_eq!(
            crate::types::integer::NonNegativeInteger::try_from(i32::MIN),
            Err(crate::types::integer::Negative)
        );

        assert_eq!(
            crate::types::integer::NonNegativeBigint::try_from(0).map(|value| *value),
            Ok(0)
        );
        assert_eq!(
            crate::types::integer::NonNegativeBigint::try_from(i64::MAX).map(|value| *value),
            Ok(i64::MAX)
        );
        assert_eq!(
            crate::types::integer::NonNegativeBigint::try_from(-1),
            Err(crate::types::integer::Negative)
        );
        assert_eq!(
            crate::types::integer::NonNegativeBigint::try_from(i64::MIN),
            Err(crate::types::integer::Negative)
        );
    }
}
