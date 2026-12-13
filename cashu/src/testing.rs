pub use crate::schnorr::SchnorrVerificationProbe;

#[must_use]
pub fn seed() -> crate::Seed {
    crate::Seed(Box::new(zeroize::Zeroizing::new([0x42_u8; crate::SEED_BYTES])))
}
