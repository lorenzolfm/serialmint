//! The classes of data, and a key for each.

use std::{fmt, str::FromStr};

use base64::{Engine, engine::general_purpose::STANDARD};

/// The bytes of a key: AES-256's.
pub(crate) const KEY_BYTES: usize = 32;
/// The bytes of a key's id, at the start of every ciphertext.
pub(crate) const ID_BYTES: usize = 2;

/// A class of data, each under a key of its own, and the id that every ciphertext of it starts
/// with, as two bytes, big-endian. A copy renames these to its own classes, and adds one as a
/// variant here, in [`KeyId::ALL`], as a type that implements [`Class`], as a key in [`Keys`] and
/// in [`crate::Cipher::new`], and as a setting in `src/env.rs`. The compiler holds all but `ALL`
/// and the type to the variant. A class missing from `ALL` is one whose ciphertexts don't open, so
/// [`crate::Seal::seal`] asserts that the id it writes is one that opening reads back.
///
/// The discriminant is what is stored, so it never moves: one that did would leave every row that
/// it sealed under an id that names another key, or none. A test pins each as two literal bytes. No
/// class is 0, so that bytes of zeros name no key. Each is under 256, so a ciphertext starts with a
/// NUL, which no text does: `db`'s `sealed_bytea` domain refuses a value that doesn't, as one
/// written in the clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum KeyId {
    /// Data that identifies a person, such as a CPF.
    Sensitive = 1,
    /// Data to keep out of a dump, which identifies no one on its own.
    Regular = 2,
}

impl KeyId {
    /// Every class, which [`KeyId::from_bytes`] reads an id against. A class missing here is one
    /// whose ciphertexts don't open.
    pub const ALL: [Self; 2] = [Self::Sensitive, Self::Regular];

    /// The two bytes that a ciphertext of this class starts with.
    #[must_use]
    pub fn to_bytes(self) -> [u8; ID_BYTES] {
        #[expect(clippy::as_conversions, reason = "the discriminant of a fieldless repr(u16) enum")]
        let id = self as u16;
        id.to_be_bytes()
    }

    /// The class whose id is `bytes`, or the id as a number where it is none.
    pub(crate) fn from_bytes(bytes: [u8; ID_BYTES]) -> Result<Self, u16> {
        Self::ALL.into_iter().find(|id| id.to_bytes() == bytes).ok_or(u16::from_be_bytes(bytes))
    }
}

/// A class of data as a type, so that a ciphertext's class is where the compiler sees it: a column
/// of sensitive data takes a `Ciphertext<Sensitive>`, and a `Ciphertext<Regular>` doesn't compile
/// there. One for each [`KeyId`], and only this crate's: the trait is sealed.
pub trait Class: sealed::Sealed {
    /// The id that a ciphertext of this class starts with.
    const ID: KeyId;
}

/// [`KeyId::Sensitive`] as a type. No value has it, as it is only ever a type's parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitive {}

/// [`KeyId::Regular`] as a type. No value has it, as it is only ever a type's parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Regular {}

impl Class for Sensitive {
    const ID: KeyId = KeyId::Sensitive;
}

impl Class for Regular {
    const ID: KeyId = KeyId::Regular;
}

/// What keeps [`Class`] to the types above: a trait that no other crate can name.
mod sealed {
    pub trait Sealed {}

    impl Sealed for super::Sensitive {}
    impl Sealed for super::Regular {}
}

/// An AES-256 key, of 32 bytes. Read from base64, and never written out: it has no `Debug`, no
/// `Display` and no way to its bytes, and goes into a [`crate::Cipher`] and nowhere else. So an
/// error that holds a key can't print it, and a feature can't reach one.
///
/// ```compile_fail,E0277
/// let key: seal::Key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".parse().unwrap();
/// let _ = format!("{key:?}");
/// ```
///
/// ```compile_fail,E0277
/// let key: seal::Key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".parse().unwrap();
/// let _ = format!("{key}");
/// ```
///
/// where this compiles, so each error above is about the format and not about the key:
///
/// ```
/// let key: seal::Key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".parse().unwrap();
/// let _ = std::hint::black_box(key);
/// ```
pub struct Key(pub(crate) [u8; KEY_BYTES]);

/// Why text isn't a [`Key`]. Neither case holds the text, which may be most of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// Not base64 of the standard alphabet, padded.
    NotBase64,
    /// Base64 of this many bytes, which isn't 32.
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

/// A key for each class, which [`crate::Cipher::new`] takes, and refuses where two are the same. A
/// field for each [`KeyId`], so that a class without a key fails to compile there.
pub struct Keys {
    pub sensitive: Key,
    pub regular: Key,
}
