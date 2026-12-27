pub use crate::schnorr::SchnorrVerificationProbe;

std::thread_local! {
    pub(crate) static HASH_TO_CURVE_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static VERIFY_POINT_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static SIGN_WITH_DLEQ_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static DECOMPRESS_POINT_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[derive(Debug, PartialEq, Eq)]
pub struct PointCalls {
    pub hash_to_curve: usize,
    pub verify_point: usize,
    pub sign_with_dleq: usize,
    pub decompress_point: usize,
}

#[must_use]
pub fn point_calls_on_current_thread() -> PointCalls {
    PointCalls {
        hash_to_curve: HASH_TO_CURVE_CALLS.get(),
        verify_point: VERIFY_POINT_CALLS.get(),
        sign_with_dleq: SIGN_WITH_DLEQ_CALLS.get(),
        decompress_point: DECOMPRESS_POINT_CALLS.get(),
    }
}

#[must_use]
pub fn seed() -> crate::Seed {
    crate::Seed(Box::new(zeroize::Zeroizing::new([0x42_u8; crate::SEED_BYTES])))
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_hashing_verification_signing_and_point_decoding_separately() {
        let key = crate::SecretKey::from_bytes(&[1; crate::SCALAR_BYTES]).unwrap();
        let mut expected = super::point_calls_on_current_thread();
        let hashed_secret = crate::hash_to_curve(b"counter").unwrap();
        expected.hash_to_curve += 1;
        assert_eq!(super::point_calls_on_current_thread(), expected);
        let signature = crate::sign(&key, &hashed_secret);
        crate::verify_point(
            &key,
            crate::PointSignature { hashed_secret: &hashed_secret, signature: &signature },
        )
        .unwrap();
        expected.verify_point += 1;
        assert_eq!(super::point_calls_on_current_thread(), expected);
        crate::sign_with_dleq(&key, &hashed_secret).unwrap();
        expected.sign_with_dleq += 1;
        assert_eq!(super::point_calls_on_current_thread(), expected);
        let keypair = crate::Keypair::from_secret_key(key);
        assert_eq!(crate::sign_with_dleq_batch(&[]).unwrap(), Vec::new());
        assert_eq!(super::point_calls_on_current_thread(), expected);
        let batch_signed =
            crate::sign_with_dleq_batch(&[(&keypair, hashed_secret), (&keypair, signature)])
                .unwrap();
        assert_eq!(batch_signed.len(), 2);
        expected.sign_with_dleq += 2;
        assert_eq!(super::point_calls_on_current_thread(), expected);
        assert_eq!(crate::Point::from_hex(&hashed_secret.to_hex()).unwrap(), hashed_secret);
        expected.decompress_point += 1;
        assert_eq!(super::point_calls_on_current_thread(), expected);
    }
}
