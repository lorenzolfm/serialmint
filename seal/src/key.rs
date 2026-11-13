use std::str::FromStr;

use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::wipes;

pub(crate) const KEY_BYTES: usize = 32;
pub(crate) const ID_BYTES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(u16)]
pub enum KeyId {
    Sensitive = 1,
    Regular = 2,
}

impl KeyId {
    pub const ALL: [Self; 2] = [Self::Sensitive, Self::Regular];

    #[must_use]
    pub const fn to_bytes(self) -> [u8; ID_BYTES] {
        self.discriminant().to_be_bytes()
    }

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

    const fn discriminant(self) -> u16 {
        #[expect(clippy::as_conversions, reason = "the discriminant of a fieldless repr(u16) enum")]
        let id = self as u16;
        id
    }

    pub(crate) fn from_bytes(bytes: [u8; ID_BYTES]) -> Result<Self, u16> {
        Self::ALL.into_iter().find(|id| id.to_bytes() == bytes).ok_or(u16::from_be_bytes(bytes))
    }
}

pub trait Class: sealed::Sealed {
    const ID: KeyId;
}

pub enum Sensitive {}

pub enum Regular {}

impl Class for Sensitive {
    const ID: KeyId = KeyId::Sensitive;
}

impl Class for Regular {
    const ID: KeyId = KeyId::Regular;
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for super::Sensitive {}
    impl Sealed for super::Regular {}
}

pub struct Key(pub(crate) Box<Zeroizing<[u8; KEY_BYTES]>>);

impl ZeroizeOnDrop for Key {}

const _: fn(&Key) = |key| wipes(&*key.0);
const _: () = assert!(size_of::<Key>() == size_of::<usize>());

pub type KeyError = keytext::KeyError<KEY_BYTES>;

impl FromStr for Key {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        keytext::decode(text).map(Self)
    }
}

pub struct Keys {
    pub sensitive: Key,
    pub regular: Key,
}

#[cfg(test)]
mod tests {
    use super::KeyId::{self, Regular, Sensitive};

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
