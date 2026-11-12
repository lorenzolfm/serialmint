//! The classes of data, and a key for each.

use std::str::FromStr;

use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::wipes;

/// The bytes of a key: AES-256's.
pub(crate) const KEY_BYTES: usize = 32;
/// The bytes of a key's id, at the start of every ciphertext.
pub(crate) const ID_BYTES: usize = 2;

/// A class of data, each under a key of its own, and the id that every ciphertext of it starts
/// with, as two bytes, big-endian. A copy renames these to its own classes, and adds one as a
/// variant here, in [`KeyId::ALL`], as a type that implements [`Class`], as a key in [`Keys`] and
/// in [`crate::Cipher::new`], and as a setting in `src/environment.rs`. The compiler holds all but
/// `ALL` and the type to the variant. A class missing from `ALL` is one whose ciphertexts don't
/// open, so [`crate::Seal::seal`] fails to build for a class that `ALL` lacks.
///
/// The discriminant is what is stored, so it never moves: one that did would leave every row that
/// it sealed under an id that names another key, or none. A test pins each as two literal bytes. No
/// class is 0, so that bytes of zeros name no key. Each is under 256, so a ciphertext starts with a
/// NUL, which no text does: `database`'s `sealed_bytea` domain refuses a value that doesn't, as one
/// written in the clear, and the domain of each class, which a column is of, refuses another id.
#[derive(Debug, Clone, Copy, PartialEq)]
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
    pub const fn to_bytes(self) -> [u8; ID_BYTES] {
        self.discriminant().to_be_bytes()
    }

    /// Whether `ids` holds this class: a `const fn`, so that [`crate::Seal::seal`] checks its class
    /// against [`KeyId::ALL`] at compile time. Of any list, so that a test gives it one without the
    /// class, which `ALL` never is where it is called.
    pub(crate) const fn listed_in(self, ids: &[Self]) -> bool {
        let mut index = 0;
        while index < ids.len() {
            if ids[index].discriminant() == self.discriminant() {
                return true;
            }
            index += 1;
        }
        false
    }

    /// The id as a number: the discriminant, which is what is stored.
    const fn discriminant(self) -> u16 {
        #[expect(clippy::as_conversions, reason = "the discriminant of a fieldless repr(u16) enum")]
        let id = self as u16;
        id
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
pub enum Sensitive {}

/// [`KeyId::Regular`] as a type. No value has it, as it is only ever a type's parameter.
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

/// Why text isn't a [`Key`]: not base64, or base64 of other than 32 bytes. Neither case holds the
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

/// A key for each class, which [`crate::Cipher::new`] takes, and refuses where two are the same. A
/// field for each [`KeyId`], so that a class without a key fails to compile there.
pub struct Keys {
    pub sensitive: Key,
    pub regular: Key,
}

#[cfg(test)]
mod tests {
    use super::KeyId::{self, Regular, Sensitive};

    /// A class is listed where the list holds it, in any place, and not where it doesn't, empty
    /// or not.
    #[test]
    fn a_class_is_listed_where_the_list_holds_it() {
        let held: [(KeyId, &[KeyId]); 3] = [
            (Sensitive, &[Sensitive, Regular]),
            (Regular, &[Sensitive, Regular]),
            (Regular, &[Regular]),
        ];
        for (id, ids) in held {
            assert!(id.listed_in(ids), "{id:?} in {ids:?}");
        }
        let missing: [(KeyId, &[KeyId]); 3] =
            [(Sensitive, &[]), (Sensitive, &[Regular]), (Regular, &[Sensitive])];
        for (id, ids) in missing {
            assert!(!id.listed_in(ids), "{id:?} in {ids:?}");
        }
        assert!(KeyId::ALL.into_iter().all(|id| id.listed_in(&KeyId::ALL)));
    }
}
