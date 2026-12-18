pub use crate::schnorr::SchnorrVerificationProbe;

std::thread_local! {
    pub(crate) static HASH_TO_CURVE_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static VERIFY_POINT_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[must_use]
pub fn bdhke_calls_on_current_thread() -> (usize, usize) {
    (HASH_TO_CURVE_CALLS.get(), VERIFY_POINT_CALLS.get())
}

#[must_use]
pub fn seed() -> crate::Seed {
    crate::Seed(Box::new(zeroize::Zeroizing::new([0x42_u8; crate::SEED_BYTES])))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bdhke_counts_hashing_and_verification_separately() {
        let key = crate::SecretKey::from_bytes(&[1; crate::SCALAR_BYTES]).unwrap();
        let (hashes, checks) = super::bdhke_calls_on_current_thread();
        let hashed_secret = crate::hash_to_curve(b"counter").unwrap();
        assert_eq!(super::bdhke_calls_on_current_thread(), (hashes + 1, checks));
        let signature = crate::sign(&key, &hashed_secret);
        crate::verify_point(
            &key,
            crate::PointSignature { hashed_secret: &hashed_secret, signature: &signature },
        )
        .unwrap();
        assert_eq!(super::bdhke_calls_on_current_thread(), (hashes + 1, checks + 1));
    }
}
