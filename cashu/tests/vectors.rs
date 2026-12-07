#[cfg(test)]
mod vectors {
    use proptest::prelude::Strategy as _;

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
    fn nut00_hash_to_curve_vectors() {
        let vectors = [
            (
                "0000000000000000000000000000000000000000000000000000000000000000",
                "024cce997d3b518f739663b757deaec95bcd9473c30a14ac2fd04023a739d1a725",
            ),
            (
                "0000000000000000000000000000000000000000000000000000000000000001",
                "022e7158e11c9506f1aa4248bf531298daa7febd6194f003edcd9b93ade6253acf",
            ),
            (
                "0000000000000000000000000000000000000000000000000000000000000002",
                "026cdbe15362df59cd1dd3c9c11de8aedac2106eca69236ecd9fbe117af897be4f",
            ),
        ];
        for (message_hex, expected_point) in vectors {
            let message = decode_hex(message_hex);
            let point = cashu::hash_to_curve(&message).unwrap();
            assert_eq!(point.to_hex(), expected_point);
            assert_eq!(point.to_string(), expected_point);
        }
    }

    #[test]
    fn nut00_blinded_message_vectors() {
        let vectors = [
            (
                "d341ee4871f1f889041e63cf0d3823c713eea6aff01e80f1719f08f9e5be98f6",
                "99fce58439fc37412ab3468b73db0569322588f62fb3a49182d67e23d877824a",
                "033b1a9737a40cc3fd9b6af4b723632b76a67a36782596304612a6c2bfb5197e6d",
            ),
            (
                "f1aaf16c2239746f369572c0784d9dd3d032d952c2d992175873fb58fae31a60",
                "f78476ea7cc9ade20f9e05e58a804cf19533f03ea805ece5fee88c8e2874ba50",
                "029bdf2d716ee366eddf599ba252786c1033f47e230248a4612a5670ab931f1763",
            ),
        ];
        for (secret_hex, blinding_hex, expected_blinded) in vectors {
            let secret = decode_hex(secret_hex);
            let blinding_factor = cashu::Scalar::from_hex(blinding_hex).unwrap();
            let blinded = cashu::blind(&secret, &blinding_factor).unwrap();
            assert_eq!(blinded.to_hex(), expected_blinded);
        }
    }

    #[test]
    fn nut00_blinded_signature_vectors() {
        let vectors = [
            (
                "0000000000000000000000000000000000000000000000000000000000000001",
                "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
                "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
            ),
            (
                "7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f",
                "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
                "0398bc70ce8184d27ba89834d19f5199c84443c31131e48d3c1214db24247d005d",
            ),
        ];
        for (key_hex, blinded_hex, expected_signature) in vectors {
            let secret_key = cashu::SecretKey::from_bytes(&decode_hex(key_hex)).unwrap();
            let blinded_message = cashu::Point::from_hex(blinded_hex).unwrap();
            let signature = cashu::sign(&secret_key, &blinded_message);
            assert_eq!(signature.to_hex(), expected_signature);
        }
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
    fn nut12_hash_e_vector() {
        let one = cashu::Point::from_hex(
            "020000000000000000000000000000000000000000000000000000000000000001",
        )
        .unwrap();
        let c_blinded = cashu::Point::from_hex(
            "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
        )
        .unwrap();
        let digest = cashu::hash_e(cashu::HashEPoints {
            r1: &one,
            r2: &one,
            mint_public_key: &one,
            blinded_signature: &c_blinded,
        });
        assert_eq!(
            digest.as_slice(),
            decode_hex("a4dc034b74338c28c6bc3ea49731f2a24440fc7c4affc08b31a93fc9fbe6401e")
                .as_slice()
        );
    }

    #[test]
    fn nut12_deterministic_nonce_vector() {
        let secret_key = cashu::SecretKey::from_bytes(&decode_hex(
            "0000000000000000000000000000000000000000000000000000000000000002",
        ))
        .unwrap();
        let expected_public_key =
            "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5";
        assert_eq!(secret_key.public_key().to_hex(), expected_public_key);

        let blinded_message = cashu::Point::from_hex(
            "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
        )
        .unwrap();
        let expected_blinded_signature =
            "0244eccfc7a348274458bb38044c7f3c389b3c2086c7ec18b5812d2877ab937787";

        let signed = cashu::sign_with_dleq(&secret_key, &blinded_message).unwrap();
        let blinded_signature = signed.blinded_signature;
        let dleq = signed.dleq;
        assert_eq!(blinded_signature, cashu::sign(&secret_key, &blinded_message));
        assert_eq!(blinded_signature.to_hex(), expected_blinded_signature);
        assert_eq!(
            dleq.e.to_hex(),
            "2a16ffee280aff3c429045607f9b8e0bf8b35910c44c1b20b9dfaf01b263d7b3"
        );
        assert_eq!(
            dleq.s.to_hex(),
            "9df27731238334718d120d4f74611a7c668233f988e687ac3fb188f0a34a2dab"
        );
        let mint_public_key = secret_key.public_key();
        assert_eq!(
            cashu::verify_dleq_blind_signature(
                cashu::BlindSignature {
                    mint_public_key: &mint_public_key,
                    blinded_message: &blinded_message,
                    blinded_signature: &blinded_signature,
                },
                &dleq,
            ),
            Ok(())
        );
    }

    #[test]
    fn nut12_verify_blind_signature_and_proof_vectors() {
        let mint_public_key = cashu::Point::from_hex(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        let blinded_message = cashu::Point::from_hex(
            "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
        )
        .unwrap();
        let blinded_signature = cashu::Point::from_hex(
            "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
        )
        .unwrap();
        let dleq = cashu::DleqProof {
            e: "9818e061ee51d5c8edc3342369a554998ff7b4381c8652d724cdf46429be73d9".parse().unwrap(),
            s: "9818e061ee51d5c8edc3342369a554998ff7b4381c8652d724cdf46429be73da".parse().unwrap(),
        };
        let statement = cashu::BlindSignature {
            mint_public_key: &mint_public_key,
            blinded_message: &blinded_message,
            blinded_signature: &blinded_signature,
        };
        assert_eq!(cashu::verify_dleq_blind_signature(statement, &dleq), Ok(()));

        let identity_dleq = cashu::DleqProof { e: dleq.s, s: dleq.s };
        assert_eq!(
            cashu::verify_dleq_blind_signature(statement, &identity_dleq),
            Err(cashu::InvalidBlindSignatureDleq::Identity)
        );

        let one: cashu::Scalar =
            "0000000000000000000000000000000000000000000000000000000000000001".parse().unwrap();
        let mismatch_dleq = cashu::DleqProof { e: one, s: dleq.s };
        assert_eq!(
            cashu::verify_dleq_blind_signature(statement, &mismatch_dleq),
            Err(cashu::InvalidBlindSignatureDleq::Mismatch)
        );

        let secret = b"daf4dd00a2b68a0858a80450f52c8a7d2ccf87d375e43e216e0c571f089f63e9";
        let signature = cashu::Point::from_hex(
            "024369d2d22a80ecf78f3937da9d5f30c1b9f74f0c32684d583cca0fa6a61cdcfc",
        )
        .unwrap();
        let blinding_factor: cashu::Scalar =
            "a6d13fcd7a18442e6076f5e1e7c887ad5de40a019824bdfa9fe740d302e8d861".parse().unwrap();
        let proof_dleq = cashu::DleqProof {
            e: "b31e58ac6527f34975ffab13e70a48b6d2b0d35abc4b03f0151f09ee1a9763d4".parse().unwrap(),
            s: "8fbae004c59e754d71df67e392b6ae4e29293113ddc2ec86592a0431d16306d8".parse().unwrap(),
        };
        assert_eq!(
            cashu::verify_dleq_proof(
                &mint_public_key,
                secret,
                &signature,
                &blinding_factor,
                &proof_dleq,
            ),
            Ok(())
        );
        assert_eq!(
            cashu::verify_dleq_proof(
                &mint_public_key,
                b"wrong secret",
                &signature,
                &blinding_factor,
                &proof_dleq,
            ),
            Err(cashu::InvalidDleq::Mismatch)
        );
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
            Box::new(cashu::HashToCurveError),
            Box::new(cashu::BlindError::HashToCurve(cashu::HashToCurveError)),
            Box::new(cashu::BlindError::Identity),
            Box::new(cashu::UnblindError),
            Box::new(cashu::InvalidSignature),
            Box::new(cashu::VerifyError::HashToCurve(cashu::HashToCurveError)),
            Box::new(cashu::VerifyError::InvalidSignature),
            Box::new(cashu::DleqError::NonceExhausted),
            Box::new(cashu::DleqError::DegenerateChallenge),
            Box::new(cashu::DleqError::DegenerateResponse),
            Box::new(cashu::InvalidBlindSignatureDleq::Identity),
            Box::new(cashu::InvalidBlindSignatureDleq::Mismatch),
            Box::new(cashu::InvalidDleq::HashToCurve(cashu::HashToCurveError)),
            Box::new(cashu::InvalidDleq::Identity),
            Box::new(cashu::InvalidDleq::Mismatch),
        ];
        for error in errors {
            assert_ne!(error.to_string(), "");
        }
        assert!(cashu::PointHexError::InvalidHex.to_string().contains("66"));
        assert!(cashu::ScalarHexError::InvalidHex.to_string().contains("64"));
    }

    fn valid_scalar() -> impl proptest::prelude::Strategy<Value = cashu::Scalar> {
        proptest::prelude::any::<[u8; cashu::SCALAR_BYTES]>().prop_map(|mut bytes| {
            bytes[0] &= 0x7f;
            bytes[cashu::SCALAR_BYTES - 1] |= 0x01;
            cashu::Scalar::from_bytes(&bytes).unwrap()
        })
    }

    proptest::proptest! {
        #[test]
        fn bdhke_and_dleq_roundtrip(
            secret in proptest::collection::vec(proptest::prelude::any::<u8>(), 1..128),
            blinding_factor in valid_scalar(),
            derivation_index in 0_u32..16_u32,
            amount_shift in 0_u32..63_u32,
        ) {
            let seed = cashu::testing::seed();
            let sat = unit("sat");
            let denomination = amount(1_u64 << amount_shift);
            let secret_key = seed.derive_secret_key(sat, derivation_index, denomination).unwrap();
            let other_key =
                seed.derive_secret_key(sat, derivation_index + 1, denomination).unwrap();
            let mint_public_key = secret_key.public_key();

            let blinded = cashu::blind(&secret, &blinding_factor).unwrap();
            let signed = cashu::sign_with_dleq(&secret_key, &blinded).unwrap();
            let blinded_signature = signed.blinded_signature;
            let dleq = signed.dleq;
            proptest::prop_assert_eq!(blinded_signature, cashu::sign(&secret_key, &blinded));
            proptest::prop_assert_eq!(
                cashu::verify_dleq_blind_signature(
                    cashu::BlindSignature {
                        mint_public_key: &mint_public_key,
                        blinded_message: &blinded,
                        blinded_signature: &blinded_signature,
                    },
                    &dleq,
                ),
                Ok(())
            );

            let signature =
                cashu::unblind(&blinded_signature, &blinding_factor, &mint_public_key).unwrap();
            let hashed_secret = cashu::hash_to_curve(&secret).unwrap();
            proptest::prop_assert_eq!(
                cashu::verify_point(
                    &secret_key,
                    cashu::PointSignature { hashed_secret: &hashed_secret, signature: &signature },
                ),
                Ok(())
            );
            proptest::prop_assert_eq!(
                cashu::verify_point(
                    &other_key,
                    cashu::PointSignature { hashed_secret: &hashed_secret, signature: &signature },
                ),
                Err(cashu::InvalidSignature)
            );
            proptest::prop_assert_eq!(cashu::verify(&secret_key, &secret, &signature), Ok(()));
            proptest::prop_assert_eq!(
                cashu::verify(&other_key, &secret, &signature),
                Err(cashu::VerifyError::InvalidSignature)
            );
            proptest::prop_assert_eq!(
                cashu::verify_dleq_proof(
                    &mint_public_key,
                    &secret,
                    &signature,
                    &blinding_factor,
                    &dleq,
                ),
                Ok(())
            );
        }
    }
}
