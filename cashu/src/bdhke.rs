use ctutils::CtEq as _;
use k256::elliptic_curve::Group as _;
use sha2::Digest as _;

const HASH_TO_CURVE_DOMAIN: &[u8; 28] = b"Secp256k1_HashToCurve_Cashu_";

pub const HASH_TO_CURVE_ATTEMPTS_MAX: u32 = 1 << 16;

const _: () = assert!(crate::POINT_COMPRESSED_BYTES == 1 + 32);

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

#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlindError {
    HashToCurve(HashToCurveError),
    Identity,
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Display for BlindError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::Identity => formatter.write_str("blinding produced the point at infinity"),
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl std::error::Error for BlindError {}

#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnblindError;

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Display for UnblindError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("unblinding produced the point at infinity")
    }
}

#[cfg(any(test, feature = "testing"))]
impl std::error::Error for UnblindError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSignature;

impl std::fmt::Display for InvalidSignature {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("proof signature verification failed")
    }
}

impl std::error::Error for InvalidSignature {}

#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    HashToCurve(HashToCurveError),
    InvalidSignature,
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Display for VerifyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::InvalidSignature => std::fmt::Display::fmt(&InvalidSignature, formatter),
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl std::error::Error for VerifyError {}

#[derive(Debug, Clone, Copy)]
pub struct PointSignature<'a> {
    pub hashed_secret: &'a crate::Point,
    pub signature: &'a crate::Point,
}

pub fn hash_to_curve(message: &[u8]) -> Result<crate::Point, HashToCurveError> {
    #[cfg(feature = "testing")]
    crate::testing::HASH_TO_CURVE_CALLS.update(|calls| calls + 1);
    let mut initial = sha2::Sha256::new();
    initial.update(HASH_TO_CURVE_DOMAIN);
    initial.update(message);
    let message_hash = initial.finalize();

    for counter in 0..HASH_TO_CURVE_ATTEMPTS_MAX {
        let mut round = sha2::Sha256::new();
        round.update(message_hash);
        round.update(counter.to_le_bytes());
        let digest: [u8; 32] = round.finalize().into();
        if let Some(point) = crate::Point::from_even_x(&digest) {
            assert_eq!(point.to_compressed_bytes()[0], crate::point::COMPRESSED_EVEN);
            return Ok(point);
        }
    }
    Err(HashToCurveError)
}

#[cfg(any(test, feature = "testing"))]
pub fn blind(secret: &[u8], blinding_factor: &crate::Scalar) -> Result<crate::Point, BlindError> {
    let hashed_secret = hash_to_curve(secret).map_err(BlindError::HashToCurve)?;
    let blinded = hashed_secret.projective() + blinding_factor.public_key().projective();
    crate::Point::from_projective(blinded).ok_or(BlindError::Identity)
}

#[cfg(any(test, feature = "testing"))]
#[must_use]
pub fn sign(secret_key: &crate::SecretKey, blinded_message: &crate::Point) -> crate::Point {
    let scalar = secret_key.non_zero_scalar();
    let signed = blinded_message.projective() * *scalar.as_ref();
    crate::Point::from_projective(signed)
        .unwrap_or_else(|| unreachable!("a non-zero scalar times a curve point is never identity"))
}

#[cfg(any(test, feature = "testing"))]
pub fn unblind(
    blinded_signature: &crate::Point,
    blinding_factor: &crate::Scalar,
    mint_public_key: &crate::Point,
) -> Result<crate::Point, UnblindError> {
    let offset = mint_public_key.projective() * *blinding_factor.as_k256();
    let unblinded = blinded_signature.projective() - offset;
    crate::Point::from_projective(unblinded).ok_or(UnblindError)
}

pub fn verify_point(
    secret_key: &crate::SecretKey,
    statement: PointSignature<'_>,
) -> Result<(), InvalidSignature> {
    #[cfg(feature = "testing")]
    crate::testing::VERIFY_POINT_CALLS.update(|calls| calls + 1);
    let expected = statement.hashed_secret.projective() * *secret_key.non_zero_scalar().as_ref();
    assert!(!bool::from(expected.is_identity()));
    if bool::from(expected.ct_eq(&statement.signature.projective())) {
        return Ok(());
    }
    Err(InvalidSignature)
}

#[cfg(any(test, feature = "testing"))]
pub fn verify(
    secret_key: &crate::SecretKey,
    secret: &[u8],
    signature: &crate::Point,
) -> Result<(), VerifyError> {
    let hashed_secret = hash_to_curve(secret).map_err(VerifyError::HashToCurve)?;
    verify_point(secret_key, PointSignature { hashed_secret: &hashed_secret, signature })
        .map_err(|InvalidSignature| VerifyError::InvalidSignature)
}

#[cfg(test)]
mod tests {
    #[test]
    fn verify_point_matches_reference_sign_and_handles_identity_boundaries() {
        assert_eq!(crate::Point::from_affine(k256::AffinePoint::IDENTITY), None);

        let scalar_hexes = [
            "0000000000000000000000000000000000000000000000000000000000000001",
            "0000000000000000000000000000000000000000000000000000000000000002",
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364140",
        ];
        let negation_scalar = crate::Scalar::from_hex(
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364140",
        )
        .unwrap();
        let negation_key = crate::SecretKey::from_bytes(&negation_scalar.to_bytes()).unwrap();
        let hashed_secret = super::hash_to_curve(b"projective-verify-point").unwrap();
        let other_hashed_secret = super::hash_to_curve(b"projective-verify-point-other").unwrap();
        assert_eq!(crate::Point::from_affine(hashed_secret.affine()), Some(hashed_secret));

        for hex in scalar_hexes {
            let scalar = crate::Scalar::from_hex(hex).unwrap();
            let secret_key = crate::SecretKey::from_bytes(&scalar.to_bytes()).unwrap();
            let valid_signature = super::sign(&secret_key, &hashed_secret);
            assert_eq!(
                super::verify_point(
                    &secret_key,
                    super::PointSignature {
                        hashed_secret: &hashed_secret,
                        signature: &valid_signature,
                    },
                ),
                Ok(()),
            );

            let negated_signature = super::sign(&negation_key, &valid_signature);
            assert_eq!(
                crate::Point::from_projective(
                    valid_signature.projective() + negated_signature.projective(),
                ),
                None,
            );
            assert_eq!(
                super::verify_point(
                    &secret_key,
                    super::PointSignature {
                        hashed_secret: &hashed_secret,
                        signature: &negated_signature,
                    },
                ),
                Err(super::InvalidSignature),
            );

            assert_eq!(
                super::verify_point(
                    &secret_key,
                    super::PointSignature {
                        hashed_secret: &other_hashed_secret,
                        signature: &valid_signature,
                    },
                ),
                Err(super::InvalidSignature),
            );

            let shifted_signature = crate::Point::from_projective(
                valid_signature.projective() + k256::ProjectivePoint::GENERATOR,
            )
            .unwrap();
            assert_eq!(
                super::verify_point(
                    &secret_key,
                    super::PointSignature {
                        hashed_secret: &hashed_secret,
                        signature: &shifted_signature,
                    },
                ),
                Err(super::InvalidSignature),
            );
        }
    }
}
