//! The ids of rows, each a type of its own that only a row read from the database makes. So a
//! function that takes a [`SampleId`] takes the id of a sample that was stored, and no `i32` that a
//! client sent, a test made up or another table's row holds.
//!
//! The field is private and nothing converts into one, so the code has no way to make one:
//!
//! ```compile_fail,E0423
//! let _ = db::types::SampleId(1);
//! ```
//!
//! ```compile_fail,E0277
//! let _: db::types::SampleId = 1_i32.into();
//! ```
//!
//! `FromSql` is the only way in. diesel calls it on a row that it read, and the code can't call it
//! itself, as a `PgValue` to call it with is only made outside diesel under a feature that this
//! workspace leaves off. `Deref` gives the `i32` back, for the wire. `ToSql` writes it, so that a
//! query can find the row by it.
//!
//! What this can't see is which query diesel read it from: a query that selects some other integer
//! column as a `SampleId` compiles. So each id is selected by the queries in `crate::queries`, and
//! only from its own table's `id`.

use std::ops::Deref;

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Integer,
};

/// For each name, an id over Postgres's `INTEGER`, as an `INT GENERATED ALWAYS AS IDENTITY` key is.
macro_rules! diesel_ids {
    ($($id:ident),+ $(,)?) => {
        $(
            #[doc = concat!("The id of a row that the database gave, as `", stringify!($id), "`.")]
            #[derive(
                Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression, FromSqlRow,
            )]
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
