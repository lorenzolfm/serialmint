#[cfg(any(test, feature = "testing", debug_assertions))]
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
pub struct SignedBlindedMessage {
    pub blinded_signature: crate::Point,
    pub dleq: DleqProof,
}

#[derive(Debug, Clone, Copy)]
pub struct HashEPoints<'a> {
    pub r1: &'a crate::Point,
    pub r2: &'a crate::Point,
    pub mint_public_key: &'a crate::Point,
    pub blinded_signature: &'a crate::Point,
}

#[derive(Debug, Clone, Copy)]
pub struct BlindSignature<'a> {
    pub mint_public_key: &'a crate::Point,
    pub blinded_message: &'a crate::Point,
    pub blinded_signature: &'a crate::Point,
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

#[cfg(any(test, feature = "testing", debug_assertions))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidBlindSignatureDleq {
    Identity,
    Mismatch,
}

#[cfg(any(test, feature = "testing", debug_assertions))]
impl std::fmt::Display for InvalidBlindSignatureDleq {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Identity => formatter.write_str("DLEQ verification produced point at infinity"),
            Self::Mismatch => formatter.write_str("DLEQ proof verification failed"),
        }
    }
}

#[cfg(any(test, feature = "testing", debug_assertions))]
impl std::error::Error for InvalidBlindSignatureDleq {}

#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidDleq {
    HashToCurve(crate::HashToCurveError),
    Identity,
    Mismatch,
}

#[cfg(any(test, feature = "testing"))]
impl std::fmt::Display for InvalidDleq {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::Identity => {
                std::fmt::Display::fmt(&InvalidBlindSignatureDleq::Identity, formatter)
            },
            Self::Mismatch => {
                std::fmt::Display::fmt(&InvalidBlindSignatureDleq::Mismatch, formatter)
            },
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl std::error::Error for InvalidDleq {}

#[must_use]
pub fn hash_e(input: HashEPoints<'_>) -> [u8; SHA256_BYTES] {
    let points = [input.r1, input.r2, input.mint_public_key, input.blinded_signature];
    assert_eq!(points.len(), HASH_E_POINTS);
    let mut encoded = [0_u8; HASH_E_HEX_BYTES];
    let chunk_bytes = crate::POINT_UNCOMPRESSED_BYTES * 2;
    for (index, point) in points.iter().enumerate() {
        let uncompressed = point.to_uncompressed_bytes();
        let start = index * chunk_bytes;
        crate::hex::encode_lowercase_into(&uncompressed, &mut encoded[start..start + chunk_bytes]);
    }
    sha2::Sha256::digest(encoded).into()
}

#[cfg(any(test, feature = "testing"))]
pub fn sign_with_dleq(
    secret_key: &crate::SecretKey,
    blinded_message: &crate::Point,
) -> Result<SignedBlindedMessage, DleqError> {
    let mint_public_key = secret_key.public_key();
    sign_with_dleq_parts(secret_key, &mint_public_key, blinded_message)
}

pub fn sign_with_dleq_with_keypair(
    keypair: &crate::Keypair,
    blinded_message: &crate::Point,
) -> Result<SignedBlindedMessage, DleqError> {
    let mint_public_key = keypair.public_key();
    sign_with_dleq_parts(keypair.secret_key(), &mint_public_key, blinded_message)
}

fn sign_with_dleq_parts(
    secret_key: &crate::SecretKey,
    mint_public_key: &crate::Point,
    blinded_message: &crate::Point,
) -> Result<SignedBlindedMessage, DleqError> {
    #[cfg(feature = "testing")]
    crate::testing::SIGN_WITH_DLEQ_CALLS.update(|calls| calls + 1);
    debug_assert_eq!(*mint_public_key, secret_key.public_key());
    let blinded_signature = crate::sign(secret_key, blinded_message);
    let statement =
        BlindSignature { mint_public_key, blinded_message, blinded_signature: &blinded_signature };
    let nonce = sign_with_dleq_derive_nonce(secret_key, statement)?;
    let nonce_scalar = nonce.non_zero_scalar();
    let r1 = nonce.public_key();
    let r2 = crate::Point::from_projective(blinded_message.projective() * *nonce_scalar.as_ref())
        .unwrap_or_else(|| unreachable!("a non-zero nonce times B' is never identity"));
    let e_bytes = hash_e(HashEPoints {
        r1: &r1,
        r2: &r2,
        mint_public_key,
        blinded_signature: &blinded_signature,
    });
    let e = crate::Scalar::from_array(e_bytes).ok_or(DleqError::DegenerateChallenge)?;
    let secret_scalar = secret_key.non_zero_scalar();
    let product = zeroize::Zeroizing::new(*e.as_k256() * *secret_scalar.as_ref());
    let sum = zeroize::Zeroizing::new(*nonce_scalar.as_ref() + *product);
    let response: Option<k256::NonZeroScalar> = k256::NonZeroScalar::new(*sum).into();
    let response = response.ok_or(DleqError::DegenerateResponse)?;
    let dleq = DleqProof { e, s: crate::Scalar::from_non_zero(response) };
    #[cfg(debug_assertions)]
    debug_assert_eq!(verify_dleq_blind_signature(statement, &dleq), Ok(()));
    Ok(SignedBlindedMessage { blinded_signature, dleq })
}

#[cfg(any(test, feature = "testing", debug_assertions))]
pub fn verify_dleq_blind_signature(
    statement: BlindSignature<'_>,
    proof: &DleqProof,
) -> Result<(), InvalidBlindSignatureDleq> {
    let r1 = k256::ProjectivePoint::mul_by_generator(proof.s.as_k256())
        - statement.mint_public_key.projective() * *proof.e.as_k256();
    let r1 = crate::Point::from_projective(r1).ok_or(InvalidBlindSignatureDleq::Identity)?;
    let r2 = statement.blinded_message.projective() * *proof.s.as_k256()
        - statement.blinded_signature.projective() * *proof.e.as_k256();
    let r2 = crate::Point::from_projective(r2).ok_or(InvalidBlindSignatureDleq::Identity)?;
    let expected = hash_e(HashEPoints {
        r1: &r1,
        r2: &r2,
        mint_public_key: statement.mint_public_key,
        blinded_signature: statement.blinded_signature,
    });
    if bool::from(proof.e.to_bytes().ct_eq(&expected)) {
        return Ok(());
    }
    Err(InvalidBlindSignatureDleq::Mismatch)
}

#[cfg(any(test, feature = "testing"))]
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
        signature.projective() + mint_public_key.projective() * *blinding_factor.as_k256();
    let blinded_signature =
        crate::Point::from_projective(blinded_signature).ok_or(InvalidDleq::Identity)?;
    let statement = BlindSignature {
        mint_public_key,
        blinded_message: &blinded_message,
        blinded_signature: &blinded_signature,
    };
    verify_dleq_blind_signature(statement, proof).map_err(|error| match error {
        InvalidBlindSignatureDleq::Identity => InvalidDleq::Identity,
        InvalidBlindSignatureDleq::Mismatch => InvalidDleq::Mismatch,
    })
}

fn sign_with_dleq_derive_nonce(
    secret_key: &crate::SecretKey,
    statement: BlindSignature<'_>,
) -> Result<crate::SecretKey, DleqError> {
    let mut message = [0_u8; NONCE_MESSAGE_BYTES];
    let domain_end = NONCE_DOMAIN.len();
    let public_key_end = domain_end + crate::POINT_UNCOMPRESSED_BYTES;
    let blinded_message_end = public_key_end + crate::POINT_UNCOMPRESSED_BYTES;
    let blinded_signature_end = blinded_message_end + crate::POINT_UNCOMPRESSED_BYTES;
    assert_eq!(blinded_signature_end + 1, NONCE_MESSAGE_BYTES);

    message[..domain_end].copy_from_slice(NONCE_DOMAIN);
    message[domain_end..public_key_end]
        .copy_from_slice(&statement.mint_public_key.to_uncompressed_bytes());
    message[public_key_end..blinded_message_end]
        .copy_from_slice(&statement.blinded_message.to_uncompressed_bytes());
    message[blinded_message_end..blinded_signature_end]
        .copy_from_slice(&statement.blinded_signature.to_uncompressed_bytes());

    let key_bytes = secret_key.to_bytes();
    for counter in u8::MIN..=u8::MAX {
        message[blinded_signature_end] = counter;
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&*key_bytes)
            .unwrap_or_else(|_| unreachable!("HMAC-SHA256 accepts any key length"));
        mac.update(&message);
        let digest: zeroize::Zeroizing<[u8; crate::SCALAR_BYTES]> =
            zeroize::Zeroizing::new(mac.finalize().into_bytes().into());
        if let Some(nonce) = crate::SecretKey::from_array(&digest) {
            return Ok(nonce);
        }
    }
    Err(DleqError::NonceExhausted)
}

#[cfg(test)]
mod tests {
    #[test]
    fn mul_by_generator_matches_generator_multiplication() {
        let scalar_hexes = [
            "0000000000000000000000000000000000000000000000000000000000000001",
            "0000000000000000000000000000000000000000000000000000000000000007",
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364140",
        ];

        for hex in scalar_hexes {
            let scalar = crate::Scalar::from_hex(hex).unwrap();
            let secret_key = crate::SecretKey::from_bytes(&scalar.to_bytes()).unwrap();
            let expected =
                crate::Point::from_projective(k256::ProjectivePoint::GENERATOR * *scalar.as_k256())
                    .unwrap();

            assert_eq!(secret_key.public_key(), expected);
            assert_eq!(scalar.public_key(), expected);

            let blinded_message = crate::blind(b"generator-equivalence", &scalar).unwrap();
            let signed = super::sign_with_dleq(&secret_key, &blinded_message).unwrap();
            let statement = super::BlindSignature {
                mint_public_key: &expected,
                blinded_message: &blinded_message,
                blinded_signature: &signed.blinded_signature,
            };

            let r1_reference = crate::Point::from_projective(
                k256::ProjectivePoint::GENERATOR * *signed.dleq.s.as_k256()
                    - expected.projective() * *signed.dleq.e.as_k256(),
            )
            .unwrap();
            let r1_mul_by_generator = crate::Point::from_projective(
                k256::ProjectivePoint::mul_by_generator(signed.dleq.s.as_k256())
                    - expected.projective() * *signed.dleq.e.as_k256(),
            )
            .unwrap();
            assert_eq!(r1_mul_by_generator, r1_reference);
            assert_eq!(super::verify_dleq_blind_signature(statement, &signed.dleq), Ok(()));
        }
    }
}
