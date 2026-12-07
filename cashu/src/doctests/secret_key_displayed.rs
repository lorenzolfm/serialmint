fn main() {
    let key = cashu::SecretKey::from_bytes(&[1_u8; cashu::SCALAR_BYTES]).unwrap();
    let _ = format!("{key}");
}
