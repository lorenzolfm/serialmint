use std::{fmt, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Bool,
};

use crate::schema::sql_types;

#[derive(Debug, Clone, Copy, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::Tautology)]
pub struct Tautology;

impl Deref for Tautology {
    type Target = bool;

    fn deref(&self) -> &Self::Target {
        &true
    }
}

#[derive(Debug, PartialEq)]
pub struct NotTrue;

impl fmt::Display for NotTrue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is not true")
    }
}

impl std::error::Error for NotTrue {}

impl TryFrom<bool> for Tautology {
    type Error = NotTrue;

    fn try_from(value: bool) -> Result<Self, Self::Error> {
        if value { Ok(Self) } else { Err(NotTrue) }
    }
}

impl ToSql<sql_types::Tautology, Pg> for Tautology {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Bool, Pg>::to_sql(&true, &mut out.reborrow())
    }
}

impl FromSql<sql_types::Tautology, Pg> for Tautology {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let value: bool = FromSql::<Bool, Pg>::from_sql(bytes)?;
        Self::try_from(value).map_err(|error| format!("a tautology that {error}").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_true_and_refuses_false() {
        assert_eq!(Tautology::try_from(true).map(|value| *value), Ok(true));
        assert_eq!(Tautology::try_from(false), Err(NotTrue));
    }
}
