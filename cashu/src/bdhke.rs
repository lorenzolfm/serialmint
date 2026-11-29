use sha2::Digest as _;

const HASH_TO_CURVE_DOMAIN: &[u8; 28] = b"Secp256k1_HashToCurve_Cashu_";

pub const HASH_TO_CURVE_ATTEMPTS_MAX: u32 = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashToCurveError;

impl std::fmt::Display for HashToCurveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "hash_to_curve found no valid secp256k1 point within {HASH_TO_CURVE_ATTEMPTS_MAX} \
             attempts"
        )
    }
}

impl std::error::Error for HashToCurveError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlindError {
    HashToCurve(HashToCurveError),
    Identity,
}

impl std::fmt::Display for BlindError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::Identity => formatter.write_str("blinding produced the point at infinity"),
        }
    }
}

impl std::error::Error for BlindError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnblindError;

impl std::fmt::Display for UnblindError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("unblinding produced the point at infinity")
    }
}

impl std::error::Error for UnblindError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    HashToCurve(HashToCurveError),
    InvalidSignature,
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::InvalidSignature => formatter.write_str("proof signature verification failed"),
        }
    }
}

impl std::error::Error for VerifyError {}

pub fn hash_to_curve(message: &[u8]) -> Result<crate::Point, HashToCurveError> {
    let mut initial = sha2::Sha256::new();
    initial.update(HASH_TO_CURVE_DOMAIN);
    initial.update(message);
    let message_hash = initial.finalize();

    let mut candidate = [0_u8; crate::POINT_COMPRESSED_BYTES];
    candidate[0] = crate::point::COMPRESSED_EVEN;

    for counter in 0..HASH_TO_CURVE_ATTEMPTS_MAX {
        let mut round = sha2::Sha256::new();
        round.update(message_hash);
        round.update(counter.to_le_bytes());
        let digest = round.finalize();
        candidate[1..].copy_from_slice(&digest);
        if let Ok(point) = crate::Point::from_compressed_bytes(&candidate) {
            return Ok(point);
        }
    }
    Err(HashToCurveError)
}

pub fn blind(secret: &[u8], blinding_factor: &crate::Scalar) -> Result<crate::Point, BlindError> {
    let hashed_secret = hash_to_curve(secret).map_err(BlindError::HashToCurve)?;
    let blinded = hashed_secret.to_projective() + blinding_factor.public_key().to_projective();
    crate::Point::from_projective(blinded).map_err(|_| BlindError::Identity)
}

#[must_use]
pub fn sign(secret_key: &crate::SecretKey, blinded_message: &crate::Point) -> crate::Point {
    let scalar = secret_key.non_zero_scalar();
    let signed = blinded_message.to_projective() * *scalar.as_ref();
    crate::Point::from_projective(signed)
        .unwrap_or_else(|_| unreachable!("a non-zero scalar times a curve point is never identity"))
}

pub fn unblind(
    blinded_signature: &crate::Point,
    blinding_factor: &crate::Scalar,
    mint_public_key: &crate::Point,
) -> Result<crate::Point, UnblindError> {
    let offset = mint_public_key.to_projective() * *blinding_factor.as_k256();
    let unblinded = blinded_signature.to_projective() - offset;
    crate::Point::from_projective(unblinded).map_err(|_| UnblindError)
}

pub fn verify_point(
    secret_key: &crate::SecretKey,
    hashed_secret: &crate::Point,
    signature: &crate::Point,
) -> Result<(), VerifyError> {
    let expected = sign(secret_key, hashed_secret);
    if expected.ct_eq_point(signature) {
        return Ok(());
    }
    Err(VerifyError::InvalidSignature)
}

pub fn verify(
    secret_key: &crate::SecretKey,
    secret: &[u8],
    signature: &crate::Point,
) -> Result<(), VerifyError> {
    let hashed_secret = hash_to_curve(secret).map_err(VerifyError::HashToCurve)?;
    verify_point(secret_key, &hashed_secret, signature)
}
