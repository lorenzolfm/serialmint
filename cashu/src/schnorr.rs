use sha2::Digest as _;

pub const SCHNORR_SIGNATURE_BYTES: usize = 64;

const SCHNORR_SIGNATURE_HEX_BYTES: usize = SCHNORR_SIGNATURE_BYTES * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchnorrError {
    InvalidHex,
    InvalidPublicKey,
    InvalidSignature,
    VerificationFailed,
}

impl std::fmt::Display for SchnorrError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidHex => write!(
                formatter,
                "not a {SCHNORR_SIGNATURE_HEX_BYTES}-character hexadecimal BIP-340 Schnorr \
                 signature"
            ),
            Self::InvalidPublicKey => formatter.write_str("invalid BIP-340 x-only public key"),
            Self::InvalidSignature => formatter.write_str("invalid BIP-340 Schnorr signature"),
            Self::VerificationFailed => {
                formatter.write_str("BIP-340 Schnorr signature verification failed")
            },
        }
    }
}

impl std::error::Error for SchnorrError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchnorrSignature([u8; SCHNORR_SIGNATURE_BYTES]);

impl SchnorrSignature {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; SCHNORR_SIGNATURE_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn from_hex(text: &str) -> Result<Self, SchnorrError> {
        let bytes = crate::hex::decode_array::<SCHNORR_SIGNATURE_BYTES>(text)
            .map_err(|_| SchnorrError::InvalidHex)?;
        Ok(Self(bytes))
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; SCHNORR_SIGNATURE_BYTES] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(&self.0)
    }
}

impl std::str::FromStr for SchnorrSignature {
    type Err = SchnorrError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

pub fn verify_schnorr_digest(
    public_key: &crate::Point,
    digest: &[u8; 32],
    signature: &SchnorrSignature,
) -> Result<(), SchnorrError> {
    let compressed = public_key.to_compressed_bytes();
    let mut x_bytes = [0_u8; 32];
    x_bytes.copy_from_slice(&compressed[1..]);
    let verifying_key = k256::schnorr::VerifyingKey::from_bytes(&k256::FieldBytes::from(x_bytes))
        .map_err(|_| SchnorrError::InvalidPublicKey)?;
    let parsed = k256::schnorr::Signature::try_from(signature.0.as_slice())
        .map_err(|_| SchnorrError::InvalidSignature)?;
    verifying_key.verify_raw(digest, &parsed).map_err(|_| SchnorrError::VerificationFailed)
}

pub fn verify_schnorr_message(
    public_key: &crate::Point,
    message: &[u8],
    signature: &SchnorrSignature,
) -> Result<(), SchnorrError> {
    let digest: [u8; 32] = sha2::Sha256::digest(message).into();
    verify_schnorr_digest(public_key, &digest, signature)
}

#[cfg(any(test, feature = "testing"))]
#[must_use]
pub fn sign_schnorr_message(secret_key: &crate::SecretKey, message: &[u8]) -> SchnorrSignature {
    let digest: [u8; 32] = sha2::Sha256::digest(message).into();
    let bytes = secret_key.to_bytes();
    let signing_key = k256::schnorr::SigningKey::from_bytes(&k256::FieldBytes::from(*bytes))
        .unwrap_or_else(|_| unreachable!("SecretKey is a valid non-zero secp256k1 scalar"));
    let signature = signing_key
        .sign_raw(&digest, &[0_u8; 32])
        .unwrap_or_else(|_| unreachable!("BIP-340 signing with valid scalar and aux_rand"));
    SchnorrSignature(signature.to_bytes())
}
