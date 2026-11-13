use database::{prelude::*, schema::samples};

let _ = samples::secret.eq(vec![0_u8; 31]);
