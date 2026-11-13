#[cfg(doctest)]
mod doctests;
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

pub(crate) const KEY_BYTES: usize = 64;
pub const TAG_BYTES: usize = 32;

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

pub struct Indexes {
    mac: Box<Hmac<Sha256>>,
}

impl ZeroizeOnDrop for Indexes {}

const _: fn(&<Sha256 as EagerHash>::Core, &Buffer<HmacCore<Sha256>>) = |core, buffer| {
    wipes(core);
    wipes(buffer);
};
const _: fn(&Indexes) -> &Hmac<Sha256> = |indexes| &indexes.mac;
const _: fn(<Hmac<Sha256> as CoreProxy>::Core) -> HmacCore<Sha256> = |core| core;
const _: () = assert!(size_of::<Indexes>() == size_of::<usize>());

const fn wipes<T: ZeroizeOnDrop>(_: &T) {}

impl Indexes {
    #[must_use]
    pub fn new(key: &Key) -> Self {
        Self { mac: Box::new(Hmac::new((&**key.0).into())) }
    }

    fn tag(&self, normalized: &str) -> [u8; TAG_BYTES] {
        let mut mac: Hmac<Sha256> = Hmac::clone(&self.mac);
        mac.update(normalized.as_bytes());
        mac.finalize().into_bytes().into()
    }
}

pub trait Tag: sealed::Sealed {
    fn as_bytes(&self) -> &[u8; TAG_BYTES];
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for super::SampleSecretLowerBlindIndex {}
    impl Sealed for super::KeyCheckBlindIndex {}
}

#[derive(Debug, PartialEq)]
pub struct SampleSecretLowerBlindIndex([u8; TAG_BYTES]);

impl SampleSecretLowerBlindIndex {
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

#[derive(Debug, PartialEq)]
pub struct KeyCheckBlindIndex([u8; TAG_BYTES]);

impl KeyCheckBlindIndex {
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
