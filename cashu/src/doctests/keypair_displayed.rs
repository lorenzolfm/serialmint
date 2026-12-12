fn main() {
    let secret_key = cashu::SecretKey::from_bytes(&[1_u8; cashu::SCALAR_BYTES]).unwrap();
    let pair = cashu::Keypair::from_secret_key(secret_key);
    let _ = format!("{pair}");
}
