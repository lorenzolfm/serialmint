#[cfg(test)]
mod vectors {
    use proptest::prelude::Strategy as _;

    fn decode_hex(text: &str) -> Vec<u8> {
        let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
        assert_eq!(remainder, [0_u8; 0]);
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

    fn small_keyset_map() -> std::collections::BTreeMap<std::num::NonZeroU64, cashu::Point> {
        let entries = [
            (1_u64, "03a40f20667ed53513075dc51e715ff2046cad64eb68960632269ba7f0210e38bc"),
            (2, "03fd4ce5a16b65576145949e6f99f445f8249fee17c606b688b504a849cdc452de"),
            (4, "02648eccfa4c026960966276fa5a4cae46ce0fd432211a4f449bf84f13aa5f8303"),
            (8, "02fdfd6796bfeac490cbee12f778f867f0a2c68f6508d17c649759ea0dc3547528"),
        ];
        entries
            .into_iter()
            .map(|(value, hex)| (amount(value), cashu::Point::from_hex(hex).unwrap()))
            .collect()
    }

    fn small_keyset() -> cashu::KeysetKeys {
        cashu::KeysetKeys::new(small_keyset_map()).unwrap()
    }

    fn full_keyset_map() -> std::collections::BTreeMap<std::num::NonZeroU64, cashu::Point> {
        let entries = [
            (1_u64, "03ba786a2c0745f8c30e490288acd7a72dd53d65afd292ddefa326a4a3fa14c566"),
            (2, "03361cd8bd1329fea797a6add1cf1990ffcf2270ceb9fc81eeee0e8e9c1bd0cdf5"),
            (4, "036e378bcf78738ddf68859293c69778035740e41138ab183c94f8fee7572214c7"),
            (8, "03909d73beaf28edfb283dbeb8da321afd40651e8902fcf5454ecc7d69788626c0"),
            (16, "028a36f0e6638ea7466665fe174d958212723019ec08f9ce6898d897f88e68aa5d"),
            (32, "03a97a40e146adee2687ac60c2ba2586a90f970de92a9d0e6cae5a4b9965f54612"),
            (64, "03ce86f0c197aab181ddba0cfc5c5576e11dfd5164d9f3d4a3fc3ffbbf2e069664"),
            (128, "0284f2c06d938a6f78794814c687560a0aabab19fe5e6f30ede38e113b132a3cb9"),
            (256, "03b99f475b68e5b4c0ba809cdecaae64eade2d9787aa123206f91cd61f76c01459"),
            (512, "03d4db82ea19a44d35274de51f78af0a710925fe7d9e03620b84e3e9976e3ac2eb"),
            (1024, "031fbd4ba801870871d46cf62228a1b748905ebc07d3b210daf48de229e683f2dc"),
            (2048, "0276cedb9a3b160db6a158ad4e468d2437f021293204b3cd4bf6247970d8aff54b"),
            (4096, "02fc6b89b403ee9eb8a7ed457cd3973638080d6e04ca8af7307c965c166b555ea2"),
            (8192, "0320265583e916d3a305f0d2687fcf2cd4e3cd03a16ea8261fda309c3ec5721e21"),
            (16384, "036e41de58fdff3cb1d8d713f48c63bc61fa3b3e1631495a444d178363c0d2ed50"),
            (32768, "0365438f613f19696264300b069d1dad93f0c60a37536b72a8ab7c7366a5ee6c04"),
            (65536, "02408426cfb6fc86341bac79624ba8708a4376b2d92debdf4134813f866eb57a8d"),
            (131072, "031063e9f11c94dc778c473e968966eac0e70b7145213fbaff5f7a007e71c65f41"),
            (262144, "02f2a3e808f9cd168ec71b7f328258d0c1dda250659c1aced14c7f5cf05aab4328"),
            (524288, "038ac10de9f1ff9395903bb73077e94dbf91e9ef98fd77d9a2debc5f74c575bc86"),
            (1048576, "0203eaee4db749b0fc7c49870d082024b2c31d889f9bc3b32473d4f1dfa3625788"),
            (2097152, "033cdb9d36e1e82ae652b7b6a08e0204569ec7ff9ebf85d80a02786dc7fe00b04c"),
            (4194304, "02c8b73f4e3a470ae05e5f2fe39984d41e9f6ae7be9f3b09c9ac31292e403ac512"),
            (8388608, "025bbe0cfce8a1f4fbd7f3a0d4a09cb6badd73ef61829dc827aa8a98c270bc25b0"),
            (16777216, "037eec3d1651a30a90182d9287a5c51386fe35d4a96839cf7969c6e2a03db1fc21"),
            (33554432, "03280576b81a04e6abd7197f305506476f5751356b7643988495ca5c3e14e5c262"),
            (67108864, "03268bfb05be1dbb33ab6e7e00e438373ca2c9b9abc018fdb452d0e1a0935e10d3"),
            (134217728, "02573b68784ceba9617bbcc7c9487836d296aa7c628c3199173a841e7a19798020"),
            (268435456, "0234076b6e70f7fbf755d2227ecc8d8169d662518ee3a1401f729e2a12ccb2b276"),
            (536870912, "03015bd88961e2a466a2163bd4248d1d2b42c7c58a157e594785e7eb34d880efc9"),
            (1073741824, "02c9b076d08f9020ebee49ac8ba2610b404d4e553a4f800150ceb539e9421aaeee"),
            (2147483648, "034d592f4c366afddc919a509600af81b489a03caf4f7517c2b3f4f2b558f9a41a"),
            (4294967296, "037c09ecb66da082981e4cbdb1ac65c0eb631fc75d85bed13efb2c6364148879b5"),
            (8589934592, "02b4ebb0dda3b9ad83b39e2e31024b777cc0ac205a96b9a6cfab3edea2912ed1b3"),
            (17179869184, "026cc4dacdced45e63f6e4f62edbc5779ccd802e7fabb82d5123db879b636176e9"),
            (34359738368, "02b2cee01b7d8e90180254459b8f09bbea9aad34c3a2fd98c85517ecfc9805af75"),
            (68719476736, "037a0c0d564540fc574b8bfa0253cca987b75466e44b295ed59f6f8bd41aace754"),
            (137438953472, "021df6585cae9b9ca431318a713fd73dbb76b3ef5667957e8633bca8aaa7214fb6"),
            (274877906944, "02b8f53dde126f8c85fa5bb6061c0be5aca90984ce9b902966941caf963648d53a"),
            (549755813888, "029cc8af2840d59f1d8761779b2496623c82c64be8e15f9ab577c657c6dd453785"),
            (1099511627776, "03e446fdb84fad492ff3a25fc1046fb9a93a5b262ebcd0151caa442ea28959a38a"),
            (2199023255552, "02d6b25bd4ab599dd0818c55f75702fde603c93f259222001246569018842d3258"),
            (4398046511104, "03397b522bb4e156ec3952d3f048e5a986c20a00718e5e52cd5718466bf494156a"),
            (8796093022208, "02d1fb9e78262b5d7d74028073075b80bb5ab281edcfc3191061962c1346340f1e"),
            (17592186044416, "030d3f2ad7a4ca115712ff7f140434f802b19a4c9b2dd1c76f3e8e80c05c6a9310"),
            (35184372088832, "03e325b691f292e1dfb151c3fb7cad440b225795583c32e24e10635a80e4221c06"),
            (70368744177664, "03bee8f64d88de3dee21d61f89efa32933da51152ddbd67466bef815e9f93f8fd1"),
            (140737488355328, "0327244c9019a4892e1f04ba3bf95fe43b327479e2d57c25979446cc508cd379ed"),
            (281474976710656, "02fb58522cd662f2f8b042f8161caae6e45de98283f74d4e99f19b0ea85e08a56d"),
            (562949953421312, "02adde4b466a9d7e59386b6a701a39717c53f30c4810613c1b55e6b6da43b7bc9a"),
            (
                1125899906842624,
                "038eeda11f78ce05c774f30e393cda075192b890d68590813ff46362548528dca9",
            ),
            (
                2251799813685248,
                "02ec13e0058b196db80f7079d329333b330dc30c000dbdd7397cbbc5a37a664c4f",
            ),
            (
                4503599627370496,
                "02d2d162db63675bd04f7d56df04508840f41e2ad87312a3c93041b494efe80a73",
            ),
            (
                9007199254740992,
                "0356969d6aef2bb40121dbd07c68b6102339f4ea8e674a9008bb69506795998f49",
            ),
            (
                18014398509481984,
                "02f4e667567ebb9f4e6e180a4113bb071c48855f657766bb5e9c776a880335d1d6",
            ),
            (
                36028797018963968,
                "0385b4fe35e41703d7a657d957c67bb536629de57b7e6ee6fe2130728ef0fc90b0",
            ),
            (
                72057594037927936,
                "02b2bc1968a6fddbcc78fb9903940524824b5f5bed329c6ad48a19b56068c144fd",
            ),
            (
                144115188075855872,
                "02e0dbb24f1d288a693e8a49bc14264d1276be16972131520cf9e055ae92fba19a",
            ),
            (
                288230376151711744,
                "03efe75c106f931a525dc2d653ebedddc413a2c7d8cb9da410893ae7d2fa7d19cc",
            ),
            (
                576460752303423488,
                "02c7ec2bd9508a7fc03f73c7565dc600b30fd86f3d305f8f139c45c404a52d958a",
            ),
            (
                1152921504606846976,
                "035a6679c6b25e68ff4e29d1c7ef87f21e0a8fc574f6a08c1aa45ff352c1d59f06",
            ),
            (
                2305843009213693952,
                "033cdc225962c052d485f7cfbf55a5b2367d200fe1fe4373a347deb4cc99e9a099",
            ),
            (
                4611686018427387904,
                "024a4b806cf413d14b294719090a9da36ba75209c7657135ad09bc65328fba9e6f",
            ),
            (
                9223372036854775808,
                "0377a6fe114e291a8d8e991627c38001c8305b23b9e98b1c7b1893f5cd0dda6cad",
            ),
        ];
        entries
            .into_iter()
            .map(|(value, hex)| (amount(value), cashu::Point::from_hex(hex).unwrap()))
            .collect()
    }

    fn full_keyset() -> cashu::KeysetKeys {
        cashu::KeysetKeys::new(full_keyset_map()).unwrap()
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

        let x_out_of_field = "02ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert_eq!(cashu::Point::from_hex(x_out_of_field), Err(cashu::PointHexError::NotOnCurve));

        assert_eq!(
            cashu::Point::from_compressed_bytes(&[0x02_u8; cashu::POINT_COMPRESSED_BYTES - 1]),
            Err(cashu::PointBytesError::NotCompressed)
        );
        assert_eq!(
            cashu::Point::from_compressed_bytes(&[0x02_u8; cashu::POINT_COMPRESSED_BYTES + 1]),
            Err(cashu::PointBytesError::NotCompressed)
        );
        for invalid_prefix in [0x00_u8, 0x01, 0x05] {
            let mut bytes = [0_u8; cashu::POINT_COMPRESSED_BYTES];
            bytes[0] = invalid_prefix;
            bytes[cashu::POINT_COMPRESSED_BYTES - 1] = 1;
            assert_eq!(
                cashu::Point::from_compressed_bytes(&bytes),
                Err(cashu::PointBytesError::NotCompressed)
            );
        }

        let even_valid = "02648eccfa4c026960966276fa5a4cae46ce0fd432211a4f449bf84f13aa5f8303";
        let even_bytes = decode_hex(even_valid);
        let parsed_even = cashu::Point::from_compressed_bytes(&even_bytes).unwrap();
        assert_eq!(parsed_even.to_compressed_bytes().as_slice(), even_bytes.as_slice());

        let uppercase_valid = "03A40F20667ED53513075DC51E715FF2046CAD64EB68960632269BA7F0210E38BC";
        let parsed: cashu::Point = uppercase_valid.parse().unwrap();
        assert_eq!(parsed.to_hex(), uppercase_valid.to_ascii_lowercase());
        assert_eq!(parsed.to_compressed_bytes().as_slice(), decode_hex(uppercase_valid).as_slice());
    }

    #[test]
    fn nut02_keyset_id_v1_parses_and_displays() {
        let small_id: cashu::KeysetId = "00456a94ab4e1c46".parse().unwrap();
        assert_eq!(small_id.version(), cashu::KeysetIdVersion::V1);
        assert_eq!(small_id.to_hex(), "00456a94ab4e1c46");
        assert_eq!(small_id.to_string(), "00456a94ab4e1c46");
        assert_eq!(small_id.as_bytes().len(), cashu::KEYSET_ID_V1_BYTES);
        assert_eq!(cashu::KeysetId::from_bytes(small_id.as_bytes()), Ok(small_id));
    }

    #[test]
    fn nut02_keyset_id_v2_vectors() {
        let sat = unit("sat");
        let expiry = std::num::NonZeroU64::new(2_059_210_353);
        let vector_1 = cashu::KeysetId::derive_v2(&small_keyset(), sat, 100, expiry);
        assert_eq!(vector_1.version(), cashu::KeysetIdVersion::V2);
        assert_eq!(
            vector_1.to_hex(),
            "015ba18a8adcd02e715a58358eb618da4a4b3791151a4bee5e968bb88406ccf76a"
        );
        assert_eq!(vector_1.as_bytes().len(), cashu::KEYSET_ID_V2_BYTES);
        assert_eq!(
            "015ba18a8adcd02e715a58358eb618da4a4b3791151a4bee5e968bb88406ccf76a"
                .parse::<cashu::KeysetId>()
                .unwrap(),
            vector_1
        );

        let vector_2 = cashu::KeysetId::derive_v2(&full_keyset(), sat, 0, expiry);
        assert_eq!(
            vector_2.to_hex(),
            "01ab6aa4ff30390da34986d84be5274b48ad7a74265d791095bfc39f4098d9764f"
        );

        let vector_3 = cashu::KeysetId::derive_v2(&full_keyset(), sat, 0, None);
        assert_eq!(
            vector_3.to_hex(),
            "012fbb01a4e200c76df911eeba3b8fe1831202914b24664f4bccbd25852a6708f8"
        );
    }

    #[test]
    fn nut02_keyset_id_rejects_invalid_inputs() {
        let empty = std::collections::BTreeMap::new();
        assert_eq!(cashu::KeysetKeys::new(empty), Err(cashu::KeysetKeysError::Empty));

        let mut too_many = full_keyset_map();
        let sample_point = *too_many.values().next().unwrap();
        too_many.insert(amount(3), sample_point);
        assert_eq!(
            cashu::KeysetKeys::new(too_many),
            Err(cashu::KeysetKeysError::TooMany(cashu::KEYSET_KEYS_MAX + 1))
        );

        assert_eq!(
            cashu::KeysetId::from_bytes(&[0x01; cashu::KEYSET_ID_V1_BYTES]),
            Err(cashu::KeysetIdBytesError::InvalidVersion)
        );
        assert_eq!(
            cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V2_BYTES]),
            Err(cashu::KeysetIdBytesError::InvalidVersion)
        );
        assert_eq!(
            cashu::KeysetId::from_bytes(&[0x00; 7]),
            Err(cashu::KeysetIdBytesError::InvalidLength(7))
        );
        assert_eq!(cashu::KeysetId::from_hex("0045"), Err(cashu::KeysetIdHexError::InvalidHex));
        assert_eq!(
            cashu::KeysetId::from_hex("00456a94ab4e1c4z"),
            Err(cashu::KeysetIdHexError::InvalidHex)
        );
        assert_eq!(
            cashu::KeysetId::from_hex("01456a94ab4e1c46"),
            Err(cashu::KeysetIdHexError::InvalidVersion)
        );
        assert_eq!(
            cashu::KeysetId::from_hex(
                "005ba18a8adcd02e715a58358eb618da4a4b3791151a4bee5e968bb88406ccf76a"
            ),
            Err(cashu::KeysetIdHexError::InvalidVersion)
        );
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
        let mint_public_key = secret_key.public_key();
        let keypair = cashu::Keypair::from_secret_key(secret_key);
        assert_eq!(keypair.public_key(), mint_public_key);
        let signed_precomputed =
            cashu::sign_with_dleq_with_keypair(&keypair, &blinded_message).unwrap();
        assert_eq!(signed_precomputed, signed);
        let blinded_signature = signed.blinded_signature;
        let dleq = signed.dleq;
        assert_eq!(blinded_signature, cashu::sign(keypair.secret_key(), &blinded_message));
        assert_eq!(blinded_signature.to_hex(), expected_blinded_signature);
        assert_eq!(
            dleq.e.to_hex(),
            "2a16ffee280aff3c429045607f9b8e0bf8b35910c44c1b20b9dfaf01b263d7b3"
        );
        assert_eq!(
            dleq.s.to_hex(),
            "9df27731238334718d120d4f74611a7c668233f988e687ac3fb188f0a34a2dab"
        );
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
    fn bdhke_verify_point_matches_reference_sign() {
        let one_key = cashu::SecretKey::from_bytes(&decode_hex(
            "0000000000000000000000000000000000000000000000000000000000000001",
        ))
        .unwrap();
        let two_key = cashu::SecretKey::from_bytes(&decode_hex(
            "0000000000000000000000000000000000000000000000000000000000000002",
        ))
        .unwrap();
        let max_key = cashu::SecretKey::from_bytes(&decode_hex(
            "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364140",
        ))
        .unwrap();
        let hashed_secret = cashu::hash_to_curve(b"verify-point-regression").unwrap();
        let other_hashed = cashu::hash_to_curve(b"verify-point-other").unwrap();

        for secret_key in [&one_key, &two_key, &max_key] {
            let signature = cashu::sign(secret_key, &hashed_secret);
            assert_eq!(
                cashu::verify_point(
                    secret_key,
                    cashu::PointSignature { hashed_secret: &hashed_secret, signature: &signature },
                ),
                Ok(()),
            );
            let negated = cashu::sign(&max_key, &signature);
            assert_eq!(
                cashu::verify_point(
                    secret_key,
                    cashu::PointSignature { hashed_secret: &hashed_secret, signature: &negated },
                ),
                Err(cashu::InvalidSignature),
            );
            assert_eq!(
                cashu::verify_point(
                    secret_key,
                    cashu::PointSignature { hashed_secret: &other_hashed, signature: &signature },
                ),
                Err(cashu::InvalidSignature),
            );
        }
        let sig_one = cashu::sign(&one_key, &hashed_secret);
        assert_eq!(
            cashu::verify_point(
                &two_key,
                cashu::PointSignature { hashed_secret: &hashed_secret, signature: &sig_one },
            ),
            Err(cashu::InvalidSignature),
        );
    }

    #[test]
    fn nut12_sign_with_dleq_batch_matches_single_item_vectors() {
        assert_eq!(cashu::sign_with_dleq_batch(&[]), Ok(Vec::new()));

        let vector_key = cashu::SecretKey::from_bytes(&decode_hex(
            "0000000000000000000000000000000000000000000000000000000000000002",
        ))
        .unwrap();
        let vector_keypair = cashu::Keypair::from_secret_key(vector_key);
        let vector_blinded = cashu::Point::from_hex(
            "02a9acc1e48c25eeeb9289b5031cc57da9fe72f3fe2861d264bdc074209b107ba2",
        )
        .unwrap();
        let single_batch =
            cashu::sign_with_dleq_batch(&[(&vector_keypair, vector_blinded)]).unwrap();
        let single_expected =
            cashu::sign_with_dleq_with_keypair(&vector_keypair, &vector_blinded).unwrap();
        assert_eq!(single_batch, vec![single_expected]);

        let seed = cashu::testing::seed();
        let sat = unit("sat");
        let usd = unit("usd");
        let keypairs = [
            vector_keypair,
            cashu::Keypair::from_secret_key(seed.derive_secret_key(sat, 0, amount(1)).unwrap()),
            cashu::Keypair::from_secret_key(seed.derive_secret_key(sat, 1, amount(64)).unwrap()),
            cashu::Keypair::from_secret_key(seed.derive_secret_key(usd, 0, amount(4)).unwrap()),
        ];
        let blinded_points: Vec<cashu::Point> = (0_u8..10_u8)
            .map(|index| {
                let mut bytes = [0_u8; cashu::SCALAR_BYTES];
                bytes[cashu::SCALAR_BYTES - 1] = index + 3;
                let blinding = cashu::Scalar::from_bytes(&bytes).unwrap();
                cashu::blind(format!("vector-batch-{index}").as_bytes(), &blinding).unwrap()
            })
            .collect();
        let batch_items: Vec<(&cashu::Keypair, cashu::Point)> = blinded_points
            .iter()
            .enumerate()
            .map(|(index, point)| (&keypairs[index % keypairs.len()], *point))
            .collect();
        let batch_results = cashu::sign_with_dleq_batch(&batch_items).unwrap();
        assert_eq!(batch_results.len(), batch_items.len());
        for ((keypair, point), actual) in batch_items.iter().zip(batch_results) {
            let expected = cashu::sign_with_dleq_with_keypair(keypair, point).unwrap();
            assert_eq!(actual, expected);
        }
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
    fn nut02_input_fee_and_decomposition() {
        assert_eq!(cashu::input_fee(&[]), Ok(0));
        assert_eq!(cashu::input_fee(&[0, 0, 0]), Ok(0));
        assert_eq!(cashu::input_fee(&[100, 100, 100]), Ok(1));
        assert_eq!(cashu::input_fee(&[100; 10]), Ok(1));
        assert_eq!(cashu::input_fee(&[100; 11]), Ok(2));
        assert_eq!(cashu::input_fee(&[1000]), Ok(1));
        assert_eq!(cashu::input_fee(&[1001]), Ok(2));
        assert_eq!(
            cashu::input_fee(&vec![u32::MAX; cashu::INPUT_FEES_MAX]),
            Ok((u64::from(u32::MAX) * u64::try_from(cashu::INPUT_FEES_MAX).unwrap())
                .div_ceil(cashu::PARTS_PER_THOUSAND))
        );
        assert_eq!(
            cashu::input_fee(&vec![0; cashu::INPUT_FEES_MAX + 1]),
            Err(cashu::TooManyInputs(cashu::INPUT_FEES_MAX + 1))
        );

        assert_eq!(cashu::decompose_power_of_two(0), Vec::<std::num::NonZeroU64>::new());
        assert_eq!(cashu::decompose_power_of_two(1), vec![amount(1)]);
        assert_eq!(
            cashu::decompose_power_of_two(900),
            vec![amount(4), amount(128), amount(256), amount(512)]
        );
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
            Box::new(cashu::KeysetKeysError::Empty),
            Box::new(cashu::KeysetKeysError::TooMany(65)),
            Box::new(cashu::KeysetIdBytesError::InvalidVersion),
            Box::new(cashu::KeysetIdBytesError::InvalidLength(5)),
            Box::new(cashu::KeysetIdHexError::InvalidVersion),
            Box::new(cashu::KeysetIdHexError::InvalidHex),
            Box::new(cashu::TooManyInputs(cashu::INPUT_FEES_MAX + 1)),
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
            let keypair = cashu::Keypair::from_secret_key(secret_key);
            proptest::prop_assert_eq!(keypair.public_key(), mint_public_key);
            let signed_precomputed =
                cashu::sign_with_dleq_with_keypair(&keypair, &blinded).unwrap();
            proptest::prop_assert_eq!(signed_precomputed, signed);
            let blinded_signature = signed.blinded_signature;
            let dleq = signed.dleq;
            proptest::prop_assert_eq!(
                blinded_signature,
                cashu::sign(keypair.secret_key(), &blinded)
            );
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
                    keypair.secret_key(),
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
            proptest::prop_assert_eq!(
                cashu::verify(keypair.secret_key(), &secret, &signature),
                Ok(())
            );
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

        #[test]
        fn decompose_power_of_two_sums_to_amount(amount in proptest::prelude::any::<u64>()) {
            let parts = cashu::decompose_power_of_two(amount);
            let sum: u64 = parts.iter().map(|part| part.get()).sum();
            proptest::prop_assert_eq!(sum, amount);
            for window in parts.windows(2) {
                proptest::prop_assert!(window[0] < window[1]);
            }
            for part in parts {
                proptest::prop_assert!(part.is_power_of_two());
            }
        }
    }
}
