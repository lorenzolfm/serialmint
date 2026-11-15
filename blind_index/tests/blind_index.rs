use blind_index::Tag as _;

const TESTING_KEY: &str =
    "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQg==";

const KNOWN: [u8; 32] = [
    0xfc, 0xd9, 0xd2, 0xe1, 0x5d, 0xb1, 0xd4, 0xb7, 0xbf, 0xe9, 0x84, 0x48, 0x34, 0xad, 0x29, 0xb5,
    0x53, 0x7c, 0xf5, 0x09, 0xb2, 0xde, 0xf8, 0x56, 0x8a, 0x86, 0x67, 0xb8, 0x0e, 0xca, 0xcf, 0x26,
];

fn tag(indexes: &blind_index::Indexes, secret: &str) -> [u8; 32] {
    *blind_index::SampleSecretLowerBlindIndex::generate(indexes, secret).as_bytes()
}

#[test]
fn a_known_value_gives_a_known_tag_in_any_case() {
    let indexes = blind_index::testing::indexes();

    for spelling in ["são paulo", "São Paulo", "SÃO PAULO", "sÃo pAULO"] {
        assert_eq!(tag(&indexes, spelling), KNOWN, "{spelling}");
    }
}

#[test]
fn the_key_check_is_a_known_tag_under_its_key_alone() {
    const CHECK: [u8; 32] = [
        0xd3, 0x49, 0x98, 0x97, 0x69, 0x02, 0xe1, 0x0c, 0x79, 0x4f, 0xee, 0x34, 0x6f, 0xbc, 0x5c,
        0xa5, 0xfd, 0xdb, 0x82, 0x78, 0x00, 0x59, 0xd6, 0x50, 0x3a, 0x4a, 0xdf, 0xe6, 0xbd, 0xb2,
        0xd3, 0x09,
    ];
    assert_eq!(
        *blind_index::KeyCheckBlindIndex::generate(&blind_index::testing::indexes()).as_bytes(),
        CHECK
    );

    let other: blind_index::Key = TESTING_KEY.replace('Q', "R").parse().unwrap();
    assert_ne!(
        *blind_index::KeyCheckBlindIndex::generate(&blind_index::Indexes::new(&other)).as_bytes(),
        CHECK
    );
}

#[test]
fn an_admin_s_email_is_a_known_tag_in_any_case_and_not_a_secret_s() {
    const EMAIL: [u8; 32] = [
        0x7f, 0xe7, 0xb0, 0x83, 0xd7, 0x6b, 0x87, 0x42, 0x4b, 0x15, 0xf4, 0x8d, 0xa1, 0x15, 0x61,
        0x63, 0x6f, 0x34, 0xf8, 0x4a, 0xdd, 0xc2, 0x2b, 0x35, 0x17, 0xdd, 0x69, 0xee, 0xf1, 0xc3,
        0x68, 0x9a,
    ];
    let indexes = blind_index::testing::indexes();
    let email =
        |email: &str| *blind_index::AdminEmailLowerBlindIndex::generate(&indexes, email).as_bytes();

    for spelling in ["admin@example.com", "Admin@Example.com", "ADMIN@EXAMPLE.COM"] {
        assert_eq!(email(spelling), EMAIL, "{spelling}");
    }
    for other in ["admin@example.com ", "admin+1@example.com", "admin@example.org"] {
        assert_ne!(email(other), EMAIL, "{other:?}");
    }
    assert_ne!(email("admin@example.com"), tag(&indexes, "admin@example.com"));
}

#[test]
fn a_recovery_code_is_a_known_tag_of_its_bytes_and_not_an_email_s() {
    const CODE: [u8; 32] = [
        0x8e, 0x28, 0x7f, 0x7f, 0x2c, 0xb4, 0x23, 0x8e, 0x36, 0xc8, 0xd7, 0xaa, 0x16, 0xd3, 0x1e,
        0xb4, 0x9d, 0x01, 0x76, 0x9b, 0xa4, 0x3b, 0x2d, 0x3f, 0x92, 0x68, 0x18, 0x7d, 0x64, 0x45,
        0xd9, 0xeb,
    ];
    let indexes = blind_index::testing::indexes();
    let code = |code: &[u8; blind_index::AdminRecoveryCodeBlindIndex::CODE_BYTES]| {
        *blind_index::AdminRecoveryCodeBlindIndex::generate(&indexes, code).as_bytes()
    };

    assert_eq!(code(b"foobafooba"), CODE);
    for other in [b"foobafoobb", b"FOOBAFOOBA", b"\0foobafoob"] {
        assert_ne!(code(other), CODE, "{other:?}");
    }
    let email = blind_index::AdminEmailLowerBlindIndex::generate(&indexes, "foobafooba");
    assert_ne!(code(b"foobafooba"), *email.as_bytes());
}

#[test]
fn tags_are_lowercased_with_the_unicode_version_they_were_made_with() {
    assert_eq!(char::UNICODE_VERSION, (18, 0, 0));
}

#[test]
fn another_value_or_another_key_gives_another_tag() {
    let indexes = blind_index::testing::indexes();
    for other in ["são paulo ", " são paulo", "sao paulo", "sa\u{303}o paulo", "são paulo, 1"] {
        assert_ne!(tag(&indexes, other), KNOWN, "{other:?}");
    }

    let other: blind_index::Key = TESTING_KEY.replace('Q', "R").parse().unwrap();
    assert_ne!(tag(&blind_index::Indexes::new(&other), "são paulo"), KNOWN);
}

#[test]
fn a_key_is_read_from_base64() {
    let read: blind_index::Key = TESTING_KEY.parse().unwrap();
    assert_eq!(tag(&blind_index::Indexes::new(&read), "são paulo"), KNOWN);
}

#[test]
fn a_key_that_isnt_base64_of_64_bytes_is_refused() {
    let refused = |text: &str| text.parse::<blind_index::Key>().err();

    let unpadded = TESTING_KEY.trim_end_matches('=');
    let url_safe = format!("-_{}", &TESTING_KEY[2..]);
    for text in ["hunter2", unpadded, &url_safe, &format!(" {TESTING_KEY}")] {
        assert_eq!(refused(text), Some(blind_index::KeyError::NotBase64), "{text}");
    }
    let short = format!("{}hunter2", "A".repeat(77));
    let long = format!("{}hunter2A", "A".repeat(84));
    for (text, bytes) in [("", 0), (short.as_str(), 63), (&long, 69), ("QkJC", 3)] {
        assert_eq!(refused(text), Some(blind_index::KeyError::Length(bytes)), "{text}");
    }

    let not_base64 = blind_index::KeyError::NotBase64.to_string();
    assert_eq!(not_base64, "not base64 of the standard alphabet, padded");
    assert_eq!(blind_index::KeyError::Length(63).to_string(), "63 bytes, where a key is 64");
}
