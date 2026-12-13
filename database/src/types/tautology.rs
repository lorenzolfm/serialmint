#[derive(diesel::expression::AsExpression, diesel::deserialize::FromSqlRow)]
#[diesel(sql_type = crate::schema::sql_types::Tautology)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tautology;

impl std::ops::Deref for Tautology {
    type Target = bool;

    fn deref(&self) -> &Self::Target {
        &true
    }
}

#[derive(Debug, PartialEq)]
pub struct NotTrue;

impl std::fmt::Display for NotTrue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

crate::types::sql::delegate_to_sql!(
    Tautology as crate::schema::sql_types::Tautology => Bool,
    |value| &**value,
);

crate::types::sql::delegate_from_sql!(
    Tautology as crate::schema::sql_types::Tautology => Bool(bool),
    try_from "a tautology that",
);

#[cfg(test)]
mod tests {
    #[test]
    fn takes_true_and_refuses_false() {
        assert_eq!(
            crate::types::tautology::Tautology::try_from(true).map(|value| *value),
            Ok(true)
        );
        assert_eq!(
            crate::types::tautology::Tautology::try_from(false),
            Err(crate::types::tautology::NotTrue)
        );
    }
}
