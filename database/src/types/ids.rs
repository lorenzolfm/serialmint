macro_rules! diesel_ids {
    ($($id:ident),+ $(,)?) => {
        $(
            #[derive(Debug, Clone, Copy)]
            #[derive(diesel::expression::AsExpression, diesel::deserialize::FromSqlRow)]
            #[diesel(sql_type = diesel::sql_types::Integer)]
            pub struct $id(i32);

            impl std::ops::Deref for $id {
                type Target = i32;

                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }

            impl diesel::deserialize::FromSql<diesel::sql_types::Integer, diesel::pg::Pg> for $id {
                fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                    diesel::deserialize::FromSql::<
                        diesel::sql_types::Integer,
                        diesel::pg::Pg,
                    >::from_sql(bytes)
                    .map(Self)
                }
            }

            impl diesel::serialize::ToSql<diesel::sql_types::Integer, diesel::pg::Pg> for $id {
                fn to_sql<'bytes>(
                    &'bytes self,
                    out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
                ) -> diesel::serialize::Result {
                    diesel::serialize::ToSql::<diesel::sql_types::Integer, diesel::pg::Pg>::to_sql(
                        &self.0,
                        &mut out.reborrow(),
                    )
                }
            }
        )+
    };
}

diesel_ids!(SampleId);
