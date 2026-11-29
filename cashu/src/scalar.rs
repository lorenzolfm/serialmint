use k256::elliptic_curve::PrimeField as _;

pub const SCALAR_BYTES: usize = 32;
const SCALAR_HEX_BYTES: usize = SCALAR_BYTES * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarError {
    Length(usize),
    OutOfRange,
    InvalidHex,
}

impl std::fmt::Display for ScalarError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Length(found) => {
                write!(formatter, "a secp256k1 scalar is {SCALAR_BYTES} bytes, found {found}")
            },
            Self::OutOfRange => {
                formatter.write_str("scalar must be non-zero and less than the secp256k1 order")
            },
            Self::InvalidHex => {
                write!(formatter, "not a {SCALAR_HEX_BYTES}-character hexadecimal secp256k1 scalar")
            },
        }
    }
}

impl std::error::Error for ScalarError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scalar(k256::NonZeroScalar);

impl Scalar {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ScalarError> {
        let array: [u8; SCALAR_BYTES] =
            bytes.try_into().map_err(|_| ScalarError::Length(bytes.len()))?;
        Self::from_array(array)
    }

    pub(crate) fn from_array(bytes: [u8; SCALAR_BYTES]) -> Result<Self, ScalarError> {
        let scalar: Option<k256::NonZeroScalar> =
            k256::NonZeroScalar::from_repr(bytes.into()).into();
        scalar.map(Self).ok_or(ScalarError::OutOfRange)
    }

    pub(crate) fn from_non_zero(scalar: k256::NonZeroScalar) -> Self {
        Self(scalar)
    }

    pub fn from_hex(text: &str) -> Result<Self, ScalarError> {
        let bytes =
            crate::hex::decode_array::<SCALAR_BYTES>(text).map_err(|_| ScalarError::InvalidHex)?;
        Self::from_array(bytes)
    }

    #[must_use]
    pub fn to_bytes(&self) -> [u8; SCALAR_BYTES] {
        self.0.to_repr().into()
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(&self.to_bytes())
    }

    #[must_use]
    pub fn public_key(&self) -> crate::Point {
        let point = k256::ProjectivePoint::GENERATOR * *self.0.as_ref();
        crate::Point::from_projective(point)
            .unwrap_or_else(|_| unreachable!("a non-zero scalar times G is never the identity"))
    }

    pub(crate) fn as_k256(&self) -> &k256::Scalar {
        self.0.as_ref()
    }
}

impl std::str::FromStr for Scalar {
    type Err = ScalarError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

impl std::fmt::Display for Scalar {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}
