use database::{prelude::*, schema::samples};

let _ = samples::secret_blind_index.eq([0_u8; 32]);
