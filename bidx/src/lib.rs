//! A blind index: an HMAC-SHA256 tag of a value under a secret key, stored beside the value's
//! ciphertext, so that a column that `seal` encrypts can still be searched by equality and kept
//! unique. Two ciphertexts of one value differ, as each has a nonce of its own, so they can't be
//! compared, but the value's tag is the same every time.
//!
//! An index is a function from a value to that index's tag, such as
//! [`SampleSecretLowerBidx::generate`]. It normalizes the value first and then takes the HMAC, so
//! two spellings of one value give one tag. Each index has a tag type of its own, so a tag made
//! under another key, or from another normalization, doesn't compile where this one goes: a column
//! takes its own index's type, and no other's.
//!
//! There is `generate` and no `verify`. Postgres compares the tags, through the column's index, so
//! a tag never needs checking here.
//!
//! What a tag tells is that two rows hold one value, which is what it is there for. A dump of the
//! database tells no more than that, as no tag can be made without the key. Someone who has the
//! key too can make the tag of each value they guess and find the rows that hold it, and for a
//! value with few possible spellings, such as a CPF, that is every row. So the key is kept as a
//! cipher's key is.
//!
//! A tag comes only from its index's function, so a column of tags holds what was made under the
//! key and nothing else. Its field is private:
//!
//! ```compile_fail,E0603
//! let _ = bidx::SampleSecretLowerBidx([0; 32]);
//! ```
//!
//! and no bytes become one:
//!
//! ```compile_fail,E0277
//! let _: bidx::SampleSecretLowerBidx = [0_u8; 32].into();
//! ```
//!
//! where its index's function does, so each error above is about the tag:
//!
//! ```
//! let _: bidx::SampleSecretLowerBidx =
//!     bidx::SampleSecretLowerBidx::generate(&bidx::testing::indexes(), "a");
//! ```
//!
//! A copy renames the sample's index to its own, and adds one as a tag type here, with its
//! `generate` and its [`Tag`], and a column of `db`'s `bidx` domain that a query writes it to. One
//! that is under a key of its own, as a second key is a second [`Key`], adds that as a field of
//! [`Indexes`] and as a setting in `src/env.rs`, and its tag types never share a column with the
//! first key's. A change to how an index hashes or normalizes orphans every tag that is stored, and
//! so does a change to the key: each has to be computed again, as below. A new toolchain can be
//! such a change, as [`SampleSecretLowerBidx::generate`] says.
//!
//! # Computing the tags again
//!
//! Nothing does it yet, as nothing has needed it, and this is how it is done when something does.
//! A tag that isn't its secret's is a row that is found by no secret, that doesn't refuse a second
//! sample with its own, and that every read of it fails, as the samples' feature holds each row's
//! tag to the secret it opens to.
//!
//! - It is a program of the service's own, and no SQL migration: Postgres has no key, and a tag is
//!   made of the opened secret, so it takes the cipher and the new [`Indexes`] both.
//! - It writes every tag in one transaction, or none. A tag names neither its key nor its
//!   normalization, so the store can't tell a row that was done from one that wasn't, and a run
//!   that stopped halfway would leave both kinds, to be told apart by nothing.
//! - `samples_archive_once` refuses every update but an archive, a tag's too. The transaction
//!   starts with `ALTER TABLE samples DISABLE TRIGGER samples_archive_once` and ends with `ENABLE`,
//!   and the `ALTER` takes a lock that every other writer waits on until it commits, so none of
//!   them writes while the trigger is off.
//! - The unique index checks each row as it is written, and can't be deferred. Two secrets that the
//!   new normalization makes one are two samples with one secret, so the program makes every new
//!   tag first, and stops before it writes where two are the same: which sample keeps the secret is
//!   a person's to say.
//! - A process that makes the old tags writes rows that one making the new ones reads as not
//!   theirs, so the old writers stop before the program runs, and the new ones serve after it.
//! - Then `KNOWN` and the Unicode version in `tests/bidx.rs` move on to what the new code gives.

#[cfg(feature = "testing")]
pub mod testing;

use std::{fmt, str::FromStr};

use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// The bytes of a key: SHA-256's block, which HMAC takes as it is, where it would hash a longer
/// key first.
pub(crate) const KEY_BYTES: usize = 64;
/// The bytes of a tag: what SHA-256 gives.
pub const TAG_BYTES: usize = 32;

/// The key of the indexes, of 64 bytes. Read from base64, as 88 characters, which is what fits on
/// the line of a setting, and never written out: it has no `Debug`, no `Display` and no way back to
/// its bytes, and goes into [`Indexes`] and nowhere else. So an error that holds a key can't print
/// it, and a feature can't reach one.
///
/// ```compile_fail,E0277
/// let key: bidx::Key = format!("{}==", "A".repeat(86)).parse().unwrap();
/// let _ = format!("{key:?}");
/// ```
///
/// ```compile_fail,E0277
/// let key: bidx::Key = format!("{}==", "A".repeat(86)).parse().unwrap();
/// let _ = format!("{key}");
/// ```
///
/// where this compiles, so each error above is about the format and not about the key:
///
/// ```
/// let key: bidx::Key = format!("{}==", "A".repeat(86)).parse().unwrap();
/// let _ = std::hint::black_box(key);
/// ```
pub struct Key(pub(crate) [u8; KEY_BYTES]);

/// Why text isn't a [`Key`]. Neither case holds the text, which may be most of a key.
#[derive(Debug, PartialEq)]
pub enum KeyError {
    /// Not base64 of the standard alphabet, padded.
    NotBase64,
    /// Base64 of this many bytes, which isn't 64.
    Length(usize),
}

impl fmt::Display for KeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBase64 => formatter.write_str("not base64 of the standard alphabet, padded"),
            Self::Length(bytes) => write!(formatter, "{bytes} bytes, where a key is {KEY_BYTES}"),
        }
    }
}

impl std::error::Error for KeyError {}

impl FromStr for Key {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = STANDARD.decode(text).map_err(|_| KeyError::NotBase64)?;
        let key = <[u8; KEY_BYTES]>::try_from(bytes.as_slice());
        key.map(Self).map_err(|_| KeyError::Length(bytes.len()))
    }
}

/// Every index, on the key that [`Key`] holds, ready to make a tag. No `Debug`, as it holds the
/// key.
pub struct Indexes {
    /// The HMAC under the key, which each tag starts from a copy of.
    mac: Hmac<Sha256>,
}

impl Indexes {
    #[must_use]
    pub fn new(key: &Key) -> Self {
        Self { mac: Hmac::new(&key.0.into()) }
    }

    /// The HMAC of `normalized`, which an index's function has normalized.
    fn tag(&self, normalized: &str) -> [u8; TAG_BYTES] {
        let mut mac = self.mac.clone();
        mac.update(normalized.as_bytes());
        mac.finalize().into_bytes().into()
    }
}

/// A tag of an index, as its column is written with. Only this crate's types are one: the trait is
/// sealed.
pub trait Tag: sealed::Sealed {
    /// The bytes that the column stores.
    fn as_bytes(&self) -> &[u8; TAG_BYTES];
}

/// What keeps [`Tag`] to the types of this crate: a trait that no other crate can name.
mod sealed {
    pub trait Sealed {}

    impl Sealed for super::SampleSecretLowerBidx {}
}

/// The tag of a sample's secret, lowercased: the index that `samples.secret_bidx` holds.
#[derive(Debug, PartialEq)]
pub struct SampleSecretLowerBidx([u8; TAG_BYTES]);

impl SampleSecretLowerBidx {
    /// The tag of `secret`, lowercased as Unicode lowercases it, so that `SÃO PAULO` and `são
    /// paulo` give one tag. Nothing else is normalized: a space and a composed or decomposed `ã`
    /// each make a tag of their own.
    ///
    /// The lowercase is the standard library's, from the tables of the Unicode version that the
    /// toolchain was built with. A newer version can give a lowercase to a character that an
    /// older one left as it was, so a toolchain whose Unicode is newer orphans the stored tag of
    /// each secret that holds such a character, as any change to the normalization does: that
    /// sample isn't found by its secret, and the unique index no longer refuses a second one. So
    /// a new toolchain whose Unicode version changed is a reason to compute the tags again, and
    /// `tests/bidx.rs` pins the version, so that such a toolchain fails there first.
    #[must_use]
    pub fn generate(indexes: &Indexes, secret: &str) -> Self {
        Self(indexes.tag(&secret.to_lowercase()))
    }
}

impl Tag for SampleSecretLowerBidx {
    fn as_bytes(&self) -> &[u8; TAG_BYTES] {
        &self.0
    }
}
