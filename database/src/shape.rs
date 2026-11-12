//! What [`crate::Run`] gives rows of: the SQL types that are [`Shape`], and no other. A struct
//! selected with `T::as_select()` or `T::as_returning()`, which diesel types as `AsSelect<T, Pg>`,
//! or one value. A tuple of columns isn't one, and neither is the default select, which is a tuple
//! of every column. `queries.rs` says why.
//!
//! The values are a list, written out. A blanket impl over diesel's `SingleValue`, next to the one
//! for `AsSelect`, would fail with E0119, as diesel could make `SelectBy` a `SingleValue` in a
//! later version. So a type that isn't here is refused, alone, as a tuple is: a query that selects
//! one value of it fails to compile until the type is added here. That covers each domain, which
//! `dev schema` prints into `schema::sql_types`, a generated file, and so not into its impls.

use diesel::{
    Selectable,
    dsl::AsSelect,
    pg::Pg,
    sql_types::{BigInt, Bool, Bytea, Integer, Nullable, SmallInt, Text, Timestamptz, Uuid},
};

use crate::{
    connection::sealed::Shape,
    schema::sql_types::{
        BlindIndex, NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger,
        NonNegativeSmallint, PositiveBigint, PositiveInteger, PositiveSmallint, SealedRegular,
        SealedSensitive, Tautology, Uuidv7,
    },
};

/// A struct, whose fields name its columns, or an `Option` of one, which `Option::<T>::as_select()`
/// gives from the right of a left join.
impl<T: Selectable<Pg>> Shape for AsSelect<T, Pg> {}

/// A value that may be NULL, such as a nullable column or a `max()`. A struct is never one: diesel
/// makes only a single value nullable, so a struct that may be missing is an `Option` of it.
impl<T: Shape> Shape for Nullable<T> {}

/// Generates `impl Shape for $type {}`, for each type of one value.
macro_rules! shapes_of_one_value {
    ($($type:ty),+ $(,)?) => {
        $(impl Shape for $type {})+
    };
}

// The types of Postgres that a column, a count or a function here gives.
shapes_of_one_value!(Bool, SmallInt, Integer, BigInt, Text, Bytea, Timestamptz, Uuid);

// Each domain, in the order of `schema::sql_types`.
shapes_of_one_value!(
    BlindIndex,
    NonEmptyBytea,
    NonEmptyText,
    NonNegativeBigint,
    NonNegativeInteger,
    NonNegativeSmallint,
    PositiveBigint,
    PositiveInteger,
    PositiveSmallint,
    SealedRegular,
    SealedSensitive,
    Tautology,
    Uuidv7,
);
