//! A [`Cipher`] on keys that are fixed here, for the tests of this crate and of the crates above
//! it, so that what one test seals another opens. They are in this source, so nothing sealed under
//! them is secret, and the feature is off in what ships.

use crate::{Cipher, Key, Keys, key::KEY_BYTES};

/// The testing key of each class. Each differs from the other, so that a ciphertext whose id is
/// changed to the other class's fails its tag.
const SENSITIVE: [u8; KEY_BYTES] = [0x53; KEY_BYTES];
const REGULAR: [u8; KEY_BYTES] = [0x52; KEY_BYTES];

/// The same keys at every call.
#[must_use]
pub fn cipher() -> Cipher {
    let cipher = Cipher::new(Keys {
        sensitive: Key(Box::new(SENSITIVE.into())),
        regular: Key(Box::new(REGULAR.into())),
    });
    #[expect(clippy::expect_used, reason = "the two keys above differ")]
    cipher.expect("the testing keys differ")
}
