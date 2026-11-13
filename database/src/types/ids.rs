use std::ops::Deref;

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Integer,
};

macro_rules! diesel_ids {
    ($($id:ident),+ $(,)?) => {
        $(
            #[derive(Debug, Clone, Copy, AsExpression, FromSqlRow)]
            #[diesel(sql_type = Integer)]
            pub struct $id(i32);

            impl Deref for $id {
                type Target = i32;

                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }

            impl FromSql<Integer, Pg> for $id {
                fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
                    FromSql::<Integer, Pg>::from_sql(bytes).map(Self)
                }
            }

            impl ToSql<Integer, Pg> for $id {
                fn to_sql<'bytes>(
                    &'bytes self,
                    out: &mut Output<'bytes, '_, Pg>,
                ) -> serialize::Result {
                    ToSql::<Integer, Pg>::to_sql(&self.0, &mut out.reborrow())
                }
            }
        )+
    };
}

diesel_ids!(SampleId);
