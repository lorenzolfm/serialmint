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

    fn verifies(&self, parts: &[&[u8]], truncated: &[u8]) -> bool {
        let mut mac: hmac::Hmac<sha2::Sha256> = hmac::Hmac::clone(&self.mac);
        for part in parts {
            mac.update(part);
        }
        mac.verify_truncated_left(truncated).is_ok()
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

#[derive(Debug, PartialEq, Eq)]
pub struct AdminPasskeySignInChallengeTag([u8; Self::BYTES]);

impl AdminPasskeySignInChallengeTag {
    pub const BYTES: usize = 16;
    pub const STAMP_BYTES: usize = 16;

    const LABEL: &str = "\0admin passkey sign-in challenge\0";

    #[must_use]
    pub fn generate(indexes: &Indexes, stamp: &[u8; Self::STAMP_BYTES]) -> Self {
        let tag = indexes.tag(&[Self::LABEL.as_bytes(), stamp]);
        let mut truncated = [0; Self::BYTES];
        truncated.copy_from_slice(&tag[..Self::BYTES]);
        Self(truncated)
    }

    #[must_use]
    pub fn verifies(
        indexes: &Indexes,
        stamp: &[u8; Self::STAMP_BYTES],
        tag: &[u8; Self::BYTES],
    ) -> bool {
        indexes.verifies(&[Self::LABEL.as_bytes(), stamp], tag)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; Self::BYTES] {
        &self.0
    }
}

const _: () = assert!(AdminPasskeySignInChallengeTag::BYTES < TAG_BYTES);

#[cfg(test)]
mod tests {
    #[test]
    fn a_sign_in_challenge_tag_verifies_for_its_stamp_alone_under_its_key() {
        let indexes = crate::testing::indexes();
        let other_key = crate::Indexes::new(&crate::Key(Box::new([9; crate::KEY_BYTES].into())));
        let stamp = [7; crate::AdminPasskeySignInChallengeTag::STAMP_BYTES];
        let tag = crate::AdminPasskeySignInChallengeTag::generate(&indexes, &stamp);
        let full = indexes.tag(&[crate::AdminPasskeySignInChallengeTag::LABEL.as_bytes(), &stamp]);

        assert_eq!(tag.as_bytes()[..], full[..crate::AdminPasskeySignInChallengeTag::BYTES]);
        assert_eq!(tag, crate::AdminPasskeySignInChallengeTag::generate(&indexes, &stamp));
        let verifies = |indexes, stamp: &[u8; 16], tag: &[u8; 16]| {
            crate::AdminPasskeySignInChallengeTag::verifies(indexes, stamp, tag)
        };
        assert!(verifies(&indexes, &stamp, tag.as_bytes()));
        assert!(!verifies(&other_key, &stamp, tag.as_bytes()));
        for index in 0..crate::AdminPasskeySignInChallengeTag::STAMP_BYTES {
            let mut later = stamp;
            later[index] ^= 1;
            assert!(!verifies(&indexes, &later, tag.as_bytes()), "{index}");
        }
        for index in 0..crate::AdminPasskeySignInChallengeTag::BYTES {
            let mut forged = *tag.as_bytes();
            forged[index] ^= 1;
            assert!(!verifies(&indexes, &stamp, &forged), "{index}");
        }
    }
}
