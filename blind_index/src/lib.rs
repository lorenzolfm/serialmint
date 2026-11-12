//! A blind index: an HMAC-SHA256 tag of a value under a secret key, stored beside the value's
//! ciphertext, so that a column that `seal` encrypts can still be searched by equality and kept
//! unique. Two ciphertexts of one value differ, as each has a nonce of its own, so they can't be
//! compared, but the value's tag is the same every time.
//!
//! An index is a function from a value to that index's tag, such as
//! [`SampleSecretLowerBlindIndex::generate`]. It normalizes the value first and then takes the
//! HMAC, so two spellings of one value give one tag. Each index has a tag type of its own, so a tag
//! made under another key, or from another normalization, doesn't compile where this one goes: a
//! column takes its own index's type, and no other's.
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
//! let _ = blind_index::SampleSecretLowerBlindIndex([0; 32]);
//! ```
//!
//! and no bytes become one:
//!
//! ```compile_fail,E0277
//! let _: blind_index::SampleSecretLowerBlindIndex = [0_u8; 32].into();
//! ```
//!
//! where its index's function does, so each error above is about the tag:
//!
//! ```
//! let _: blind_index::SampleSecretLowerBlindIndex =
//!     blind_index::SampleSecretLowerBlindIndex::generate(&blind_index::testing::indexes(), "a");
//! ```
//!
//! A copy renames the sample's index to its own, and adds one as a tag type here, with its
//! `generate` and its [`Tag`], and a column of `database`'s `blind_index` domain that a query
//! writes it to. One that is under a key of its own, as a second key is a second [`Key`], adds that
//! as a field of [`Indexes`] and as a setting in `src/environment.rs`, and its tag types never
//! share a column with the first key's. A change to how an index hashes or normalizes orphans every
//! tag that is stored, and so does a change to the key: each has to be computed again, as below. A
//! new toolchain can be such a change, as [`SampleSecretLowerBlindIndex::generate`] says.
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
//! - It writes the key check's tag too, `key_checks.blind_index`, of [`KeyCheckBlindIndex`], where
//!   the key changed, in the same transaction, with `key_checks_fixed` off as
//!   `samples_archive_once` is: else every boot under the new key stops, as `src/keys.rs` says.
//! - Then `KNOWN` and the Unicode version in `tests/blind_index.rs` move on to what the new code
//!   gives.
//!
//! # Wiping the key
//!
//! A [`Key`] and [`Indexes`] wipe what they hold when they are dropped, and each holds it on the
//! heap, so that a move of one leaves no copy behind. So does the text of a key once it is parsed.
//! What `sha2` puts on the stack as it hashes is its own, and so is the copy of the HMAC that each
//! tag starts from, which `hmac` and `sha2` wipe when it is dropped, but which a move can leave on
//! the stack: the state it holds is the key's, after its first block. So is the HMAC that
//! [`Indexes::new`] boxes: `Hmac::new` gives it by value, which Rust doesn't promise to build in
//! the box, so a copy of that state can stay where it was built, and `hmac` has no way to build one
//! in place.

#[cfg(feature = "testing")]
pub mod testing;

use std::str::FromStr;

use hmac::{
    EagerHash, Hmac, KeyInit, Mac,
    block_api::HmacCore,
    digest::block_api::{Buffer, CoreProxy},
};
use sha2::Sha256;
use zeroize::{ZeroizeOnDrop, Zeroizing};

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
/// let key: blind_index::Key = format!("{}==", "A".repeat(86)).parse().unwrap();
/// let _ = format!("{key:?}");
/// ```
///
/// ```compile_fail,E0277
/// let key: blind_index::Key = format!("{}==", "A".repeat(86)).parse().unwrap();
/// let _ = format!("{key}");
/// ```
///
/// where this compiles, so each error above is about the format and not about the key:
///
/// ```
/// let key: blind_index::Key = format!("{}==", "A".repeat(86)).parse().unwrap();
/// let _ = std::hint::black_box(key);
/// ```
///
/// It is wiped when it is dropped, by the `Zeroizing` that holds the bytes, and no `Drop` of its
/// own. The bytes are on the heap, written there once, so that a move of a key, or of what holds
/// one, moves a pointer and leaves no copy of them behind. The checks below hold both.
pub struct Key(pub(crate) Box<Zeroizing<[u8; KEY_BYTES]>>);

impl ZeroizeOnDrop for Key {}

// What the box holds wipes itself, so a field that stops doing so fails to build here, and a key
// is the box's pointer and no more.
const _: fn(&Key) = |key| wipes(&*key.0);
const _: () = assert!(size_of::<Key>() == size_of::<usize>());

/// Why text isn't a [`Key`]: not base64, or base64 of other than 64 bytes. Neither case holds the
/// text, which may be most of a key.
pub type KeyError = keytext::KeyError<KEY_BYTES>;

impl FromStr for Key {
    type Err = KeyError;

    /// Decoded as `keytext` decodes every key, into bytes that are wiped whether they are a key or
    /// not, and that stay where they are put.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        keytext::decode(text).map(Self)
    }
}

/// Every index, on the key that [`Key`] holds, ready to make a tag. No `Debug`, as it holds the
/// key.
pub struct Indexes {
    /// The HMAC under the key, which each tag starts from a copy of. On the heap, so that a move
    /// of the indexes moves a pointer and leaves no copy of it behind.
    mac: Box<Hmac<Sha256>>,
}

/// No `Drop` of its own, as the HMAC's parts wipe themselves, which the checks below hold.
impl ZeroizeOnDrop for Indexes {}

// `hmac` marks no HMAC `ZeroizeOnDrop`, though each of its parts is, so the checks name the parts:
// its buffer, and its core, which is two of SHA-256's, one keyed with each pad. So an HMAC built
// without `sha2`'s `zeroize` fails to build here, as does one without `digest`'s, which `hmac`'s
// and `sha2`'s each turn on, and which wipes the buffer.
// The core named is the one that the indexes' HMAC holds, or the next two checks fail to build.
// And the indexes are the box's pointer and no more.
const _: fn(&<Sha256 as EagerHash>::Core, &Buffer<HmacCore<Sha256>>) = |core, buffer| {
    wipes(core);
    wipes(buffer);
};
const _: fn(&Indexes) -> &Hmac<Sha256> = |indexes| &indexes.mac;
const _: fn(<Hmac<Sha256> as CoreProxy>::Core) -> HmacCore<Sha256> = |core| core;
const _: () = assert!(size_of::<Indexes>() == size_of::<usize>());

/// Builds where what it is given wipes itself when it is dropped: a check at compile time, of the
/// closures above, which never run.
const fn wipes<T: ZeroizeOnDrop>(_: &T) {}

impl Indexes {
    #[must_use]
    pub fn new(key: &Key) -> Self {
        // From a reference to the key's bytes, so that no copy of them is made on the stack.
        Self { mac: Box::new(Hmac::new((&**key.0).into())) }
    }

    /// The HMAC of `normalized`, which an index's function has normalized.
    fn tag(&self, normalized: &str) -> [u8; TAG_BYTES] {
        // The HMAC and not its box, on the stack, where `finalize` drops it, and so wipes it. A
        // clone of the box would put a copy on the heap that `finalize` moves out of, and the box
        // would then free it without a wipe. The type is written, so that one fails to build.
        let mut mac: Hmac<Sha256> = Hmac::clone(&self.mac);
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

    impl Sealed for super::SampleSecretLowerBlindIndex {}
    impl Sealed for super::KeyCheckBlindIndex {}
}

/// The tag of a sample's secret, lowercased: the index that `samples.secret_blind_index` holds.
#[derive(Debug, PartialEq)]
pub struct SampleSecretLowerBlindIndex([u8; TAG_BYTES]);

impl SampleSecretLowerBlindIndex {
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
    /// `tests/blind_index.rs` pins the version, so that such a toolchain fails there first.
    #[must_use]
    pub fn generate(indexes: &Indexes, secret: &str) -> Self {
        Self(indexes.tag(&secret.to_lowercase()))
    }
}

impl Tag for SampleSecretLowerBlindIndex {
    fn as_bytes(&self) -> &[u8; TAG_BYTES] {
        &self.0
    }
}

/// The tag that `key_checks.blind_index` holds, of a value that no secret is: what the first boot
/// records under its `BLIND_INDEX_KEY`, so that a boot under another is told by the tag that it
/// makes of the same value, and stops before it tags a secret.
#[derive(Debug, PartialEq)]
pub struct KeyCheckBlindIndex([u8; TAG_BYTES]);

impl KeyCheckBlindIndex {
    /// What it is the tag of. A NUL first, which no secret holds, as
    /// `database::types::NonEmptyText` refuses one, nor its lowercase, so it is never a sample's
    /// tag. A change to it orphans the tag that every database holds, as `tests/blind_index.rs`
    /// pins.
    const VALUE: &str = "\0key check";

    #[must_use]
    pub fn generate(indexes: &Indexes) -> Self {
        Self(indexes.tag(Self::VALUE))
    }
}

impl Tag for KeyCheckBlindIndex {
    fn as_bytes(&self) -> &[u8; TAG_BYTES] {
        &self.0
    }
}
