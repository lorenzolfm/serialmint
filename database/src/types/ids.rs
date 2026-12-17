macro_rules! diesel_ids {
    ($($id:ident($integer:ty) as $sql:ident),+ $(,)?) => {
        $(
            #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
            #[derive(diesel::expression::AsExpression, diesel::deserialize::FromSqlRow)]
            #[diesel(sql_type = diesel::sql_types::$sql)]
            pub struct $id($integer);

            impl std::ops::Deref for $id {
                type Target = $integer;

                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }

            impl diesel::deserialize::FromSql<diesel::sql_types::$sql, diesel::pg::Pg> for $id {
                fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                    diesel::deserialize::FromSql::<
                        diesel::sql_types::$sql,
                        diesel::pg::Pg,
                    >::from_sql(bytes)
                    .map(Self)
                }
            }

            impl diesel::serialize::ToSql<diesel::sql_types::$sql, diesel::pg::Pg> for $id {
                fn to_sql<'bytes>(
                    &'bytes self,
                    out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
                ) -> diesel::serialize::Result {
                    diesel::serialize::ToSql::<diesel::sql_types::$sql, diesel::pg::Pg>::to_sql(
                        &self.0,
                        &mut out.reborrow(),
                    )
                }
            }
        )+
    };
}

diesel_ids!(
    AdminUserId(i32) as Integer,
    AdminSessionId(i64) as BigInt,
    AdminAuthAttemptId(i64) as BigInt,
    AdminTotpEnrolmentId(i64) as BigInt,
    AdminTotpId(i32) as Integer,
    AdminLogId(i64) as BigInt,
    AdminPermissionId(i64) as BigInt,
    AdminPasskeyId(i32) as Integer,
    KeysetRowId(i32) as Integer,
    MintQuoteId(i64) as BigInt,
    MeltQuoteId(i64) as BigInt,
);

impl AdminUserId {
    #[must_use]
    pub fn from_positive(id: i64) -> Option<Self> {
        let narrow = i32::try_from(id).ok()?;
        (narrow > 0).then_some(Self(narrow))
    }
}

impl AdminLogId {
    #[must_use]
    pub const fn from_positive(id: i64) -> Option<Self> {
        if id > 0 { Some(Self(id)) } else { None }
    }
}

impl MeltQuoteId {
    #[must_use]
    pub const fn from_positive(id: i64) -> Option<Self> {
        if id > 0 { Some(Self(id)) } else { None }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn admin_user_id_from_positive_accepts_only_positive_i32_values() {
        assert_eq!(crate::types::AdminUserId::from_positive(-1), None);
        assert_eq!(crate::types::AdminUserId::from_positive(0), None);
        assert_eq!(crate::types::AdminUserId::from_positive(i64::from(i32::MAX) + 1), None);
        assert_eq!(crate::types::AdminUserId::from_positive(1).map(|id| *id), Some(1));
        assert_eq!(
            crate::types::AdminUserId::from_positive(i64::from(i32::MAX)).map(|id| *id),
            Some(i32::MAX),
        );
    }

    #[test]
    fn admin_log_id_from_positive_accepts_only_positive_values() {
        assert_eq!(crate::types::AdminLogId::from_positive(-1), None);
        assert_eq!(crate::types::AdminLogId::from_positive(0), None);
        assert_eq!(crate::types::AdminLogId::from_positive(1).map(|id| *id), Some(1),);
        assert_eq!(crate::types::AdminLogId::from_positive(42).map(|id| *id), Some(42),);
    }

    #[test]
    fn melt_quote_id_from_positive_accepts_only_positive_values() {
        assert_eq!(crate::types::MeltQuoteId::from_positive(-1), None);
        assert_eq!(crate::types::MeltQuoteId::from_positive(0), None);
        assert_eq!(crate::types::MeltQuoteId::from_positive(1).map(|id| *id), Some(1),);
        assert_eq!(crate::types::MeltQuoteId::from_positive(42).map(|id| *id), Some(42),);
    }
}
