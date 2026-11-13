use database::{prelude::*, schema::samples};

let _ = samples::non_empty_bytea.eq(vec![1_u8]);
