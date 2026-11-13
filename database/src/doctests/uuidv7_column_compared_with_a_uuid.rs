use database::{prelude::*, schema::samples};

let _ = samples::uuidv7.eq(uuid::Uuid::nil());
