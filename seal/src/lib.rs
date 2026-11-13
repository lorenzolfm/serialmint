#[cfg(doctest)]
mod doctests;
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

const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
pub const OVERHEAD_BYTES: usize = ID_BYTES + NONCE_BYTES + TAG_BYTES;

pub trait Seal {
    fn seal_bytes<C: Class>(
        &self,
        plaintext: &[u8],
        inside: Inside,
    ) -> Result<Ciphertext<C>, SealError>;

    fn seal<P: Seals<S> + ?Sized, S>(&self, plaintext: &P) -> Result<S, SealError> {
        plaintext.seal_with(self)
    }
}

pub trait Open {
    fn open_bytes<C: Class>(&self, ciphertext: &[u8], inside: Inside)
    -> Result<Vec<u8>, OpenError>;

    fn open<Classes, O, S: Opens<Classes, O> + ?Sized>(&self, sealed: &S) -> Result<O, OpenError> {
        sealed.open_with(self)
    }
}

mod inside {
    pub struct Inside(pub(crate) ());
}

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
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

#[derive(Debug, PartialEq)]
pub enum SealError {
    Empty,
    NoRandomness(getrandom::Error),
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OpenError {
    TooShort(usize),
    UnknownKey(u16),
    OtherClass { found: KeyId, expected: KeyId },
    TagMismatch,
    Empty,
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

#[derive(Debug, PartialEq)]
pub struct SameKeys(pub KeyId, pub KeyId);

impl fmt::Display for SameKeys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(first, second) = self;
        write!(formatter, "one key for {first:?} and {second:?}, where each class has its own")
    }
}

impl std::error::Error for SameKeys {}

pub struct Cipher {
    sensitive: Box<Aes256Gcm>,
    regular: Box<Aes256Gcm>,
}

impl ZeroizeOnDrop for Cipher {}

const _: fn(&Cipher) = |cipher| {
    wipes(&*cipher.sensitive);
    wipes(&*cipher.regular);
};
const _: () = assert!(size_of::<Cipher>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Keys>() == 2 * size_of::<usize>());

const fn wipes<T: ZeroizeOnDrop>(_: &T) {}

impl Cipher {
    pub fn new(keys: Keys) -> Result<Self, SameKeys> {
        let Keys { sensitive, regular } = keys;
        let each: [(KeyId, &Key); KeyId::ALL.len()] =
            [(KeyId::Sensitive, &sensitive), (KeyId::Regular, &regular)];
        for (index, &(first, key)) in each.iter().enumerate() {
            for &(second, other) in &each[index + 1..] {
                if key.0 == other.0 {
                    return Err(SameKeys(first, second));
                }
            }
        }

        let aead = |key: &Key| Box::new(Aes256Gcm::new((&**key.0).into()));
        Ok(Self { sensitive: aead(&sensitive), regular: aead(&regular) })
    }

    const fn aead(&self, id: KeyId) -> &Aes256Gcm {
        match id {
            KeyId::Sensitive => &self.sensitive,
            KeyId::Regular => &self.regular,
        }
    }

    fn seal_with_nonce(
        &self,
        id: KeyId,
        nonce: &Nonce<Aes256Gcm>,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, SealError> {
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
        const { assert!(C::ID.listed_in(&KeyId::ALL), "a class missing from KeyId::ALL") };
        if plaintext.is_empty() {
            return Err(SealError::Empty);
        }
        let nonce = Nonce::<Aes256Gcm>::try_generate().map_err(SealError::NoRandomness)?;
        let sealed = self.seal_with_nonce(C::ID, &nonce, plaintext)?;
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

    fn nonce(byte: u8) -> Nonce<Aes256Gcm> {
        Nonce::<Aes256Gcm>::from([byte; NONCE_BYTES])
    }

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

    #[test]
    #[should_panic(expected = "a Ciphertext<C> of another id than C's")]
    fn a_ciphertext_of_another_id_than_its_class_panics_as_it_opens() {
        let cipher = testing::cipher();
        let sensitive = cipher.seal_with_nonce(KeyId::Sensitive, &nonce(1), b"a").unwrap();
        let mislabelled = Ciphertext::<Regular>(sensitive, PhantomData);

        let _ = cipher.open::<Regular, Vec<u8>, _>(&mislabelled);
    }
}
