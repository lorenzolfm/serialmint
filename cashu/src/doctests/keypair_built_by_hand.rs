let secret_key = cashu::SecretKey::from_bytes(&[1_u8; cashu::SCALAR_BYTES]).unwrap();
let public_key = secret_key.public_key();
let _ = cashu::Keypair { secret_key, public_key };
