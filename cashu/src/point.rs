use ctutils::CtEq as _;
use k256::elliptic_curve::Group as _;
use k256::elliptic_curve::sec1::ToSec1Point as _;

pub const POINT_COMPRESSED_BYTES: usize = 33;
pub const POINT_UNCOMPRESSED_BYTES: usize = 65;

pub(crate) const COMPRESSED_EVEN: u8 = 0x02;
const COMPRESSED_ODD: u8 = 0x03;
const UNCOMPRESSED_PREFIX: u8 = 0x04;
const POINT_COMPRESSED_HEX_BYTES: usize = POINT_COMPRESSED_BYTES * 2;

const _: () = assert!(POINT_COMPRESSED_BYTES == 1 + 32);
const _: () = assert!(POINT_UNCOMPRESSED_BYTES == 1 + 64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointBytesError {
    NotCompressed,
    NotOnCurve,
}

impl std::fmt::Display for PointBytesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotCompressed => {
                write!(formatter, "not a {POINT_COMPRESSED_BYTES}-byte compressed secp256k1 point")
            },
            Self::NotOnCurve => formatter.write_str("not a valid point on the secp256k1 curve"),
        }
    }
}

impl std::error::Error for PointBytesError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointHexError {
    InvalidHex,
    NotCompressed,
    NotOnCurve,
}

impl std::fmt::Display for PointHexError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidHex => write!(
                formatter,
                "not a {POINT_COMPRESSED_HEX_BYTES}-character hexadecimal compressed secp256k1 \
                 point"
            ),
            Self::NotCompressed => {
                std::fmt::Display::fmt(&PointBytesError::NotCompressed, formatter)
            },
            Self::NotOnCurve => std::fmt::Display::fmt(&PointBytesError::NotOnCurve, formatter),
        }
    }
}

impl std::error::Error for PointHexError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point(k256::PublicKey);

impl Point {
    pub fn from_compressed_bytes(bytes: &[u8]) -> Result<Self, PointBytesError> {
        if bytes.len() != POINT_COMPRESSED_BYTES {
            return Err(PointBytesError::NotCompressed);
        }
        match bytes[0] {
            COMPRESSED_EVEN | COMPRESSED_ODD => {},
            _ => return Err(PointBytesError::NotCompressed),
        }
        #[cfg(feature = "testing")]
        crate::testing::DECOMPRESS_POINT_CALLS.update(|calls| calls + 1);
        let public_key =
            k256::PublicKey::from_sec1_bytes(bytes).map_err(|_| PointBytesError::NotOnCurve)?;
        debug_assert_eq!(public_key.to_sec1_point(true).as_bytes(), bytes);
        Ok(Self(public_key))
    }

    pub fn from_hex(text: &str) -> Result<Self, PointHexError> {
        let bytes = crate::hex::decode_array::<POINT_COMPRESSED_BYTES>(text)
            .map_err(|_| PointHexError::InvalidHex)?;
        Self::from_compressed_bytes(&bytes).map_err(|error| match error {
            PointBytesError::NotCompressed => PointHexError::NotCompressed,
            PointBytesError::NotOnCurve => PointHexError::NotOnCurve,
        })
    }

    pub(crate) fn from_even_x(x_coordinate: &[u8; 32]) -> Option<Self> {
        let mut candidate = [0_u8; POINT_COMPRESSED_BYTES];
        candidate[0] = COMPRESSED_EVEN;
        candidate[1..].copy_from_slice(x_coordinate);
        match k256::PublicKey::from_sec1_bytes(&candidate) {
            Ok(public_key) => {
                debug_assert_eq!(public_key.to_sec1_point(true).as_bytes(), &candidate);
                Some(Self(public_key))
            },
            Err(_) => None,
        }
    }

    pub(crate) fn from_projective(point: k256::ProjectivePoint) -> Option<Self> {
        let Ok(public_key) = k256::PublicKey::from_affine(point.to_affine()) else {
            assert!(bool::from(point.is_identity()));
            return None;
        };
        Some(Self(public_key))
    }

    pub(crate) fn affine(&self) -> k256::AffinePoint {
        *self.0.as_affine()
    }

    pub(crate) fn projective(&self) -> k256::ProjectivePoint {
        self.0.to_projective()
    }

    #[must_use]
    pub fn to_compressed_bytes(&self) -> [u8; POINT_COMPRESSED_BYTES] {
        let encoded = self.0.to_sec1_point(true);
        let slice = encoded.as_bytes();
        assert_eq!(slice.len(), POINT_COMPRESSED_BYTES);
        let mut output = [0_u8; POINT_COMPRESSED_BYTES];
        output.copy_from_slice(slice);
        assert!(matches!(output[0], COMPRESSED_EVEN | COMPRESSED_ODD));
        output
    }

    #[must_use]
    pub fn to_uncompressed_bytes(&self) -> [u8; POINT_UNCOMPRESSED_BYTES] {
        let encoded = self.0.to_sec1_point(false);
        let slice = encoded.as_bytes();
        assert_eq!(slice.len(), POINT_UNCOMPRESSED_BYTES);
        let mut output = [0_u8; POINT_UNCOMPRESSED_BYTES];
        output.copy_from_slice(slice);
        assert_eq!(output[0], UNCOMPRESSED_PREFIX);
        output
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(&self.to_compressed_bytes())
    }

    #[must_use]
    pub(crate) fn constant_time_eq(&self, other: &Self) -> bool {
        let left = self.to_compressed_bytes();
        let right = other.to_compressed_bytes();
        bool::from(left.ct_eq(&right))
    }
}

impl std::hash::Hash for Point {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.to_compressed_bytes().hash(state);
    }
}

impl std::str::FromStr for Point {
    type Err = PointHexError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}
