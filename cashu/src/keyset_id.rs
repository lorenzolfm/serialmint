use sha2::Digest as _;
use std::fmt::Write as _;

pub const KEYSET_ID_V1_BYTES: usize = 8;
pub const KEYSET_ID_V2_BYTES: usize = 33;
pub const KEYSET_KEYS_MAX: usize = 64;

const KEYSET_ID_V1_HEX_BYTES: usize = KEYSET_ID_V1_BYTES * 2;
const KEYSET_ID_V2_HEX_BYTES: usize = KEYSET_ID_V2_BYTES * 2;
const VERSION_V1: u8 = 0x00;
const VERSION_V2: u8 = 0x01;

const _: () = assert!(KEYSET_ID_V1_BYTES == 1 + 7);
const _: () = assert!(KEYSET_ID_V2_BYTES == 1 + 32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysetIdError {
    EmptyKeys,
    TooManyKeys(usize),
    ZeroAmount,
    InvalidUnit,
    InvalidVersion,
    InvalidLength(usize),
    InvalidHex,
}

impl std::fmt::Display for KeysetIdError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyKeys => formatter.write_str("a keyset must have at least one key"),
            Self::TooManyKeys(count) => {
                write!(formatter, "a keyset has {count} keys, past the maximum {KEYSET_KEYS_MAX}")
            },
            Self::ZeroAmount => {
                formatter.write_str("a keyset denomination amount must be positive")
            },
            Self::InvalidUnit => write!(
                formatter,
                "unit must be 1 to {} lowercase ASCII alphanumeric characters",
                crate::seed::UNIT_BYTES_MAX
            ),
            Self::InvalidVersion => formatter.write_str("keyset id version must be 00 or 01"),
            Self::InvalidLength(found) => write!(
                formatter,
                "keyset id must be {KEYSET_ID_V1_BYTES} or {KEYSET_ID_V2_BYTES} bytes, found \
                 {found}"
            ),
            Self::InvalidHex => formatter.write_str("not a valid hexadecimal keyset id"),
        }
    }
}

impl std::error::Error for KeysetIdError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeysetId {
    V1([u8; KEYSET_ID_V1_BYTES]),
    V2([u8; KEYSET_ID_V2_BYTES]),
}

impl KeysetId {
    pub fn derive_v1(
        keys: &std::collections::BTreeMap<u64, crate::Point>,
    ) -> Result<Self, KeysetIdError> {
        validate_keys(keys)?;
        let mut hasher = sha2::Sha256::new();
        for point in keys.values() {
            hasher.update(point.to_compressed_bytes());
        }
        let digest = hasher.finalize();
        let mut bytes = [0_u8; KEYSET_ID_V1_BYTES];
        bytes[0] = VERSION_V1;
        bytes[1..].copy_from_slice(&digest[..KEYSET_ID_V1_BYTES - 1]);
        Ok(Self::V1(bytes))
    }

    pub fn derive_v2(
        keys: &std::collections::BTreeMap<u64, crate::Point>,
        unit: &str,
        input_fee_parts_per_thousand: u32,
        final_expiry_unix_seconds: Option<std::num::NonZeroU64>,
    ) -> Result<Self, KeysetIdError> {
        validate_keys(keys)?;
        if !crate::seed::is_valid_unit(unit) {
            return Err(KeysetIdError::InvalidUnit);
        }
        let mut preimage = String::new();
        for (index, (&amount, point)) in keys.iter().enumerate() {
            if index > 0 {
                preimage.push(',');
            }
            write!(preimage, "{amount}:{}", point.to_hex())
                .unwrap_or_else(|_| unreachable!("writing into a String never fails"));
        }
        write!(preimage, "|unit:{unit}")
            .unwrap_or_else(|_| unreachable!("writing into a String never fails"));
        if input_fee_parts_per_thousand != 0 {
            write!(preimage, "|input_fee_ppk:{input_fee_parts_per_thousand}")
                .unwrap_or_else(|_| unreachable!("writing into a String never fails"));
        }
        if let Some(expiry) = final_expiry_unix_seconds {
            write!(preimage, "|final_expiry:{expiry}")
                .unwrap_or_else(|_| unreachable!("writing into a String never fails"));
        }
        let digest = sha2::Sha256::digest(preimage.as_bytes());
        let mut bytes = [0_u8; KEYSET_ID_V2_BYTES];
        bytes[0] = VERSION_V2;
        bytes[1..].copy_from_slice(&digest);
        Ok(Self::V2(bytes))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, KeysetIdError> {
        match bytes.len() {
            KEYSET_ID_V1_BYTES => {
                if bytes[0] != VERSION_V1 {
                    return Err(KeysetIdError::InvalidVersion);
                }
                let mut array = [0_u8; KEYSET_ID_V1_BYTES];
                array.copy_from_slice(bytes);
                Ok(Self::V1(array))
            },
            KEYSET_ID_V2_BYTES => {
                if bytes[0] != VERSION_V2 {
                    return Err(KeysetIdError::InvalidVersion);
                }
                let mut array = [0_u8; KEYSET_ID_V2_BYTES];
                array.copy_from_slice(bytes);
                Ok(Self::V2(array))
            },
            found => Err(KeysetIdError::InvalidLength(found)),
        }
    }

    pub fn from_hex(text: &str) -> Result<Self, KeysetIdError> {
        match text.len() {
            KEYSET_ID_V1_HEX_BYTES => {
                let bytes = crate::hex::decode_array::<KEYSET_ID_V1_BYTES>(text)
                    .map_err(|_| KeysetIdError::InvalidHex)?;
                Self::from_bytes(&bytes)
            },
            KEYSET_ID_V2_HEX_BYTES => {
                let bytes = crate::hex::decode_array::<KEYSET_ID_V2_BYTES>(text)
                    .map_err(|_| KeysetIdError::InvalidHex)?;
                Self::from_bytes(&bytes)
            },
            _ => Err(KeysetIdError::InvalidHex),
        }
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::V1(bytes) => bytes,
            Self::V2(bytes) => bytes,
        }
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(self.as_bytes())
    }
}

impl std::str::FromStr for KeysetId {
    type Err = KeysetIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

impl std::fmt::Display for KeysetId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

fn validate_keys(
    keys: &std::collections::BTreeMap<u64, crate::Point>,
) -> Result<(), KeysetIdError> {
    if keys.is_empty() {
        return Err(KeysetIdError::EmptyKeys);
    }
    if keys.len() > KEYSET_KEYS_MAX {
        return Err(KeysetIdError::TooManyKeys(keys.len()));
    }
    if keys.contains_key(&0) {
        return Err(KeysetIdError::ZeroAmount);
    }
    Ok(())
}
