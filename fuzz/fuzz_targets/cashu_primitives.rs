#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(point) = cashu::Point::from_compressed_bytes(data) {
        let compressed = point.to_compressed_bytes();
        assert_eq!(compressed.as_slice(), data);
        let hex = point.to_hex();
        assert_eq!(cashu::Point::from_hex(&hex), Ok(point));
    }

    if let Ok(scalar) = cashu::Scalar::from_bytes(data) {
        let bytes = scalar.to_bytes();
        assert_eq!(bytes.as_slice(), data);
        let hex = scalar.to_hex();
        assert_eq!(cashu::Scalar::from_hex(&hex), Ok(scalar));
    }

    if let Ok(keyset_id) = cashu::KeysetId::from_bytes(data) {
        assert_eq!(keyset_id.as_bytes(), data);
        let hex = keyset_id.to_hex();
        assert_eq!(cashu::KeysetId::from_hex(&hex), Ok(keyset_id));
        std::hint::black_box(keyset_id.version());
    }

    if let Ok(bytes) = <[u8; cashu::SCHNORR_SIGNATURE_BYTES]>::try_from(data)
        && let Ok(signature) = cashu::SchnorrSignature::from_bytes(&bytes)
    {
        assert_eq!(signature.to_bytes(), bytes);
        let hex = signature.to_hex();
        assert_eq!(cashu::SchnorrSignature::from_hex(&hex), Ok(signature));
    }

    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(point) = cashu::Point::from_hex(text) {
            assert_eq!(
                cashu::Point::from_compressed_bytes(&point.to_compressed_bytes()),
                Ok(point)
            );
        }
        if let Ok(scalar) = cashu::Scalar::from_hex(text) {
            assert_eq!(cashu::Scalar::from_bytes(&scalar.to_bytes()), Ok(scalar));
        }
        if let Ok(keyset_id) = cashu::KeysetId::from_hex(text) {
            assert_eq!(cashu::KeysetId::from_bytes(keyset_id.as_bytes()), Ok(keyset_id));
        }
        if let Ok(signature) = cashu::SchnorrSignature::from_hex(text) {
            assert_eq!(cashu::SchnorrSignature::from_bytes(&signature.to_bytes()), Ok(signature));
        }
        if let Ok(unit) = cashu::Unit::parse(text) {
            assert_eq!(unit.as_str(), text);
        }
    }

    if data.len() >= cashu::POINT_COMPRESSED_BYTES + cashu::SCHNORR_SIGNATURE_BYTES {
        let (point_bytes, rest) = data.split_at(cashu::POINT_COMPRESSED_BYTES);
        let (sig_bytes, message) = rest.split_at(cashu::SCHNORR_SIGNATURE_BYTES);
        if let (Ok(point), Ok(sig_array)) = (
            cashu::Point::from_compressed_bytes(point_bytes),
            <[u8; cashu::SCHNORR_SIGNATURE_BYTES]>::try_from(sig_bytes),
        ) && let Ok(signature) = cashu::SchnorrSignature::from_bytes(&sig_array)
        {
            std::hint::black_box(
                cashu::verify_schnorr_message(&point, message, &signature).is_ok(),
            );
            if let Ok(digest) = <[u8; 32]>::try_from(message) {
                std::hint::black_box(
                    cashu::verify_schnorr_digest(&point, &digest, &signature).is_ok(),
                );
            }
        }
    }

    if data.len() <= 256 {
        std::hint::black_box(cashu::hash_to_curve(data).is_ok());
    }
});
