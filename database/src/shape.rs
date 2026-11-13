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

impl<T: Selectable<Pg>> Shape for AsSelect<T, Pg> {}

impl<T: Shape> Shape for Nullable<T> {}

macro_rules! shapes_of_one_value {
    ($($type:ty),+ $(,)?) => {
        $(impl Shape for $type {})+
    };
}

shapes_of_one_value!(Bool, SmallInt, Integer, BigInt, Text, Bytea, Timestamptz, Uuid);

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
