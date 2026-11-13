use database::{prelude::*, schema::samples, types::NonNegativeBigint};

let zero = NonNegativeBigint::try_from(0).unwrap();
let _ = samples::positive_bigint.eq(zero);
