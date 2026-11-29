use ctutils::CtEq as _;
use k256::elliptic_curve::sec1::ToSec1Point as _;

pub const POINT_COMPRESSED_BYTES: usize = 33;
pub const POINT_UNCOMPRESSED_BYTES: usize = 65;

pub(crate) const COMPRESSED_EVEN: u8 = 0x02;
const COMPRESSED_ODD: u8 = 0x03;
const POINT_COMPRESSED_HEX_BYTES: usize = POINT_COMPRESSED_BYTES * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointError {
    NotCompressed,
    NotOnCurve,
    Identity,
    InvalidHex,
}

impl std::fmt::Display for PointError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotCompressed => {
                write!(formatter, "not a {POINT_COMPRESSED_BYTES}-byte compressed secp256k1 point")
            },
            Self::NotOnCurve => formatter.write_str("not a valid point on the secp256k1 curve"),
            Self::Identity => formatter.write_str("the secp256k1 point at infinity is not allowed"),
            Self::InvalidHex => write!(
                formatter,
                "not a {POINT_COMPRESSED_HEX_BYTES}-character hexadecimal compressed secp256k1 \
                 point"
            ),
        }
    }
}

impl std::error::Error for PointError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point(k256::PublicKey);

impl Point {
    pub fn from_compressed_bytes(bytes: &[u8]) -> Result<Self, PointError> {
        let Some(&prefix) = bytes.first() else {
            return Err(PointError::NotCompressed);
        };
        if bytes.len() != POINT_COMPRESSED_BYTES
            || (prefix != COMPRESSED_EVEN && prefix != COMPRESSED_ODD)
        {
            return Err(PointError::NotCompressed);
        }
        let public_key =
            k256::PublicKey::from_sec1_bytes(bytes).map_err(|_| PointError::NotOnCurve)?;
        Ok(Self(public_key))
    }

    pub fn from_hex(text: &str) -> Result<Self, PointError> {
        let bytes = crate::hex::decode_array::<POINT_COMPRESSED_BYTES>(text)
            .map_err(|_| PointError::InvalidHex)?;
        Self::from_compressed_bytes(&bytes)
    }

    pub(crate) fn from_projective(point: k256::ProjectivePoint) -> Result<Self, PointError> {
        let option = k256::PublicKey::from_affine(point.to_affine());
        option.map(Self).map_err(|_| PointError::Identity)
    }

    pub(crate) fn to_projective(self) -> k256::ProjectivePoint {
        self.0.to_projective()
    }

    #[must_use]
    pub fn to_compressed_bytes(&self) -> [u8; POINT_COMPRESSED_BYTES] {
        let encoded = self.0.to_sec1_point(true);
        let slice = encoded.as_bytes();
        assert_eq!(slice.len(), POINT_COMPRESSED_BYTES);
        let mut output = [0_u8; POINT_COMPRESSED_BYTES];
        output.copy_from_slice(slice);
        output
    }

    #[must_use]
    pub fn to_uncompressed_bytes(&self) -> [u8; POINT_UNCOMPRESSED_BYTES] {
        let encoded = self.0.to_sec1_point(false);
        let slice = encoded.as_bytes();
        assert_eq!(slice.len(), POINT_UNCOMPRESSED_BYTES);
        let mut output = [0_u8; POINT_UNCOMPRESSED_BYTES];
        output.copy_from_slice(slice);
        output
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(&self.to_compressed_bytes())
    }

    #[must_use]
    pub(crate) fn ct_eq_point(&self, other: &Self) -> bool {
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
    type Err = PointError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}
