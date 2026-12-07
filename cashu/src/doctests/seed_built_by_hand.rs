let _ = cashu::Seed(Box::new(zeroize::Zeroizing::new([1_u8; cashu::SEED_BYTES])));
