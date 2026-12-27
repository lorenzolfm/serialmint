#[cfg(any(test, feature = "testing", debug_assertions))]
use ctutils::CtEq as _;
use hmac::KeyInit as _;
use hmac::Mac as _;
use k256::elliptic_curve::point::BatchNormalize as _;
use sha2::Digest as _;

const NONCE_DOMAIN: &[u8; 15] = b"Cashu_DLEQ_R_v1";
const SHA256_BYTES: usize = 32;
const HASH_E_POINTS: usize = 4;
const HASH_E_HEX_BYTES: usize = HASH_E_POINTS * crate::POINT_UNCOMPRESSED_BYTES * 2;
const NONCE_MESSAGE_BYTES: usize = NONCE_DOMAIN.len() + 3 * crate::POINT_UNCOMPRESSED_BYTES + 1;

pub const NONCE_ATTEMPTS_MAX: u16 = 256;
pub const DLEQ_BATCH_MAX: usize = 4096;

const _: () = assert!(SHA256_BYTES == crate::SCALAR_BYTES);
const _: () = assert!(HASH_E_HEX_BYTES == 520);
const _: () = assert!(NONCE_MESSAGE_BYTES == 211);
const _: () = assert!(NONCE_ATTEMPTS_MAX == 1 << u8::BITS);
const _: () = assert!(DLEQ_BATCH_MAX > 0);
const _: () = assert!(DLEQ_BATCH_MAX.checked_mul(2).is_some());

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

#[cfg(any(test, feature = "testing", debug_assertions))]
#[derive(Debug, Clone, Copy)]
pub struct HashEPoints<'a> {
    pub r1: &'a crate::Point,
    pub r2: &'a crate::Point,
    pub mint_public_key: &'a crate::Point,
    pub blinded_signature: &'a crate::Point,
}

#[cfg(any(test, feature = "testing", debug_assertions))]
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

struct UncompressedPoint([u8; crate::POINT_UNCOMPRESSED_BYTES]);

impl UncompressedPoint {
    fn from_point(point: &crate::Point) -> Self {
        let bytes = point.to_uncompressed_bytes();
        assert_eq!(bytes[0], crate::point::UNCOMPRESSED_PREFIX);
        Self(bytes)
    }

    fn as_bytes(&self) -> &[u8; crate::POINT_UNCOMPRESSED_BYTES] {
        assert_eq!(self.0[0], crate::point::UNCOMPRESSED_PREFIX);
        &self.0
    }
}

#[derive(Clone, Copy)]
struct UncompressedHashEPoints<'a> {
    r1: &'a UncompressedPoint,
    r2: &'a UncompressedPoint,
    mint_public_key: &'a UncompressedPoint,
    blinded_signature: &'a UncompressedPoint,
}

#[derive(Clone, Copy)]
struct NonceStatement<'a> {
    mint_public_key: &'a UncompressedPoint,
    blinded_message: &'a crate::Point,
    blinded_signature: &'a UncompressedPoint,
}

#[derive(Clone, Copy)]
struct ProofInputs<'a> {
    secret_key: &'a crate::SecretKey,
    nonce: &'a crate::SecretKey,
    mint_public_key: &'a UncompressedPoint,
    blinded_signature: &'a UncompressedPoint,
    r1: &'a crate::Point,
    r2: &'a crate::Point,
}

struct PreparedBatchItem {
    blinded_signature: crate::Point,
    mint_public_key: UncompressedPoint,
    blinded_signature_bytes: UncompressedPoint,
    nonce: crate::SecretKey,
}

#[cfg(any(test, feature = "testing", debug_assertions))]
#[must_use]
pub fn hash_e(input: HashEPoints<'_>) -> [u8; SHA256_BYTES] {
    let r1 = UncompressedPoint::from_point(input.r1);
    let r2 = UncompressedPoint::from_point(input.r2);
    let mint_public_key = UncompressedPoint::from_point(input.mint_public_key);
    let blinded_signature = UncompressedPoint::from_point(input.blinded_signature);
    hash_e_uncompressed(UncompressedHashEPoints {
        r1: &r1,
        r2: &r2,
        mint_public_key: &mint_public_key,
        blinded_signature: &blinded_signature,
    })
}

fn hash_e_uncompressed(input: UncompressedHashEPoints<'_>) -> [u8; SHA256_BYTES] {
    let points = [input.r1, input.r2, input.mint_public_key, input.blinded_signature];
    let mut encoded = [0_u8; HASH_E_HEX_BYTES];
    let chunk_bytes = crate::POINT_UNCOMPRESSED_BYTES * 2;
    for (index, point) in points.iter().enumerate() {
        let start = index * chunk_bytes;
        crate::hex::encode_lowercase_into(
            point.as_bytes().as_slice(),
            &mut encoded[start..start + chunk_bytes],
        );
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

#[cfg(any(test, feature = "testing"))]
pub fn sign_with_dleq_with_keypair(
    keypair: &crate::Keypair,
    blinded_message: &crate::Point,
) -> Result<SignedBlindedMessage, DleqError> {
    let mint_public_key = keypair.public_key();
    sign_with_dleq_parts(keypair.secret_key(), &mint_public_key, blinded_message)
}

pub fn sign_with_dleq_batch(
    items: &[(&crate::Keypair, crate::Point)],
) -> Result<Vec<SignedBlindedMessage>, DleqError> {
    assert!(items.len() <= DLEQ_BATCH_MAX);
    match items {
        [] => return Ok(Vec::new()),
        [(keypair, blinded_message)] => {
            let mint_public_key = keypair.public_key();
            let signed =
                sign_with_dleq_parts(keypair.secret_key(), &mint_public_key, blinded_message)?;
            return Ok(vec![signed]);
        },
        _ => {},
    }
    #[cfg(feature = "testing")]
    crate::testing::SIGN_WITH_DLEQ_CALLS.update(|calls| calls + items.len());

    let count = items.len();
    let mut blinded_signatures_projective = Vec::with_capacity(count);
    for (keypair, blinded_message) in items {
        debug_assert_eq!(keypair.public_key(), keypair.secret_key().public_key());
        blinded_signatures_projective
            .push(blinded_message.projective() * *keypair.secret_key().non_zero_scalar().as_ref());
    }
    let blinded_signatures_affine =
        k256::ProjectivePoint::batch_normalize(blinded_signatures_projective.as_slice());
    assert_eq!(blinded_signatures_affine.len(), count);

    let mut prepared = Vec::with_capacity(count);
    let mut r_projective = Vec::with_capacity(count * 2);
    for ((keypair, blinded_message), affine) in items.iter().zip(blinded_signatures_affine) {
        let blinded_signature = crate::Point::from_affine(affine)
            .unwrap_or_else(|| unreachable!("a non-zero scalar times B' is never identity"));
        let mint_public_key = UncompressedPoint::from_point(&keypair.public_key());
        let blinded_signature_bytes = UncompressedPoint::from_point(&blinded_signature);
        let nonce = sign_with_dleq_derive_nonce(
            keypair.secret_key(),
            NonceStatement {
                mint_public_key: &mint_public_key,
                blinded_message,
                blinded_signature: &blinded_signature_bytes,
            },
        )?;
        let nonce_scalar = nonce.non_zero_scalar();
        r_projective.push(k256::ProjectivePoint::mul_by_generator(nonce_scalar.as_ref()));
        r_projective.push(blinded_message.projective() * *nonce_scalar.as_ref());
        prepared.push(PreparedBatchItem {
            blinded_signature,
            mint_public_key,
            blinded_signature_bytes,
            nonce,
        });
    }
    assert_eq!(prepared.len(), count);
    assert_eq!(r_projective.len(), count * 2);

    let r_affine = k256::ProjectivePoint::batch_normalize(r_projective.as_slice());
    assert_eq!(r_affine.len(), count * 2);
    let (r_pairs, r_remainder) = r_affine.as_chunks::<2>();
    assert_eq!(r_remainder.len(), 0);
    assert_eq!(r_pairs.len(), count);

    let mut output = Vec::with_capacity(count);
    for ((batch_item, item), &[r1_affine, r2_affine]) in items.iter().zip(prepared).zip(r_pairs) {
        let keypair = batch_item.0;
        let r1 = crate::Point::from_affine(r1_affine)
            .unwrap_or_else(|| unreachable!("a non-zero nonce times G is never identity"));
        let r2 = crate::Point::from_affine(r2_affine)
            .unwrap_or_else(|| unreachable!("a non-zero nonce times B' is never identity"));
        let dleq = sign_with_dleq_finish_proof(ProofInputs {
            secret_key: keypair.secret_key(),
            nonce: &item.nonce,
            mint_public_key: &item.mint_public_key,
            blinded_signature: &item.blinded_signature_bytes,
            r1: &r1,
            r2: &r2,
        })?;
        #[cfg(debug_assertions)]
        {
            let mint_public_key = keypair.public_key();
            debug_assert_eq!(
                verify_dleq_blind_signature(
                    BlindSignature {
                        mint_public_key: &mint_public_key,
                        blinded_message: &batch_item.1,
                        blinded_signature: &item.blinded_signature,
                    },
                    &dleq,
                ),
                Ok(()),
            );
        }
        output.push(SignedBlindedMessage { blinded_signature: item.blinded_signature, dleq });
    }
    assert_eq!(output.len(), count);
    Ok(output)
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
    let mint_public_key_bytes = UncompressedPoint::from_point(mint_public_key);
    let blinded_signature_bytes = UncompressedPoint::from_point(&blinded_signature);
    let nonce = sign_with_dleq_derive_nonce(
        secret_key,
        NonceStatement {
            mint_public_key: &mint_public_key_bytes,
            blinded_message,
            blinded_signature: &blinded_signature_bytes,
        },
    )?;
    let nonce_scalar = nonce.non_zero_scalar();
    let r_projective = [
        k256::ProjectivePoint::mul_by_generator(nonce_scalar.as_ref()),
        blinded_message.projective() * *nonce_scalar.as_ref(),
    ];
    let [r1_affine, r2_affine] = k256::ProjectivePoint::batch_normalize(&r_projective);
    let r1 = crate::Point::from_affine(r1_affine)
        .unwrap_or_else(|| unreachable!("a non-zero nonce times G is never identity"));
    let r2 = crate::Point::from_affine(r2_affine)
        .unwrap_or_else(|| unreachable!("a non-zero nonce times B' is never identity"));
    let dleq = sign_with_dleq_finish_proof(ProofInputs {
        secret_key,
        nonce: &nonce,
        mint_public_key: &mint_public_key_bytes,
        blinded_signature: &blinded_signature_bytes,
        r1: &r1,
        r2: &r2,
    })?;
    #[cfg(debug_assertions)]
    debug_assert_eq!(
        verify_dleq_blind_signature(
            BlindSignature {
                mint_public_key,
                blinded_message,
                blinded_signature: &blinded_signature,
            },
            &dleq,
        ),
        Ok(()),
    );
    Ok(SignedBlindedMessage { blinded_signature, dleq })
}

fn sign_with_dleq_finish_proof(inputs: ProofInputs<'_>) -> Result<DleqProof, DleqError> {
    let r1 = UncompressedPoint::from_point(inputs.r1);
    let r2 = UncompressedPoint::from_point(inputs.r2);
    let e_bytes = hash_e_uncompressed(UncompressedHashEPoints {
        r1: &r1,
        r2: &r2,
        mint_public_key: inputs.mint_public_key,
        blinded_signature: inputs.blinded_signature,
    });
    let e = crate::Scalar::from_array(e_bytes).ok_or(DleqError::DegenerateChallenge)?;
    let secret_scalar = inputs.secret_key.non_zero_scalar();
    let nonce_scalar = inputs.nonce.non_zero_scalar();
    let product = zeroize::Zeroizing::new(*e.as_k256() * *secret_scalar.as_ref());
    let sum = zeroize::Zeroizing::new(*nonce_scalar.as_ref() + *product);
    let response: Option<k256::NonZeroScalar> = k256::NonZeroScalar::new(*sum).into();
    let response = response.ok_or(DleqError::DegenerateResponse)?;
    Ok(DleqProof { e, s: crate::Scalar::from_non_zero(response) })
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
    statement: NonceStatement<'_>,
) -> Result<crate::SecretKey, DleqError> {
    let mut message = [0_u8; NONCE_MESSAGE_BYTES];
    let domain_end = NONCE_DOMAIN.len();
    let public_key_end = domain_end + crate::POINT_UNCOMPRESSED_BYTES;
    let blinded_message_end = public_key_end + crate::POINT_UNCOMPRESSED_BYTES;
    let blinded_signature_end = blinded_message_end + crate::POINT_UNCOMPRESSED_BYTES;
    assert_eq!(blinded_signature_end + 1, NONCE_MESSAGE_BYTES);

    message[..domain_end].copy_from_slice(NONCE_DOMAIN);
    message[domain_end..public_key_end].copy_from_slice(statement.mint_public_key.as_bytes());
    message[public_key_end..blinded_message_end]
        .copy_from_slice(&statement.blinded_message.to_uncompressed_bytes());
    message[blinded_message_end..blinded_signature_end]
        .copy_from_slice(statement.blinded_signature.as_bytes());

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

    #[test]
    fn sign_with_dleq_batch_matches_single_item_signing_across_chunk_shapes() {
        assert_eq!(super::sign_with_dleq_batch(&[]), Ok(Vec::new()));

        let seed = crate::Seed(Box::new(zeroize::Zeroizing::new([0x5a_u8; crate::SEED_BYTES])));
        let sat = crate::Unit::parse("sat").unwrap();
        let usd = crate::Unit::parse("usd").unwrap();
        let keypairs = [
            crate::Keypair::from_secret_key(
                seed.derive_secret_key(sat, 0, std::num::NonZeroU64::new(1).unwrap()).unwrap(),
            ),
            crate::Keypair::from_secret_key(
                seed.derive_secret_key(sat, 0, std::num::NonZeroU64::new(8).unwrap()).unwrap(),
            ),
            crate::Keypair::from_secret_key(
                seed.derive_secret_key(sat, 1, std::num::NonZeroU64::new(4).unwrap()).unwrap(),
            ),
            crate::Keypair::from_secret_key(
                seed.derive_secret_key(usd, 2, std::num::NonZeroU64::new(16).unwrap()).unwrap(),
            ),
        ];
        let mut blinded_messages = Vec::new();
        for index in 0_u8..12_u8 {
            let mut scalar_bytes = [0_u8; crate::SCALAR_BYTES];
            scalar_bytes[crate::SCALAR_BYTES - 1] = index + 1;
            let blinding = crate::Scalar::from_bytes(&scalar_bytes).unwrap();
            let secret = format!("batch-dleq-secret-{index}");
            blinded_messages.push(crate::blind(secret.as_bytes(), &blinding).unwrap());
        }

        let single_item = [(&keypairs[0], blinded_messages[0])];
        let single_batch = super::sign_with_dleq_batch(&single_item).unwrap();
        let single_expected =
            super::sign_with_dleq_with_keypair(&keypairs[0], &blinded_messages[0]).unwrap();
        assert_eq!(single_batch, vec![single_expected]);

        let pair_items = [(&keypairs[0], blinded_messages[0]), (&keypairs[1], blinded_messages[1])];
        let pair_batch = super::sign_with_dleq_batch(&pair_items).unwrap();
        assert_eq!(
            pair_batch,
            vec![
                super::sign_with_dleq_with_keypair(&keypairs[0], &blinded_messages[0]).unwrap(),
                super::sign_with_dleq_with_keypair(&keypairs[1], &blinded_messages[1]).unwrap(),
            ],
        );

        let multi_items: Vec<(&crate::Keypair, crate::Point)> = blinded_messages
            .iter()
            .enumerate()
            .map(|(index, point)| (&keypairs[index % keypairs.len()], *point))
            .collect();
        let batch_signed = super::sign_with_dleq_batch(&multi_items).unwrap();
        assert_eq!(batch_signed.len(), multi_items.len());
        for ((keypair, blinded_message), actual) in multi_items.iter().zip(&batch_signed) {
            let expected = super::sign_with_dleq_with_keypair(keypair, blinded_message).unwrap();
            assert_eq!(*actual, expected);
            assert_eq!(
                actual.blinded_signature.to_compressed_bytes(),
                expected.blinded_signature.to_compressed_bytes(),
            );
            assert_eq!(actual.dleq.e.to_bytes(), expected.dleq.e.to_bytes());
            assert_eq!(actual.dleq.s.to_bytes(), expected.dleq.s.to_bytes());
            let mint_public_key = keypair.public_key();
            assert_eq!(
                super::verify_dleq_blind_signature(
                    super::BlindSignature {
                        mint_public_key: &mint_public_key,
                        blinded_message,
                        blinded_signature: &actual.blinded_signature,
                    },
                    &actual.dleq,
                ),
                Ok(()),
            );
        }
    }

    #[test]
    #[should_panic(expected = "items.len() <= DLEQ_BATCH_MAX")]
    fn sign_with_dleq_batch_panics_past_maximum() {
        let secret_key = crate::SecretKey::from_bytes(&[1; crate::SCALAR_BYTES]).unwrap();
        let keypair = crate::Keypair::from_secret_key(secret_key);
        let blinded_message = crate::hash_to_curve(b"batch-limit").unwrap();
        let items = vec![(&keypair, blinded_message); super::DLEQ_BATCH_MAX + 1];
        let _ = super::sign_with_dleq_batch(&items);
    }
}
