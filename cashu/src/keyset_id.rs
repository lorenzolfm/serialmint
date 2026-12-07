use sha2::Digest as _;
use std::fmt::Write as _;

pub const KEYSET_ID_V1_BYTES: usize = 8;
pub const KEYSET_ID_V2_BYTES: usize = 33;
pub const KEYSET_KEYS_MAX: usize = 64;

const KEYSET_ID_V1_HEX_BYTES: usize = KEYSET_ID_V1_BYTES * 2;
const KEYSET_ID_V2_HEX_BYTES: usize = KEYSET_ID_V2_BYTES * 2;
const POINT_HEX_BYTES: usize = crate::POINT_COMPRESSED_BYTES * 2;
const VERSION_V1: u8 = 0x00;
const VERSION_V2: u8 = 0x01;

const _: () = assert!(KEYSET_ID_V1_BYTES == 1 + 7);
const _: () = assert!(KEYSET_ID_V2_BYTES == 1 + 32);
const _: () = assert!(POINT_HEX_BYTES == 66);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysetKeysError {
    Empty,
    TooMany(usize),
}

impl std::fmt::Display for KeysetKeysError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("a keyset must have at least one key"),
            Self::TooMany(count) => {
                write!(formatter, "a keyset has {count} keys, past the maximum {KEYSET_KEYS_MAX}")
            },
        }
    }
}

impl std::error::Error for KeysetKeysError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeysetKeys(std::collections::BTreeMap<std::num::NonZeroU64, crate::Point>);

impl KeysetKeys {
    pub fn new(
        keys: std::collections::BTreeMap<std::num::NonZeroU64, crate::Point>,
    ) -> Result<Self, KeysetKeysError> {
        if keys.is_empty() {
            return Err(KeysetKeysError::Empty);
        }
        if keys.len() > KEYSET_KEYS_MAX {
            return Err(KeysetKeysError::TooMany(keys.len()));
        }
        Ok(Self(keys))
    }

    #[must_use]
    pub fn as_map(&self) -> &std::collections::BTreeMap<std::num::NonZeroU64, crate::Point> {
        assert!(!self.0.is_empty());
        assert!(self.0.len() <= KEYSET_KEYS_MAX);
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysetIdBytesError {
    InvalidVersion,
    InvalidLength(usize),
}

impl std::fmt::Display for KeysetIdBytesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidVersion => formatter.write_str("keyset id version must be 00 or 01"),
            Self::InvalidLength(found) => write!(
                formatter,
                "keyset id must be {KEYSET_ID_V1_BYTES} or {KEYSET_ID_V2_BYTES} bytes, found \
                 {found}"
            ),
        }
    }
}

impl std::error::Error for KeysetIdBytesError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysetIdHexError {
    InvalidVersion,
    InvalidHex,
}

impl std::fmt::Display for KeysetIdHexError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidVersion => {
                std::fmt::Display::fmt(&KeysetIdBytesError::InvalidVersion, formatter)
            },
            Self::InvalidHex => formatter.write_str("not a valid hexadecimal keyset id"),
        }
    }
}

impl std::error::Error for KeysetIdHexError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeysetIdVersion {
    V1,
    V2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeysetId(KeysetIdRepr);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum KeysetIdRepr {
    V1([u8; KEYSET_ID_V1_BYTES]),
    V2([u8; KEYSET_ID_V2_BYTES]),
}

impl KeysetId {
    #[must_use]
    pub fn derive_v1(keys: &KeysetKeys) -> Self {
        let map = keys.as_map();
        let mut hasher = sha2::Sha256::new();
        for point in map.values() {
            hasher.update(point.to_compressed_bytes());
        }
        let digest = hasher.finalize();
        let mut bytes = [0_u8; KEYSET_ID_V1_BYTES];
        bytes[0] = VERSION_V1;
        bytes[1..].copy_from_slice(&digest[..KEYSET_ID_V1_BYTES - 1]);
        assert_eq!(bytes[0], VERSION_V1);
        Self(KeysetIdRepr::V1(bytes))
    }

    #[must_use]
    pub fn derive_v2(
        keys: &KeysetKeys,
        unit: crate::Unit,
        input_fee_parts_per_thousand: u32,
        final_expiry_unix_seconds: Option<std::num::NonZeroU64>,
    ) -> Self {
        let map = keys.as_map();
        let mut hasher = sha2::Sha256::new();
        let mut point_hex = [0_u8; POINT_HEX_BYTES];
        for (index, (&amount, point)) in map.iter().enumerate() {
            if index > 0 {
                hasher.update(b",");
            }
            write!(Sha256Writer(&mut hasher), "{amount}:")
                .unwrap_or_else(|_| unreachable!("writing into a SHA-256 hasher never fails"));
            crate::hex::encode_lowercase_into(&point.to_compressed_bytes(), &mut point_hex);
            hasher.update(point_hex);
        }
        hasher.update(b"|unit:");
        hasher.update(unit.as_bytes());
        if input_fee_parts_per_thousand != 0 {
            write!(Sha256Writer(&mut hasher), "|input_fee_ppk:{input_fee_parts_per_thousand}")
                .unwrap_or_else(|_| unreachable!("writing into a SHA-256 hasher never fails"));
        }
        if let Some(expiry) = final_expiry_unix_seconds {
            write!(Sha256Writer(&mut hasher), "|final_expiry:{expiry}")
                .unwrap_or_else(|_| unreachable!("writing into a SHA-256 hasher never fails"));
        }
        let digest = hasher.finalize();
        let mut bytes = [0_u8; KEYSET_ID_V2_BYTES];
        bytes[0] = VERSION_V2;
        bytes[1..].copy_from_slice(&digest);
        assert_eq!(bytes[0], VERSION_V2);
        Self(KeysetIdRepr::V2(bytes))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, KeysetIdBytesError> {
        match bytes.len() {
            KEYSET_ID_V1_BYTES => {
                if bytes[0] != VERSION_V1 {
                    return Err(KeysetIdBytesError::InvalidVersion);
                }
                let mut array = [0_u8; KEYSET_ID_V1_BYTES];
                array.copy_from_slice(bytes);
                assert_eq!(array[0], VERSION_V1);
                Ok(Self(KeysetIdRepr::V1(array)))
            },
            KEYSET_ID_V2_BYTES => {
                if bytes[0] != VERSION_V2 {
                    return Err(KeysetIdBytesError::InvalidVersion);
                }
                let mut array = [0_u8; KEYSET_ID_V2_BYTES];
                array.copy_from_slice(bytes);
                assert_eq!(array[0], VERSION_V2);
                Ok(Self(KeysetIdRepr::V2(array)))
            },
            found => Err(KeysetIdBytesError::InvalidLength(found)),
        }
    }

    pub fn from_hex(text: &str) -> Result<Self, KeysetIdHexError> {
        match text.len() {
            KEYSET_ID_V1_HEX_BYTES => {
                let bytes = crate::hex::decode_array::<KEYSET_ID_V1_BYTES>(text)
                    .map_err(|_| KeysetIdHexError::InvalidHex)?;
                if bytes[0] != VERSION_V1 {
                    return Err(KeysetIdHexError::InvalidVersion);
                }
                Ok(Self(KeysetIdRepr::V1(bytes)))
            },
            KEYSET_ID_V2_HEX_BYTES => {
                let bytes = crate::hex::decode_array::<KEYSET_ID_V2_BYTES>(text)
                    .map_err(|_| KeysetIdHexError::InvalidHex)?;
                if bytes[0] != VERSION_V2 {
                    return Err(KeysetIdHexError::InvalidVersion);
                }
                Ok(Self(KeysetIdRepr::V2(bytes)))
            },
            _ => Err(KeysetIdHexError::InvalidHex),
        }
    }

    #[must_use]
    pub const fn version(&self) -> KeysetIdVersion {
        match self.0 {
            KeysetIdRepr::V1(_) => KeysetIdVersion::V1,
            KeysetIdRepr::V2(_) => KeysetIdVersion::V2,
        }
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            KeysetIdRepr::V1(bytes) => {
                assert_eq!(bytes[0], VERSION_V1);
                bytes
            },
            KeysetIdRepr::V2(bytes) => {
                assert_eq!(bytes[0], VERSION_V2);
                bytes
            },
        }
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(self.as_bytes())
    }
}

struct Sha256Writer<'a>(&'a mut sha2::Sha256);

impl std::fmt::Write for Sha256Writer<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.update(text.as_bytes());
        Ok(())
    }
}

impl std::str::FromStr for KeysetId {
    type Err = KeysetIdHexError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

impl std::fmt::Display for KeysetId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}
