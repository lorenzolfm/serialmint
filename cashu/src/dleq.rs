use ctutils::CtEq as _;
use hmac::KeyInit as _;
use hmac::Mac as _;
use sha2::Digest as _;

const NONCE_DOMAIN: &[u8; 15] = b"Cashu_DLEQ_R_v1";
const SHA256_BYTES: usize = 32;
const HASH_E_POINTS: usize = 4;
const HASH_E_HEX_BYTES: usize = HASH_E_POINTS * crate::POINT_UNCOMPRESSED_BYTES * 2;
const NONCE_MESSAGE_BYTES: usize = NONCE_DOMAIN.len() + 3 * crate::POINT_UNCOMPRESSED_BYTES + 1;

pub const NONCE_ATTEMPTS_MAX: u16 = 256;

const _: () = assert!(SHA256_BYTES == crate::SCALAR_BYTES);
const _: () = assert!(HASH_E_HEX_BYTES == 520);
const _: () = assert!(NONCE_MESSAGE_BYTES == 211);
const _: () = assert!(NONCE_ATTEMPTS_MAX == 1 << u8::BITS);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DleqProof {
    pub e: crate::Scalar,
    pub s: crate::Scalar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DleqError {
    NonceExhausted,
    DegenerateChallenge,
    DegenerateResponse,
}

impl std::fmt::Display for DleqError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonceExhausted => write!(
                formatter,
                "DLEQ deterministic nonce derivation exhausted {NONCE_ATTEMPTS_MAX} attempts"
            ),
            Self::DegenerateChallenge => {
                formatter.write_str("DLEQ challenge hash fell outside the scalar field")
            },
            Self::DegenerateResponse => {
                formatter.write_str("DLEQ response scalar fell outside the scalar field")
            },
        }
    }
}

impl std::error::Error for DleqError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidDleq {
    HashToCurve(crate::HashToCurveError),
    Identity,
    Mismatch,
}

impl std::fmt::Display for InvalidDleq {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::Identity => formatter.write_str("DLEQ verification produced point at infinity"),
            Self::Mismatch => formatter.write_str("DLEQ proof verification failed"),
        }
    }
}

impl std::error::Error for InvalidDleq {}

#[must_use]
pub fn hash_e(
    r1: &crate::Point,
    r2: &crate::Point,
    mint_public_key: &crate::Point,
    blinded_signature: &crate::Point,
) -> [u8; SHA256_BYTES] {
    let points = [r1, r2, mint_public_key, blinded_signature];
    let mut encoded = [0_u8; HASH_E_HEX_BYTES];
    let chunk_bytes = crate::POINT_UNCOMPRESSED_BYTES * 2;
    for (index, point) in points.iter().enumerate() {
        let uncompressed = point.to_uncompressed_bytes();
        let start = index * chunk_bytes;
        crate::hex::encode_lowercase_into(&uncompressed, &mut encoded[start..start + chunk_bytes]);
    }
    sha2::Sha256::digest(encoded).into()
}

pub fn prove_dleq(
    secret_key: &crate::SecretKey,
    blinded_message: &crate::Point,
    blinded_signature: &crate::Point,
) -> Result<DleqProof, DleqError> {
    assert_eq!(crate::sign(secret_key, blinded_message), *blinded_signature);
    let mint_public_key = secret_key.public_key();
    let nonce = derive_nonce(secret_key, &mint_public_key, blinded_message, blinded_signature)?;
    let nonce_scalar = nonce.non_zero_scalar();
    let r1 = nonce.public_key();
    let r2 =
        crate::Point::from_projective(blinded_message.to_projective() * *nonce_scalar.as_ref())
            .unwrap_or_else(|_| unreachable!("a non-zero nonce times B' is never identity"));
    let e_bytes = hash_e(&r1, &r2, &mint_public_key, blinded_signature);
    let e = crate::Scalar::from_array(e_bytes).map_err(|_| DleqError::DegenerateChallenge)?;
    let secret_scalar = secret_key.non_zero_scalar();
    let product = zeroize::Zeroizing::new(*e.as_k256() * *secret_scalar.as_ref());
    let sum = zeroize::Zeroizing::new(*nonce_scalar.as_ref() + *product);
    let response: Option<k256::NonZeroScalar> = k256::NonZeroScalar::new(*sum).into();
    let response = response.ok_or(DleqError::DegenerateResponse)?;
    let proof = DleqProof { e, s: crate::Scalar::from_non_zero(response) };
    assert_eq!(
        verify_dleq_blind_signature(&mint_public_key, blinded_message, blinded_signature, &proof),
        Ok(())
    );
    Ok(proof)
}

pub fn verify_dleq_blind_signature(
    mint_public_key: &crate::Point,
    blinded_message: &crate::Point,
    blinded_signature: &crate::Point,
    proof: &DleqProof,
) -> Result<(), InvalidDleq> {
    let r1 = k256::ProjectivePoint::GENERATOR * *proof.s.as_k256()
        - mint_public_key.to_projective() * *proof.e.as_k256();
    let r1 = crate::Point::from_projective(r1).map_err(|_| InvalidDleq::Identity)?;
    let r2 = blinded_message.to_projective() * *proof.s.as_k256()
        - blinded_signature.to_projective() * *proof.e.as_k256();
    let r2 = crate::Point::from_projective(r2).map_err(|_| InvalidDleq::Identity)?;
    let expected = hash_e(&r1, &r2, mint_public_key, blinded_signature);
    if bool::from(proof.e.to_bytes().ct_eq(&expected)) {
        return Ok(());
    }
    Err(InvalidDleq::Mismatch)
}

pub fn verify_dleq_proof(
    mint_public_key: &crate::Point,
    secret: &[u8],
    signature: &crate::Point,
    blinding_factor: &crate::Scalar,
    proof: &DleqProof,
) -> Result<(), InvalidDleq> {
    let blinded_message = crate::blind(secret, blinding_factor).map_err(|error| match error {
        crate::BlindError::HashToCurve(hash_error) => InvalidDleq::HashToCurve(hash_error),
        crate::BlindError::Identity => InvalidDleq::Identity,
    })?;
    let blinded_signature =
        signature.to_projective() + mint_public_key.to_projective() * *blinding_factor.as_k256();
    let blinded_signature =
        crate::Point::from_projective(blinded_signature).map_err(|_| InvalidDleq::Identity)?;
    verify_dleq_blind_signature(mint_public_key, &blinded_message, &blinded_signature, proof)
}

fn derive_nonce(
    secret_key: &crate::SecretKey,
    mint_public_key: &crate::Point,
    blinded_message: &crate::Point,
    blinded_signature: &crate::Point,
) -> Result<crate::SecretKey, DleqError> {
    let mut message = [0_u8; NONCE_MESSAGE_BYTES];
    let domain_end = NONCE_DOMAIN.len();
    let public_key_end = domain_end + crate::POINT_UNCOMPRESSED_BYTES;
    let blinded_message_end = public_key_end + crate::POINT_UNCOMPRESSED_BYTES;
    let blinded_signature_end = blinded_message_end + crate::POINT_UNCOMPRESSED_BYTES;
    assert_eq!(blinded_signature_end + 1, NONCE_MESSAGE_BYTES);

    message[..domain_end].copy_from_slice(NONCE_DOMAIN);
    message[domain_end..public_key_end].copy_from_slice(&mint_public_key.to_uncompressed_bytes());
    message[public_key_end..blinded_message_end]
        .copy_from_slice(&blinded_message.to_uncompressed_bytes());
    message[blinded_message_end..blinded_signature_end]
        .copy_from_slice(&blinded_signature.to_uncompressed_bytes());

    for counter in u8::MIN..=u8::MAX {
        message[blinded_signature_end] = counter;
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret_key.as_bytes())
            .unwrap_or_else(|_| unreachable!("HMAC-SHA256 accepts any key length"));
        mac.update(&message);
        let digest = zeroize::Zeroizing::new(mac.finalize().into_bytes());
        if let Ok(nonce) = crate::SecretKey::from_bytes(&digest) {
            return Ok(nonce);
        }
    }
    Err(DleqError::NonceExhausted)
}
