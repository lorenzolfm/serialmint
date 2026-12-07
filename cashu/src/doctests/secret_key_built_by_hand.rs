let _ = cashu::SecretKey(Box::new(zeroize::Zeroizing::new([1_u8; cashu::SCALAR_BYTES])));
