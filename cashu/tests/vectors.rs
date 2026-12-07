#[cfg(test)]
mod vectors {
    fn decode_hex(text: &str) -> Vec<u8> {
        let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
        assert_eq!(remainder, []);
        let mut output = Vec::with_capacity(pairs.len());
        for &[high_byte, low_byte] in pairs {
            let high = nibble(high_byte);
            let low = nibble(low_byte);
            output.push((high << 4) | low);
        }
        output
    }

    fn nibble(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => panic!("invalid hex byte: {byte}"),
        }
    }

    fn amount(value: u64) -> std::num::NonZeroU64 {
        std::num::NonZeroU64::new(value).unwrap()
    }

    fn unit(text: &str) -> cashu::Unit {
        cashu::Unit::parse(text).unwrap()
    }

    #[test]
    fn nut01_rejects_short_and_uncompressed_public_keys() {
        let missing_byte = "03a40f20667ed53513075dc51e715ff2046cad64eb68960632269ba7f0210e38";
        assert_eq!(cashu::Point::from_hex(missing_byte), Err(cashu::PointHexError::InvalidHex));

        let uncompressed = "04fd4ce5a16b65576145949e6f99f445f8249fee17c606b688b504a849cdc452de\
                        3625246cb2c27dac965cb7200a5986467eee92eb7d496bbf1453b074e223e481";
        assert_eq!(cashu::Point::from_hex(uncompressed), Err(cashu::PointHexError::InvalidHex));
        assert_eq!(
            cashu::Point::from_compressed_bytes(&decode_hex(uncompressed)),
            Err(cashu::PointBytesError::NotCompressed)
        );
        assert_eq!(
            cashu::Point::from_compressed_bytes(&[]),
            Err(cashu::PointBytesError::NotCompressed)
        );

        let bad_prefix = [0x04_u8; cashu::POINT_COMPRESSED_BYTES];
        assert_eq!(
            cashu::Point::from_compressed_bytes(&bad_prefix),
            Err(cashu::PointBytesError::NotCompressed)
        );

        let bad_prefix_hex = "040000000000000000000000000000000000000000000000000000000000000001";
        assert_eq!(
            cashu::Point::from_hex(bad_prefix_hex),
            Err(cashu::PointHexError::NotCompressed)
        );

        let off_curve = "020000000000000000000000000000000000000000000000000000000000000005";
        assert_eq!(cashu::Point::from_hex(off_curve), Err(cashu::PointHexError::NotOnCurve));

        let uppercase_valid = "03A40F20667ED53513075DC51E715FF2046CAD64EB68960632269BA7F0210E38BC";
        let parsed: cashu::Point = uppercase_valid.parse().unwrap();
        assert_eq!(parsed.to_hex(), uppercase_valid.to_ascii_lowercase());
    }

    #[test]
    fn scalar_and_seed_validation_and_derivation() {
        assert_eq!(
            cashu::Scalar::from_bytes(&[0_u8; 31]),
            Err(cashu::ScalarBytesError::Length(31))
        );
        assert_eq!(
            cashu::Scalar::from_bytes(&[0_u8; 32]),
            Err(cashu::ScalarBytesError::OutOfRange)
        );
        assert_eq!(
            cashu::Scalar::from_bytes(&[0xff_u8; 32]),
            Err(cashu::ScalarBytesError::OutOfRange)
        );
        assert_eq!(cashu::Scalar::from_hex("00"), Err(cashu::ScalarHexError::InvalidHex));
        assert_eq!(
            cashu::Scalar::from_hex(
                "0000000000000000000000000000000000000000000000000000000000000000"
            ),
            Err(cashu::ScalarHexError::OutOfRange)
        );

        let one = cashu::Scalar::from_hex(
            "0000000000000000000000000000000000000000000000000000000000000001",
        )
        .unwrap();
        assert_eq!(
            one.to_string(),
            "0000000000000000000000000000000000000000000000000000000000000001"
        );

        assert_eq!(
            cashu::SecretKey::from_bytes(&[0_u8; 31]).err(),
            Some(cashu::ScalarBytesError::Length(31))
        );
        assert_eq!(
            cashu::SecretKey::from_bytes(&[0_u8; 32]).err(),
            Some(cashu::ScalarBytesError::OutOfRange)
        );
        assert_eq!(
            cashu::SecretKey::from_bytes(&[0xff_u8; 32]).err(),
            Some(cashu::ScalarBytesError::OutOfRange)
        );

        assert_eq!(cashu::Unit::parse("SAT"), Err(cashu::InvalidUnit));
        assert_eq!(cashu::Unit::parse(""), Err(cashu::InvalidUnit));
        assert_eq!(cashu::Unit::parse("sat|fee"), Err(cashu::InvalidUnit));
        let max_unit = "0123456789abcdef";
        assert_eq!(max_unit.len(), cashu::UNIT_BYTES_MAX);
        assert_eq!(cashu::Unit::parse(max_unit).unwrap().as_str(), max_unit);
        assert_eq!(cashu::Unit::parse("aaaaaaaaaaaaaaaaa"), Err(cashu::InvalidUnit));
        assert_eq!("sat".parse::<cashu::Unit>().unwrap().as_str(), "sat");
        assert_eq!(format!("{}", unit("sat")), "sat");
        assert_eq!(format!("{:?}", unit("sat")), "\"sat\"");
        assert!(unit("btc") < unit("sat"));
        assert_eq!(unit("sat").partial_cmp(&unit("usd")), Some(std::cmp::Ordering::Less));
        assert_eq!(unit("usd").cmp(&unit("sat")), std::cmp::Ordering::Greater);

        assert!("not-base64".parse::<cashu::Seed>().is_err());
        let base64_seed = "l9BvuFecQ4IKFtWhl9vPXIGeL21mLNy31YzwxnbNQOInDDZCxeeH0avPXIVyfZXX\
                       nmFlIq7So5h8i0Volfc3NQ==";
        let parsed_seed: cashu::Seed = base64_seed.parse().unwrap();
        let sat = unit("sat");
        let usd = unit("usd");
        let k0_1 = parsed_seed.derive_secret_key(sat, 0, amount(1)).unwrap();
        let k0_1_again = parsed_seed.derive_secret_key(sat, 0, amount(1)).unwrap();
        let k0_2 = parsed_seed.derive_secret_key(sat, 0, amount(2)).unwrap();
        let k1_1 = parsed_seed.derive_secret_key(sat, 1, amount(1)).unwrap();
        let k0_1_usd = parsed_seed.derive_secret_key(usd, 0, amount(1)).unwrap();

        assert_eq!(k0_1.public_key(), k0_1_again.public_key());
        assert_ne!(k0_1.public_key(), k0_2.public_key());
        assert_ne!(k0_1.public_key(), k1_1.public_key());
        assert_ne!(k0_1.public_key(), k0_1_usd.public_key());
    }

    #[test]
    fn error_messages_are_non_empty() {
        let errors: Vec<Box<dyn std::error::Error>> = vec![
            Box::new(cashu::PointBytesError::NotCompressed),
            Box::new(cashu::PointBytesError::NotOnCurve),
            Box::new(cashu::PointHexError::InvalidHex),
            Box::new(cashu::PointHexError::NotCompressed),
            Box::new(cashu::PointHexError::NotOnCurve),
            Box::new(cashu::ScalarBytesError::Length(1)),
            Box::new(cashu::ScalarBytesError::OutOfRange),
            Box::new(cashu::ScalarHexError::InvalidHex),
            Box::new(cashu::ScalarHexError::OutOfRange),
            Box::new(cashu::InvalidUnit),
            Box::new(cashu::DeriveKeyError),
        ];
        for error in errors {
            assert_ne!(error.to_string(), "");
        }
        assert!(cashu::PointHexError::InvalidHex.to_string().contains("66"));
        assert!(cashu::ScalarHexError::InvalidHex.to_string().contains("64"));
    }
}
