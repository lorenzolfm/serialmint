use crate::{Indexes, KEY_BYTES, Key};

const KEY: [u8; KEY_BYTES] = [0x42; KEY_BYTES];

#[must_use]
pub fn indexes() -> Indexes {
    Indexes::new(&Key(Box::new(KEY.into())))
}
