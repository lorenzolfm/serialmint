//! The cipher as a feature sees it, through `Seal` and `Open`, on the testing keys.

use seal::{
    Cipher, Ciphertext, Class, Key, KeyError, KeyId, Keys, OVERHEAD_BYTES, Open, OpenError,
    Regular, SameKeys, Seal, SealError, Sensitive, testing,
};

/// `$test::<C>()` for each class, as a class is a type and no loop runs over types. Each that
/// [`each_class_is_a_type_of_its_id`] holds to [`KeyId::ALL`], so that a class added fails there
/// until it is here.
macro_rules! for_each_class {
    ($test:ident) => {
        $test::<Sensitive>();
        $test::<Regular>();
    };
}

/// `plaintext` sealed as `Sensitive`, as bytes that a test changes.
fn sensitive(cipher: &impl Seal, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
    let sealed: Ciphertext<Sensitive> = cipher.seal(plaintext)?;
    Ok(sealed.into_bytes())
}

/// The classes that [`for_each_class`] runs, as their ids.
const CLASSES: [KeyId; 2] = [Sensitive::ID, Regular::ID];

#[test]
fn each_class_is_a_type_of_its_id() {
    assert_eq!(CLASSES, KeyId::ALL);
    assert_eq!((Sensitive::ID, Regular::ID), (KeyId::Sensitive, KeyId::Regular));
}

/// Each class's id, written as two bytes. Each class by name, and no wildcard, so that a class
/// added fails to compile here until its bytes are pinned. The bytes are never worked out from
/// the code, as a test that read them back through it would pass on a discriminant that moved,
/// and a moved one orphans every row sealed under it.
fn pinned(id: KeyId) -> [u8; 2] {
    match id {
        KeyId::Sensitive => [0x00, 0x01],
        KeyId::Regular => [0x00, 0x02],
    }
}

#[test]
fn each_key_id_is_two_pinned_bytes_at_the_start_of_its_ciphertexts() {
    fn pinned_at_the_start<C: Class>() {
        let sealed: Ciphertext<C> = testing::cipher().seal(b"a value").unwrap();
        assert_eq!(sealed.as_bytes()[..2], pinned(C::ID), "{:?}", C::ID);
        assert_eq!(sealed.as_bytes().len(), OVERHEAD_BYTES + b"a value".len());
    }

    assert_eq!(KeyId::ALL, [KeyId::Sensitive, KeyId::Regular]);
    for id in KeyId::ALL {
        assert_eq!(id.to_bytes(), pinned(id), "{id:?}");
    }
    for_each_class!(pinned_at_the_start);
    assert_eq!(OVERHEAD_BYTES, 30);
}

/// Each seal draws a nonce of its own, so one value never seals to the same bytes twice, and each
/// opens to it.
#[test]
fn two_seals_of_one_value_differ_and_both_open_to_it() {
    fn differ_and_open<C: Class>() {
        let cipher = testing::cipher();
        let first: Ciphertext<C> = cipher.seal(b"123.456.789-09").unwrap();
        let second: Ciphertext<C> = cipher.seal(b"123.456.789-09").unwrap();

        assert_ne!(first, second, "{:?}", C::ID);
        assert_ne!(first.as_bytes()[2..14], second.as_bytes()[2..14], "{:?}: the nonce", C::ID);
        for sealed in [first, second] {
            let (bytes, text): (Vec<u8>, String) = cipher.open(&(&sealed, &sealed)).unwrap();
            assert_eq!((&*bytes, &*text), (&b"123.456.789-09"[..], "123.456.789-09"));
            let raw: Vec<u8> = cipher.open::<C, _, _>(sealed.as_bytes()).unwrap();
            assert_eq!(raw, bytes);
        }
    }

    for_each_class!(differ_and_open);
}

/// What the written-out impls of a ciphertext say: a clone is equal to it, and its `Debug` names
/// its class beside its bytes, which are sealed and so print nothing of the value.
#[test]
fn a_ciphertext_is_equal_to_its_clone_and_debugs_as_its_class_and_bytes() {
    let sealed: Ciphertext<Sensitive> = testing::cipher().seal(b"a value").unwrap();

    assert_eq!(sealed.clone(), sealed);
    let debugged = format!("Ciphertext(Sensitive, {:?})", sealed.as_bytes());
    assert_eq!(format!("{sealed:?}"), debugged);
}

#[test]
fn the_ciphertext_holds_no_plaintext() {
    let cipher = testing::cipher();
    let plaintext = b"123.456.789-09";
    let sealed: Ciphertext<Sensitive> = cipher.seal(plaintext).unwrap();
    let sealed = sealed.into_bytes();

    assert!(!sealed.windows(plaintext.len()).any(|window| window == plaintext));
}

#[test]
fn an_empty_plaintext_is_refused() {
    fn refused<C: Class>() {
        let refused = testing::cipher().seal::<_, Ciphertext<C>>(&[0_u8; 0]);
        assert_eq!(refused, Err(SealError::Empty), "{:?}", C::ID);
    }

    for_each_class!(refused);
}

/// Fewer bytes than an id, a nonce and a tag is no ciphertext, whatever the bytes are, and it says
/// so before it reads the id.
#[test]
fn a_ciphertext_shorter_than_an_id_a_nonce_and_a_tag_is_refused() {
    let cipher = testing::cipher();
    let sealed = sensitive(&cipher, b"a").unwrap();
    for length in 0..OVERHEAD_BYTES {
        for bytes in [&sealed[..length], &vec![0xff; length][..]] {
            let refused = cipher.open::<Sensitive, Vec<u8>, _>(bytes);
            assert_eq!(refused, Err(OpenError::TooShort(length)), "{length}");
        }
    }
}

/// An id of no class says which id it is: 0, which no class is, and the one after the last.
#[test]
fn an_unknown_key_id_is_refused_and_named() {
    let cipher = testing::cipher();
    let sealed = sensitive(&cipher, b"a value").unwrap();
    for (bytes, id) in [([0x00, 0x00], 0), ([0x00, 0x03], 3), ([0xff, 0xff], u16::MAX)] {
        let mut changed = sealed.clone();
        changed[..2].copy_from_slice(&bytes);

        let refused = cipher.open::<Sensitive, Vec<u8>, _>(changed.as_slice());
        assert_eq!(refused, Err(OpenError::UnknownKey(id)), "{bytes:?}");
    }
}

/// A ciphertext of one class, opened as the other's, is refused for that and names both, before
/// any key is tried, whichever key sealed it.
#[test]
fn a_ciphertext_of_another_class_is_refused_and_named() {
    let cipher = testing::cipher();
    let (sensitive, regular): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
        cipher.seal(&(b"a value", b"a value")).unwrap();

    let refused = cipher.open::<Regular, Vec<u8>, _>(sensitive.as_bytes());
    let expected = OpenError::OtherClass { found: KeyId::Sensitive, expected: KeyId::Regular };
    assert_eq!(refused, Err(expected));
    let refused = cipher.open::<Sensitive, String, _>(regular.as_bytes());
    let expected = OpenError::OtherClass { found: KeyId::Regular, expected: KeyId::Sensitive };
    assert_eq!(refused, Err(expected));
    assert_eq!(expected.to_string(), "a ciphertext of Regular, where Sensitive was asked for");
}

/// Every bit of a ciphertext, flipped on its own, keeps it from opening, and none panics: in the id
/// it names a class that isn't, as no class's id is one bit from another's, and past it the tag
/// fails.
#[test]
fn a_flipped_bit_anywhere_is_refused() {
    fn refused<C: Class>() {
        let cipher = testing::cipher();
        let id = C::ID;
        let sealed: Ciphertext<C> = cipher.seal(b"a value").unwrap();
        let sealed = sealed.into_bytes();
        for bit in 0..sealed.len() * 8 {
            let mut flipped = sealed.clone();
            flipped[bit / 8] ^= 1 << (bit % 8);

            let error = cipher.open::<C, Vec<u8>, _>(flipped.as_slice()).unwrap_err();
            if bit < 16 {
                assert!(matches!(error, OpenError::UnknownKey(_)), "{id:?} {bit}: {error:?}");
            } else {
                assert_eq!(error, OpenError::TagMismatch, "{id:?} {bit}");
            }
        }
    }

    for_each_class!(refused);
}

/// The id says which key opens a ciphertext, and only that key does: under the other class's, or
/// under another key of the same class, the tag fails.
#[test]
fn only_the_key_that_sealed_a_ciphertext_opens_it() {
    let cipher = testing::cipher();
    let sealed = sensitive(&cipher, b"a value").unwrap();

    let mut relabelled = sealed.clone();
    relabelled[..2].copy_from_slice(&pinned(KeyId::Regular));
    let refused = cipher.open::<Regular, Vec<u8>, _>(relabelled.as_slice());
    assert_eq!(refused, Err(OpenError::TagMismatch));

    let key = |text: &str| text.parse::<Key>().unwrap();
    let other = Cipher::new(Keys {
        sensitive: key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
        regular: key("AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="),
    })
    .unwrap();
    let refused = other.open::<Sensitive, Vec<u8>, _>(sealed.as_slice());
    assert_eq!(refused, Err(OpenError::TagMismatch));
    let theirs: Ciphertext<Regular> = other.seal(b"a value").unwrap();
    assert_eq!(cipher.open::<_, Vec<u8>, _>(&theirs), Err(OpenError::TagMismatch));
}

/// Bytes come back as they went in, a NUL and every other byte too, and as text only where they
/// are UTF-8.
#[test]
fn text_is_refused_where_the_bytes_arent_utf_8() {
    let cipher = testing::cipher();
    let bytes: Vec<u8> = (0..=u8::MAX).collect();
    let sealed: Ciphertext<Regular> = cipher.seal(&bytes).unwrap();

    assert_eq!(cipher.open::<_, Vec<u8>, _>(&sealed).unwrap(), bytes);
    assert_eq!(cipher.open::<_, String, _>(&sealed), Err(OpenError::NotUtf8));

    let text: Ciphertext<Regular> = cipher.seal("São Paulo").unwrap();
    assert_eq!(cipher.open::<_, String, _>(&text).unwrap(), "São Paulo");
    let refused = cipher.open::<Regular, String, _>(&[0; OVERHEAD_BYTES - 1][..]);
    assert_eq!(refused, Err(OpenError::TooShort(OVERHEAD_BYTES - 1)));
}

/// A key is base64 of 32 bytes, standard and padded, and nothing else. A key that parses is one
/// that seals: the same text makes a key that opens what the other sealed.
#[test]
fn a_key_is_base64_of_32_bytes() {
    let parse = |text: &str| text.parse::<Key>().map(|_| ());

    for refused in ["not base64!", "AAAA AAAA", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"] {
        assert_eq!(parse(refused), Err(KeyError::NotBase64), "{refused:?}");
    }
    // URL-safe base64 of bytes whose standard form has a `+` and a `/`.
    assert_eq!(parse("-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_8="), Err(KeyError::NotBase64));
    assert_eq!(parse("+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/+/8="), Ok(()));
    // None, 31 and 33 bytes.
    assert_eq!(parse(""), Err(KeyError::Length(0)));
    assert_eq!(parse(&format!("{}AA==", "A".repeat(40))), Err(KeyError::Length(31)));
    assert_eq!(parse(&"A".repeat(44)), Err(KeyError::Length(33)));

    let (sensitive, regular) = (
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
        "HxwdHB0bGhkYFxYVFBMSERAPDg0MCwoJCAcGBQQDAgE=",
    );
    let cipher = || {
        Cipher::new(Keys {
            sensitive: sensitive.parse().unwrap(),
            regular: regular.parse().unwrap(),
        })
        .unwrap()
    };
    let sealed: Ciphertext<Sensitive> = cipher().seal(b"a value").unwrap();
    assert_eq!(cipher().open::<_, Vec<u8>, _>(&sealed).unwrap(), b"a value");
}

/// Two classes under one key are refused, naming both, as a ciphertext relabelled to the other
/// class would open as it. The same key bytes, from two texts, so the comparison is of the bytes.
#[test]
fn two_classes_with_one_key_are_refused() {
    let key = |text: &str| text.parse::<Key>().unwrap();
    let refused = Cipher::new(Keys {
        sensitive: key("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
        regular: key("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
    });

    let error = refused.err().unwrap();
    assert_eq!(error, SameKeys(KeyId::Sensitive, KeyId::Regular));
    let message = "one key for Sensitive and Regular, where each class has its own";
    assert_eq!(error.to_string(), message);
}
