//! [`Indexes`] on a key that is fixed here, for the tests of this crate and of the crates above it,
//! so that the tag that one test makes another finds. It is in this source, so no tag made under it
//! is secret, and the feature is off in what ships.
//!
//! The real HMAC, and no double: one that copied the value into the tag would make two spellings
//! of a value differ, or agree, as the value does, and hide a normalization that is wrong.

use crate::{Indexes, KEY_BYTES, Key};

/// The testing key, which `tests/blind_index.rs` writes in base64 and pins a tag under.
const KEY: [u8; KEY_BYTES] = [0x42; KEY_BYTES];

/// The same indexes at every call.
#[must_use]
pub fn indexes() -> Indexes {
    Indexes::new(&Key(Box::new(KEY.into())))
}
