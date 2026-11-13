use crate::{Cipher, Key, Keys, key::KEY_BYTES};

const SENSITIVE: [u8; KEY_BYTES] = [0x53; KEY_BYTES];
const REGULAR: [u8; KEY_BYTES] = [0x52; KEY_BYTES];

#[must_use]
pub fn cipher() -> Cipher {
    let cipher = Cipher::new(Keys {
        sensitive: Key(Box::new(SENSITIVE.into())),
        regular: Key(Box::new(REGULAR.into())),
    });
    #[expect(clippy::expect_used, reason = "the two keys above differ")]
    cipher.expect("the testing keys differ")
}
