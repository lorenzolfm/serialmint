//! The indexes as a feature sees them, on the testing key and on keys read from base64.

use blind_index::{
    Indexes, Key, KeyCheckBlindIndex, KeyError, SampleSecretLowerBlindIndex, Tag, testing,
};

/// The testing key, 64 bytes of `0x42`, in base64, as `BLIND_INDEX_KEY` would hold it.
const TESTING_KEY: &str =
    "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQg==";

/// The tag of `são paulo` under the testing key, written out, so that a change to how a value is
/// hashed or normalized fails here, as every tag stored before it would no longer be found. What
/// OpenSSL's HMAC-SHA256 makes of the same, and not only what this code made:
///
/// ```text
/// printf '%s' 'são paulo' \
///   | openssl dgst -sha256 -mac HMAC -macopt hexkey:"$(printf '42%.0s' $(seq 64))"
/// ```
const KNOWN: [u8; 32] = [
    0xfc, 0xd9, 0xd2, 0xe1, 0x5d, 0xb1, 0xd4, 0xb7, 0xbf, 0xe9, 0x84, 0x48, 0x34, 0xad, 0x29, 0xb5,
    0x53, 0x7c, 0xf5, 0x09, 0xb2, 0xde, 0xf8, 0x56, 0x8a, 0x86, 0x67, 0xb8, 0x0e, 0xca, 0xcf, 0x26,
];

fn tag(indexes: &Indexes, secret: &str) -> [u8; 32] {
    *SampleSecretLowerBlindIndex::generate(indexes, secret).as_bytes()
}

#[test]
fn a_known_value_gives_a_known_tag_in_any_case() {
    let indexes = testing::indexes();

    for spelling in ["são paulo", "São Paulo", "SÃO PAULO", "sÃo pAULO"] {
        assert_eq!(tag(&indexes, spelling), KNOWN, "{spelling}");
    }
}

/// The tag that `key_checks` holds, under the testing key, written out, as what Python's `hmac`
/// makes of the same: a change to how it is made would fail every boot on a database that holds
/// one, as if `BLIND_INDEX_KEY` had changed. Under another key, it is another tag, which is what
/// tells.
#[test]
fn the_key_check_is_a_known_tag_under_its_key_alone() {
    const CHECK: [u8; 32] = [
        0xd3, 0x49, 0x98, 0x97, 0x69, 0x02, 0xe1, 0x0c, 0x79, 0x4f, 0xee, 0x34, 0x6f, 0xbc, 0x5c,
        0xa5, 0xfd, 0xdb, 0x82, 0x78, 0x00, 0x59, 0xd6, 0x50, 0x3a, 0x4a, 0xdf, 0xe6, 0xbd, 0xb2,
        0xd3, 0x09,
    ];
    assert_eq!(*KeyCheckBlindIndex::generate(&testing::indexes()).as_bytes(), CHECK);

    let other: Key = TESTING_KEY.replace('Q', "R").parse().unwrap();
    assert_ne!(*KeyCheckBlindIndex::generate(&Indexes::new(&other)).as_bytes(), CHECK);
}

/// The Unicode version of the lowercase that every stored tag was made with, which is the
/// toolchain's. A newer one can lowercase a character that this one leaves as it is, and the tag of
/// each secret that holds one changes: that sample is found by no secret, its reads fail, and the
/// unique index no longer refuses a second one. [`KNOWN`] can't tell, as `são paulo` lowercases
/// the same in every version. So a toolchain whose version differs fails here, and the tags are
/// computed again before it serves, as `blind_index`'s doc says, and then this is moved on.
#[test]
fn tags_are_lowercased_with_the_unicode_version_they_were_made_with() {
    assert_eq!(char::UNICODE_VERSION, (18, 0, 0));
}

/// Only case is normalized: a space, another letter, and an `ã` decomposed into an `a` and its
/// tilde each give a tag of their own, as does the same value under another key.
#[test]
fn another_value_or_another_key_gives_another_tag() {
    let indexes = testing::indexes();
    for other in ["são paulo ", " são paulo", "sao paulo", "sa\u{303}o paulo", "são paulo, 1"] {
        assert_ne!(tag(&indexes, other), KNOWN, "{other:?}");
    }

    let other: Key = TESTING_KEY.replace('Q', "R").parse().unwrap();
    assert_ne!(tag(&Indexes::new(&other), "são paulo"), KNOWN);
}

/// The testing key, written in base64, is read back to the same indexes.
#[test]
fn a_key_is_read_from_base64() {
    let read: Key = TESTING_KEY.parse().unwrap();
    assert_eq!(tag(&Indexes::new(&read), "são paulo"), KNOWN);
}

/// Each error names what is wrong and holds nothing of the text.
#[test]
fn a_key_that_isnt_base64_of_64_bytes_is_refused() {
    let refused = |text: &str| text.parse::<Key>().err();

    let unpadded = TESTING_KEY.trim_end_matches('=');
    let url_safe = format!("-_{}", &TESTING_KEY[2..]);
    for text in ["hunter2", unpadded, &url_safe, &format!(" {TESTING_KEY}")] {
        assert_eq!(refused(text), Some(KeyError::NotBase64), "{text}");
    }
    let short = format!("{}hunter2", "A".repeat(77));
    let long = format!("{}hunter2A", "A".repeat(84));
    for (text, bytes) in [("", 0), (short.as_str(), 63), (&long, 69), ("QkJC", 3)] {
        assert_eq!(refused(text), Some(KeyError::Length(bytes)), "{text}");
    }

    let not_base64 = KeyError::NotBase64.to_string();
    assert_eq!(not_base64, "not base64 of the standard alphabet, padded");
    assert_eq!(KeyError::Length(63).to_string(), "63 bytes, where a key is 64");
}
