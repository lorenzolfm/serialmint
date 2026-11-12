//! A value sealed before it reaches the database, and opened on the way out: AES-256-GCM, under a
//! key for each class of data, [`KeyId`]. A dump of the database, or a row that ends up in a log,
//! holds ciphertext and not the value.
//!
//! A ciphertext is the key's id, two bytes, big-endian, then the nonce, 12 bytes, then the sealed
//! value and its tag, 16 bytes. So a stored value names the key that sealed it: opening one needs
//! no map from columns to keys, and a new key can sit beside the old one later. Nothing rotates a
//! key yet, which would re-seal the old rows, and the value that `key_checks` holds of each class
//! with them, or the boot refuses the new key, as `src/keys.rs` says.
//!
//! Each nonce is 96 bits from the OS's RNG. NIST holds random nonces under one key to 2^32 values,
//! where a repeat is still unlikely enough, which is far more than one service seals.
//!
//! No associated data is passed, so a ciphertext copied to another row or column under the same key
//! still opens there. What it holds stays secret and unchanged, but not tied to where it was put.
//!
//! One call seals and one opens, [`Seal::seal`] and [`Open::open`], of one value or of an
//! `Option`, an array, a list or a tuple of them, to a ciphertext for each value, and back, of the
//! same shape, as [`Seals`] and [`Opens`] say. `None` seals to `None`, so an optional column holds
//! `NULL`.
//!
//! A feature takes [`Seal`] and [`Open`], and never sees a key. [`Cipher`] is what implements
//! both, and `testing`, behind the feature of that name, makes one on keys that are fixed. Tests
//! use it, and no fake.
//!
//! A [`Ciphertext`] comes only from [`Seal::seal`], so a column that takes one holds what was
//! sealed and nothing else. Its fields are private:
//!
//! ```compile_fail,E0603
//! let _ = seal::Ciphertext::<seal::Sensitive>(Vec::new(), std::marker::PhantomData);
//! ```
//!
//! Its class is a type, [`Class`], so a column says which class it holds, and a ciphertext of
//! another doesn't compile there. A value sealed under a class that isn't its column's would sit
//! under a key that isn't its own, and open all the same, so [`Open::open`] opens as a class too,
//! the ciphertext's or the one named for bytes, and refuses another's.
//!
//! A [`Key`] and a [`Cipher`] wipe what they hold when they are dropped, and each holds it on the
//! heap, so that a move of one leaves no copy behind. So does the text of a key once it is parsed,
//! and the bytes that [`Open::open`] refuses as not UTF-8. What `aes` and `polyval` put on the
//! stack as they expand a key is theirs, and a plaintext that [`Open::open`] gives is the caller's.
//! What it opened of the values before one that fails is wiped, as the caller never gets it.
//! So is the AES-GCM that [`Cipher::new`] boxes: `Aes256Gcm::new` gives it by value, which Rust
//! doesn't promise to build in the box, so a copy of the key schedule can stay where it was built,
//! and aes-gcm has no way to build one in place.

mod each;
mod key;
#[cfg(feature = "testing")]
pub mod testing;

use std::{fmt, marker::PhantomData};

use aes_gcm::{
    AeadInOut, Aes256Gcm, KeyInit,
    aead::{Generate, Nonce, Tag, common::getrandom},
};
use zeroize::ZeroizeOnDrop;

pub use self::{
    each::{Opens, Seals},
    key::{Class, Key, KeyError, KeyId, Keys, Regular, Sensitive},
};
use self::{inside::Inside, key::ID_BYTES};

/// The bytes of a nonce, after the id: GCM's 96 bits.
const NONCE_BYTES: usize = 12;
/// The bytes of the tag, at the end.
const TAG_BYTES: usize = 16;
/// What a ciphertext holds besides the sealed value, and so the fewest bytes of one.
pub const OVERHEAD_BYTES: usize = ID_BYTES + NONCE_BYTES + TAG_BYTES;

/// Seals a value under the key of its class: one value, or an `Option`, an array, a list or a
/// tuple of them, as [`Seals`] says.
///
/// [`Seal::seal`] is the one way in from another crate, as what [`Seal::seal_bytes`] takes is this
/// crate's alone:
///
/// ```compile_fail,E0603
/// fn raw(cipher: &impl seal::Seal) {
///     let _ = cipher.seal_bytes::<seal::Sensitive>(b"a", seal::Inside(()));
/// }
/// ```
///
/// where this compiles, so the error above is about the primitive and not the cipher:
///
/// ```
/// fn sealed(cipher: &impl seal::Seal) {
///     let _: Result<seal::Ciphertext<seal::Sensitive>, _> = cipher.seal(b"a");
/// }
/// ```
pub trait Seal {
    /// `plaintext`, sealed under the key of class `C` and a nonce of its own. Each impl of
    /// [`Seals`] comes to this, and only this crate calls it, as only it makes what it takes.
    fn seal_bytes<C: Class>(
        &self,
        plaintext: &[u8],
        inside: Inside,
    ) -> Result<Ciphertext<C>, SealError>;

    /// `plaintext` sealed, each value of it to a [`Ciphertext`] of its own, of the class that `S`
    /// gives it, and under a nonce of its own, so that two of one value differ. `S` is of the shape
    /// of `plaintext`, and a caller destructures it so. An empty value is refused, as opening
    /// refuses what opens to nothing, and `None` seals to `None`. The first value that fails is
    /// the call's error.
    fn seal<P: Seals<S> + ?Sized, S>(&self, plaintext: &P) -> Result<S, SealError> {
        plaintext.seal_with(self)
    }
}

/// Opens a value that [`Seal`] sealed, under the key that its id names: one ciphertext, or an
/// `Option`, an array, a `Vec` or a tuple of them, as [`Opens`] says.
pub trait Open {
    /// The bytes that `ciphertext` sealed, where it is of class `C`. Each impl of [`Opens`] comes
    /// to this, and only this crate calls it, as only it makes what it takes.
    fn open_bytes<C: Class>(&self, ciphertext: &[u8], inside: Inside)
    -> Result<Vec<u8>, OpenError>;

    /// What `sealed` sealed, each ciphertext of it opened as the class that `Classes` gives it, to
    /// `Vec<u8>` or to `String`, as `O` says. `O` is of the shape of `sealed`, and a caller
    /// destructures it so. A ciphertext too short to be one, an unknown id, an id of another class,
    /// a tag that doesn't match, an empty value and bytes that aren't UTF-8 where text was asked
    /// for are each an error of its own, and `None` opens to `None`. The first that fails is the
    /// call's error, and what those before it opened to is wiped.
    fn open<Classes, O, S: Opens<Classes, O> + ?Sized>(&self, sealed: &S) -> Result<O, OpenError> {
        sealed.open_with(self)
    }
}

/// What only this crate makes, so that only it calls [`Seal::seal_bytes`] and
/// [`Open::open_bytes`], and a caller seals and opens through [`Seal::seal`] and [`Open::open`]
/// alone. In a module of its own, so that no other crate can name it either, and so none
/// implements [`Seal`] or [`Open`]: a feature is given a [`Cipher`], or the testing one, and no
/// fake.
mod inside {
    pub struct Inside(pub(crate) ());
}

/// What [`Seal::seal`] gives: the bytes that a crate's doc lays out, of class `C`, which
/// only it makes. Its `Debug`, `Clone` and `PartialEq` are written out, as a derive would ask the
/// same of `C`, which is a type and not a value.
pub struct Ciphertext<C: Class>(Vec<u8>, PhantomData<fn() -> C>);

impl<C: Class> fmt::Debug for Ciphertext<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Ciphertext").field(&C::ID).field(&self.0).finish()
    }
}

impl<C: Class> Clone for Ciphertext<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<C: Class> PartialEq for Ciphertext<C> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<C: Class> Eq for Ciphertext<C> {}

impl<C: Class> Ciphertext<C> {
    /// The bytes, at least [`OVERHEAD_BYTES`] and one more.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Why a value wasn't sealed.
#[derive(Debug, PartialEq)]
pub enum SealError {
    /// There was nothing to seal.
    Empty,
    /// The OS's RNG gave no nonce, for the reason that it says.
    NoRandomness(getrandom::Error),
    /// Over the 64 GiB that GCM seals as one value.
    TooLong,
}

impl fmt::Display for SealError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the value to seal is empty"),
            Self::NoRandomness(error) => write!(formatter, "the OS's RNG gave no nonce: {error}"),
            Self::TooLong => formatter.write_str("the value to seal is over what GCM seals"),
        }
    }
}

impl std::error::Error for SealError {}

/// Why a ciphertext didn't open. None holds what it sealed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OpenError {
    /// Fewer bytes than an id, a nonce and a tag, so no ciphertext at all.
    TooShort(usize),
    /// An id that names no class.
    UnknownKey(u16),
    /// An id of a class, but not of the one asked for: a value under a key that isn't its own.
    OtherClass { found: KeyId, expected: KeyId },
    /// The tag doesn't match: the bytes changed, or another key sealed them.
    TagMismatch,
    /// It opened to nothing, which [`Seal::seal`] never seals.
    Empty,
    /// It opened to bytes that aren't UTF-8, where text was asked for.
    NotUtf8,
}

impl fmt::Display for OpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort(bytes) => write!(
                formatter,
                "a ciphertext of {bytes} bytes, under the {OVERHEAD_BYTES} of an id, a nonce and \
                 a tag"
            ),
            Self::UnknownKey(id) => write!(formatter, "a ciphertext of key id {id}, of no class"),
            Self::OtherClass { found, expected } => {
                write!(formatter, "a ciphertext of {found:?}, where {expected:?} was asked for")
            },
            Self::TagMismatch => formatter.write_str("a ciphertext whose tag doesn't match"),
            Self::Empty => formatter.write_str("a ciphertext that opens to nothing"),
            Self::NotUtf8 => formatter.write_str("a ciphertext that opens to bytes, not UTF-8"),
        }
    }
}

impl std::error::Error for OpenError {}

/// Why [`Cipher::new`] refused its keys: two classes with one key, which would let a ciphertext
/// whose id was changed to the other class open as it, as the tag doesn't cover the id.
#[derive(Debug, PartialEq)]
pub struct SameKeys(pub KeyId, pub KeyId);

impl fmt::Display for SameKeys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(first, second) = self;
        write!(formatter, "one key for {first:?} and {second:?}, where each class has its own")
    }
}

impl std::error::Error for SameKeys {}

/// The key of each class, ready to seal and open. No `Debug`, as it holds the keys.
///
/// Each class's AES-GCM wipes its key schedule and its GHASH key when it is dropped, through
/// aes-gcm's `zeroize`, and is on the heap, so that a move of the cipher moves pointers and leaves
/// no copy of either behind.
pub struct Cipher {
    sensitive: Box<Aes256Gcm>,
    regular: Box<Aes256Gcm>,
}

/// No `Drop` of its own, as each field wipes itself, which the checks below hold.
impl ZeroizeOnDrop for Cipher {}

// Each class's AES-GCM wipes itself, so an aes-gcm built without `zeroize` fails to build here, and
// the cipher is two pointers and no more, as are the keys that it is made from.
const _: fn(&Cipher) = |cipher| {
    wipes(&*cipher.sensitive);
    wipes(&*cipher.regular);
};
const _: () = assert!(size_of::<Cipher>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Keys>() == 2 * size_of::<usize>());

/// Builds where what it is given wipes itself when it is dropped: a check at compile time, of the
/// closures above and in `key.rs`, which never run.
const fn wipes<T: ZeroizeOnDrop>(_: &T) {}

impl Cipher {
    /// A cipher on `keys`, unless two classes share a key. Each key against each after it, once:
    /// a fixed count of comparisons, from the count of classes. Not in constant time, as the keys
    /// are compared once, at the start, and nothing outside sees how long that takes.
    pub fn new(keys: Keys) -> Result<Self, SameKeys> {
        let Keys { sensitive, regular } = keys;
        // As many as `KeyId::ALL`, or this fails to compile.
        let each: [(KeyId, &Key); KeyId::ALL.len()] =
            [(KeyId::Sensitive, &sensitive), (KeyId::Regular, &regular)];
        for (index, &(first, key)) in each.iter().enumerate() {
            for &(second, other) in &each[index + 1..] {
                if key.0 == other.0 {
                    return Err(SameKeys(first, second));
                }
            }
        }

        // From a reference to the key's bytes, so that no copy of them is made on the stack.
        let aead = |key: &Key| Box::new(Aes256Gcm::new((&**key.0).into()));
        Ok(Self { sensitive: aead(&sensitive), regular: aead(&regular) })
    }

    /// Each class by name, and no wildcard, so that a class added fails to compile here until it
    /// has a key.
    const fn aead(&self, id: KeyId) -> &Aes256Gcm {
        match id {
            KeyId::Sensitive => &self.sensitive,
            KeyId::Regular => &self.regular,
        }
    }

    /// `plaintext`, empty or not, sealed under `id`'s key and `nonce`, as the crate lays it out.
    /// `seal` draws the nonce and refuses an empty value, and a test seals what it wouldn't.
    fn seal_with_nonce(
        &self,
        id: KeyId,
        nonce: &Nonce<Aes256Gcm>,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, SealError> {
        // A slice is at most `isize::MAX` bytes, so this doesn't overflow.
        let length = plaintext.len() + OVERHEAD_BYTES;
        let mut bytes = Vec::with_capacity(length);
        bytes.extend_from_slice(&id.to_bytes());
        bytes.extend_from_slice(nonce);
        bytes.extend_from_slice(plaintext);
        let sealed = &mut bytes[ID_BYTES + NONCE_BYTES..];
        let tag = self.aead(id).encrypt_inout_detached(nonce, &[], sealed.into());
        bytes.extend_from_slice(&tag.map_err(|_| SealError::TooLong)?);
        assert_eq!(bytes.len(), length);
        Ok(bytes)
    }

    /// What `ciphertext` sealed, where it is of class `expected`, as [`Open::open`] says. A
    /// class as a value, so that a test opens each of [`KeyId::ALL`] in a loop.
    fn open_of(&self, expected: KeyId, ciphertext: &[u8]) -> Result<Vec<u8>, OpenError> {
        let too_short = OpenError::TooShort(ciphertext.len());
        let (&id, rest) = ciphertext.split_first_chunk::<ID_BYTES>().ok_or(too_short)?;
        let (&nonce, rest) = rest.split_first_chunk::<NONCE_BYTES>().ok_or(too_short)?;
        let (sealed, &tag) = rest.split_last_chunk::<TAG_BYTES>().ok_or(too_short)?;
        let id = KeyId::from_bytes(id).map_err(OpenError::UnknownKey)?;
        if id != expected {
            return Err(OpenError::OtherClass { found: id, expected });
        }

        let mut plaintext = sealed.to_vec();
        let (nonce, tag) = (Nonce::<Aes256Gcm>::from(nonce), Tag::<Aes256Gcm>::from(tag));
        let opened = self.aead(id).decrypt_inout_detached(
            &nonce,
            &[],
            plaintext.as_mut_slice().into(),
            &tag,
        );
        opened.map_err(|_| OpenError::TagMismatch)?;
        if plaintext.is_empty() {
            return Err(OpenError::Empty);
        }
        Ok(plaintext)
    }
}

impl Seal for Cipher {
    fn seal_bytes<C: Class>(
        &self,
        plaintext: &[u8],
        _: Inside,
    ) -> Result<Ciphertext<C>, SealError> {
        // A class missing from `KeyId::ALL` would seal a value that nothing opens, so a build that
        // seals under one fails here, as it makes this function for that class.
        const { assert!(C::ID.listed_in(&KeyId::ALL), "a class missing from KeyId::ALL") };
        if plaintext.is_empty() {
            return Err(SealError::Empty);
        }
        let nonce = Nonce::<Aes256Gcm>::try_generate().map_err(SealError::NoRandomness)?;
        let sealed = self.seal_with_nonce(C::ID, &nonce, plaintext)?;
        // What makes a `Ciphertext<C>` hold `C`'s id, which opening one asserts in its turn.
        assert_eq!(sealed[..ID_BYTES], C::ID.to_bytes());
        Ok(Ciphertext(sealed, PhantomData))
    }
}

impl Open for Cipher {
    fn open_bytes<C: Class>(&self, ciphertext: &[u8], _: Inside) -> Result<Vec<u8>, OpenError> {
        self.open_of(C::ID, ciphertext)
    }
}

#[cfg(test)]
mod tests {
    use std::marker::PhantomData;

    use aes_gcm::{Aes256Gcm, aead::Nonce};

    use crate::{
        Ciphertext, KeyId, NONCE_BYTES, OVERHEAD_BYTES, Open, OpenError, Regular, Sensitive,
        testing,
    };

    /// A nonce of the test's own, as `seal` draws one that no test can know.
    fn nonce(byte: u8) -> Nonce<Aes256Gcm> {
        Nonce::<Aes256Gcm>::from([byte; NONCE_BYTES])
    }

    /// The bytes of a known value under a known nonce, written out, so that a change to how a value
    /// is sealed, or to where its parts go, fails here, as rows sealed before it would no longer
    /// open: `CPF!` under the testing keys' `Sensitive` key and a nonce of twelve `0x07`. The bytes
    /// after the id and the nonce are what OpenSSL's AES-256-GCM makes of the same, and not only
    /// what this code made.
    const KNOWN: [u8; 34] = [
        0x00, 0x01, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x66,
        0xb9, 0x71, 0x82, 0x96, 0x1d, 0x01, 0x18, 0x52, 0xec, 0x4d, 0x9b, 0x1c, 0x5d, 0x6d, 0xb0,
        0x5a, 0x16, 0x2f, 0xec,
    ];

    #[test]
    fn a_known_value_seals_to_known_bytes_and_opens_from_them() {
        let cipher = testing::cipher();

        let sealed = cipher.seal_with_nonce(KeyId::Sensitive, &nonce(7), b"CPF!").unwrap();

        assert_eq!(sealed, KNOWN);
        assert_eq!(cipher.open::<Sensitive, Vec<u8>, _>(&KNOWN[..]).unwrap(), b"CPF!");
    }

    /// What `seal` refuses to seal, sealed by hand, is refused on the way out, at the fewest
    /// bytes that a ciphertext can have. A byte fewer is no ciphertext at all.
    #[test]
    fn a_ciphertext_that_opens_to_nothing_is_refused() {
        let cipher = testing::cipher();
        for id in KeyId::ALL {
            let sealed = cipher.seal_with_nonce(id, &nonce(1), &[]).unwrap();
            assert_eq!(sealed.len(), OVERHEAD_BYTES);

            assert_eq!(cipher.open_of(id, &sealed), Err(OpenError::Empty), "{id:?}");
            let short = &sealed[..OVERHEAD_BYTES - 1];
            let refused = cipher.open_of(id, short);
            assert_eq!(refused, Err(OpenError::TooShort(OVERHEAD_BYTES - 1)));
        }
    }

    /// A `Ciphertext<C>` that holds another class's id is a bug in this crate, as only sealing
    /// under `C` makes one, so opening it panics. Built by hand here, as nothing else builds one.
    #[test]
    #[should_panic(expected = "a Ciphertext<C> of another id than C's")]
    fn a_ciphertext_of_another_id_than_its_class_panics_as_it_opens() {
        let cipher = testing::cipher();
        let sensitive = cipher.seal_with_nonce(KeyId::Sensitive, &nonce(1), b"a").unwrap();
        let mislabelled = Ciphertext::<Regular>(sensitive, PhantomData);

        let _ = cipher.open::<Regular, Vec<u8>, _>(&mislabelled);
    }
}
