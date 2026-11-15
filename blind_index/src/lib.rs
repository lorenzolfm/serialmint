use hmac::KeyInit as _;
use hmac::Mac as _;
#[cfg(doctest)]
mod doctests;
#[cfg(feature = "testing")]
pub mod testing;

pub(crate) const KEY_BYTES: usize = 64;
pub const TAG_BYTES: usize = 32;

pub struct Key(pub(crate) Box<zeroize::Zeroizing<[u8; KEY_BYTES]>>);

impl zeroize::ZeroizeOnDrop for Key {}

const _: fn(&Key) = |key| wipes(&*key.0);
const _: () = assert!(size_of::<Key>() == size_of::<usize>());

pub type KeyError = keytext::KeyError<KEY_BYTES>;

impl std::str::FromStr for Key {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        keytext::decode(text).map(Self)
    }
}

pub struct Indexes {
    mac: Box<hmac::Hmac<sha2::Sha256>>,
}

impl zeroize::ZeroizeOnDrop for Indexes {}

const _: fn(
    &<sha2::Sha256 as hmac::EagerHash>::Core,
    &hmac::digest::block_api::Buffer<hmac::block_api::HmacCore<sha2::Sha256>>,
) = |core, buffer| {
    wipes(core);
    wipes(buffer);
};
const _: fn(&Indexes) -> &hmac::Hmac<sha2::Sha256> = |indexes| &indexes.mac;
const _: fn(
    <hmac::Hmac<sha2::Sha256> as hmac::digest::block_api::CoreProxy>::Core,
) -> hmac::block_api::HmacCore<sha2::Sha256> = |core| core;
const _: () = assert!(size_of::<Indexes>() == size_of::<usize>());

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

impl Indexes {
    #[must_use]
    pub fn new(key: &Key) -> Self {
        Self { mac: Box::new(hmac::Hmac::new((&**key.0).into())) }
    }

    fn tag(&self, parts: &[&[u8]]) -> [u8; TAG_BYTES] {
        let mut mac: hmac::Hmac<sha2::Sha256> = hmac::Hmac::clone(&self.mac);
        for part in parts {
            mac.update(part);
        }
        mac.finalize().into_bytes().into()
    }
}

pub trait Tag: sealed::Sealed {
    fn as_bytes(&self) -> &[u8; TAG_BYTES];
}

mod sealed {
    pub trait Sealed {}

    impl Sealed for crate::SampleSecretLowerBlindIndex {}
    impl Sealed for crate::KeyCheckBlindIndex {}
    impl Sealed for crate::AdminEmailLowerBlindIndex {}
    impl Sealed for crate::AdminRecoveryCodeBlindIndex {}
}

#[derive(Debug, PartialEq)]
pub struct SampleSecretLowerBlindIndex([u8; TAG_BYTES]);

impl SampleSecretLowerBlindIndex {
    #[must_use]
    pub fn generate(indexes: &Indexes, secret: &str) -> Self {
        Self(indexes.tag(&[secret.to_lowercase().as_bytes()]))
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
        Self(indexes.tag(&[Self::VALUE.as_bytes()]))
    }
}

impl Tag for KeyCheckBlindIndex {
    fn as_bytes(&self) -> &[u8; TAG_BYTES] {
        &self.0
    }
}

#[derive(Debug, PartialEq)]
pub struct AdminEmailLowerBlindIndex([u8; TAG_BYTES]);

impl AdminEmailLowerBlindIndex {
    const LABEL: &str = "\0admin email\0";

    #[must_use]
    pub fn generate(indexes: &Indexes, email: &str) -> Self {
        Self(indexes.tag(&[Self::LABEL.as_bytes(), email.to_lowercase().as_bytes()]))
    }
}

impl Tag for AdminEmailLowerBlindIndex {
    fn as_bytes(&self) -> &[u8; TAG_BYTES] {
        &self.0
    }
}

#[derive(Debug, PartialEq)]
pub struct AdminRecoveryCodeBlindIndex([u8; TAG_BYTES]);

impl AdminRecoveryCodeBlindIndex {
    pub const CODE_BYTES: usize = 10;

    const LABEL: &str = "\0admin recovery code\0";

    #[must_use]
    pub fn generate(indexes: &Indexes, code: &[u8; Self::CODE_BYTES]) -> Self {
        Self(indexes.tag(&[Self::LABEL.as_bytes(), code]))
    }
}

impl Tag for AdminRecoveryCodeBlindIndex {
    fn as_bytes(&self) -> &[u8; TAG_BYTES] {
        &self.0
    }
}
