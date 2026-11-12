//! `seal` and `open` of more than one value: an `Option`, an array, a list and a tuple, sealed in
//! one call to a ciphertext for each value, and opened back, of the same shape, on the testing
//! keys.

use std::cell::Cell;

use seal::{
    Ciphertext, Class, KeyId, OVERHEAD_BYTES, Open, OpenError, Opens, Regular, Seal, SealError,
    Sensitive, testing,
};
use zeroize::Zeroize;

/// Two ciphertexts of `Sensitive`, three of mixed classes, and four of one type.
type Pair = (Ciphertext<Sensitive>, Ciphertext<Sensitive>);
type Three = (Ciphertext<Regular>, Ciphertext<Sensitive>, Ciphertext<Regular>);
type Four<T> = (T, T, T, T);

/// A tuple of four that holds a tuple, an option, an array and a list, as it seals and as it opens.
type Nested = (
    Ciphertext<Sensitive>,
    Option<(Ciphertext<Regular>, [Ciphertext<Sensitive>; 2])>,
    Option<Ciphertext<Regular>>,
    Vec<Ciphertext<Regular>>,
);
type NestedOpened = (String, Option<(String, [String; 2])>, Option<String>, Vec<String>);

/// The bytes that the nonce of a ciphertext is, after the id.
fn nonce<C: Class>(sealed: &Ciphertext<C>) -> &[u8] {
    &sealed.as_bytes()[2..14]
}

/// Each value seals to a ciphertext of its own class, the size of one value's, and opens back to
/// what it was, one at a time and in one call, from the ciphertext and from its bytes, as text and
/// as bytes.
#[test]
fn one_value_an_option_an_array_a_list_and_a_tuple_each_seal_in_one_call_and_open_back() {
    let cipher = testing::cipher();

    let sealed: Ciphertext<Sensitive> = cipher.seal("a value").unwrap();
    let opened: String = cipher.open(&sealed).unwrap();
    assert_eq!(opened, "a value");
    let opened: Vec<u8> = cipher.open::<Sensitive, _, _>(sealed.as_bytes()).unwrap();
    assert_eq!(opened, b"a value");

    let sealed: Option<Ciphertext<Sensitive>> = cipher.seal(&Some("a value")).unwrap();
    let opened: Option<String> = cipher.open(&sealed).unwrap();
    assert_eq!(opened.as_deref(), Some("a value"));

    let sealed: [Ciphertext<Regular>; 3] = cipher.seal(&["a", "bc", "def"]).unwrap();
    let lengths = sealed.each_ref().map(|sealed| sealed.as_bytes().len() - OVERHEAD_BYTES);
    assert_eq!(lengths, [1, 2, 3]);
    let opened: [String; 3] = cipher.open(&sealed).unwrap();
    assert_eq!(opened, ["a", "bc", "def"]);
    let bytes = Vec::from(sealed.each_ref().map(Ciphertext::as_bytes));
    let opened: Vec<String> = cipher.open::<Regular, _, _>(&bytes).unwrap();
    assert_eq!(opened, ["a", "bc", "def"]);

    let list = vec!["a".to_owned(), "bc".to_owned()];
    let sealed: Vec<Ciphertext<Regular>> = cipher.seal(&list).unwrap();
    let from_slice: Vec<Ciphertext<Regular>> = cipher.seal(&list[..1]).unwrap();
    let (opened, one): (Vec<String>, Vec<String>) = cipher.open(&(&sealed, &from_slice)).unwrap();
    assert_eq!((opened, one), (list, vec!["a".to_owned()]));

    let plaintext: (&str, &[u8]) = ("123.456.789-09", &[0, 255]);
    let sealed: (Ciphertext<Sensitive>, Ciphertext<Regular>) = cipher.seal(&plaintext).unwrap();
    let (secret, note) = (sealed.0.as_bytes(), sealed.1.as_bytes());
    assert_eq!((&secret[..2], &note[..2]), (&[0, 1][..], &[0, 2][..]));
    let opened: (String, Vec<u8>) = cipher.open(&sealed).unwrap();
    assert_eq!(opened, ("123.456.789-09".to_owned(), vec![0, 255]));
    let opened = cipher.open::<(Sensitive, Regular), (String, Vec<u8>), _>(&(secret, note));
    assert_eq!(opened.unwrap(), ("123.456.789-09".to_owned(), vec![0, 255]));
}

/// Each arity of tuple, each value in its place, a tuple of two lists, and one tuple nested in
/// another's, with an option, an array and a list of them.
#[test]
fn a_tuple_of_each_arity_opens_each_value_in_its_place() {
    let cipher = testing::cipher();

    let three: Three = cipher.seal(&("a", "b", "c")).unwrap();
    let opened: (String, String, String) = cipher.open(&three).unwrap();
    assert_eq!(opened, ("a".to_owned(), "b".to_owned(), "c".to_owned()));

    let lists = (vec!["a", "b"], vec![&b"c"[..]]);
    let sealed: (Vec<Ciphertext<Sensitive>>, Vec<Ciphertext<Regular>>) =
        cipher.seal(&lists).unwrap();
    let (texts, bytes): (Vec<String>, Vec<Vec<u8>>) = cipher.open(&sealed).unwrap();
    assert_eq!((texts, bytes), (vec!["a".to_owned(), "b".to_owned()], vec![b"c".to_vec()]));

    let nested = ("a", Some(("b", ["c", "d"])), None::<&str>, vec!["e", "f"]);
    let sealed: Nested = cipher.seal(&nested).unwrap();
    let (first, Some((second, [third, fourth])), None, rest) = &sealed else {
        panic!("{sealed:?}");
    };
    assert_eq!(rest.len(), 2);
    let bytes = (
        first.as_bytes(),
        Some((second.as_bytes(), [third.as_bytes(), fourth.as_bytes()])),
        None::<&[u8]>,
        rest.iter().map(Ciphertext::as_bytes).collect::<Vec<_>>(),
    );
    let from_bytes: NestedOpened =
        cipher.open::<(Sensitive, (Regular, Sensitive), Regular, Regular), _, _>(&bytes).unwrap();
    let opened: NestedOpened = cipher.open(&sealed).unwrap();
    let expected = (
        nested.0.to_owned(),
        nested.1.map(|(second, pair)| (second.to_owned(), pair.map(str::to_owned))),
        None,
        nested.3.into_iter().map(str::to_owned).collect(),
    );
    assert_eq!((&opened, &from_bytes), (&expected, &expected));
}

/// `None` seals to `None`, with nothing for a column to hold but `NULL`, and opens from it, beside
/// a value that is there. An empty list seals to an empty one.
#[test]
fn none_seals_to_none_and_opens_from_none() {
    let cipher = testing::cipher();

    let sealed: (Ciphertext<Sensitive>, Option<Ciphertext<Regular>>) =
        cipher.seal(&("a value", None::<&str>)).unwrap();
    assert!(sealed.1.is_none(), "{sealed:?}");
    let opened: (String, Option<String>) = cipher.open(&sealed).unwrap();
    assert_eq!(opened, ("a value".to_owned(), None));
    let none: Option<Vec<u8>> = cipher.open::<Regular, _, _>(&None::<&[u8]>).unwrap();
    assert_eq!(none, None);

    let empty: Vec<Ciphertext<Regular>> = cipher.seal(&Vec::<&str>::new()).unwrap();
    assert_eq!(empty, []);
    assert_eq!(cipher.open::<_, Vec<String>, _>(&empty), Ok(Vec::new()));
}

/// A `Vec` of values and a `Vec` of optional ones, a nullable column's rows, seal to a `Vec` of
/// ciphertexts and of optional ones, each `None` where it was, and open back, from the ciphertexts
/// and from their bytes.
#[test]
fn a_vec_and_a_vec_of_options_seal_and_open_back_each_in_its_place() {
    let cipher = testing::cipher();

    let values = vec!["a".to_owned(), "bc".to_owned(), "def".to_owned()];
    let sealed: Vec<Ciphertext<Sensitive>> = cipher.seal(&values).unwrap();
    assert_eq!(sealed.len(), 3);
    let opened: Vec<String> = cipher.open(&sealed).unwrap();
    assert_eq!(opened, values);

    let optional = vec![Some("a"), None, Some("c"), None];
    let sealed: Vec<Option<Ciphertext<Regular>>> = cipher.seal(&optional).unwrap();
    let present = sealed.iter().map(Option::is_some).collect::<Vec<_>>();
    assert_eq!(present, [true, false, true, false]);
    let opened: Vec<Option<String>> = cipher.open(&sealed).unwrap();
    assert_eq!(opened, optional.iter().map(|value| value.map(str::to_owned)).collect::<Vec<_>>());
    let bytes: Vec<Option<&[u8]>> =
        sealed.iter().map(|each| each.as_ref().map(Ciphertext::as_bytes)).collect();
    let opened: Vec<Option<Vec<u8>>> = cipher.open::<Regular, _, _>(&bytes).unwrap();
    assert_eq!(opened, [Some(b"a".to_vec()), None, Some(b"c".to_vec()), None]);

    let empty = cipher.seal::<_, Vec<Option<Ciphertext<Regular>>>>(&vec![None, Some("")]);
    assert_eq!(empty, Err(SealError::Empty));
    let (secret, _): (Ciphertext<Sensitive>, Option<Ciphertext<Regular>>) =
        cipher.seal(&("a", None::<&str>)).unwrap();
    let other =
        cipher.open::<Regular, Vec<Option<String>>, _>(&vec![None, Some(secret.as_bytes())]);
    let expected = OpenError::OtherClass { found: KeyId::Sensitive, expected: KeyId::Regular };
    assert_eq!(other, Err(expected));
}

/// Two equal values, in an array, a list and a tuple, seal to two ciphertexts, each with a nonce
/// of its own, which open to the same value.
#[test]
fn each_value_gets_a_nonce_of_its_own() {
    let cipher = testing::cipher();

    let [first, second]: [Ciphertext<Sensitive>; 2] = cipher.seal(&["same"; 2]).unwrap();
    assert_ne!(first, second);
    assert_ne!(nonce(&first), nonce(&second));
    let (third, fourth): Pair = cipher.seal(&("same", "same")).unwrap();
    assert_ne!(nonce(&third), nonce(&fourth));
    let listed: Vec<Ciphertext<Sensitive>> = cipher.seal(&vec!["same"; 2]).unwrap();
    assert_ne!(nonce(&listed[0]), nonce(&listed[1]));
    let all = [vec![first, second, third, fourth], listed].concat();
    let opened: Vec<String> = cipher.open(&all).unwrap();
    assert_eq!(opened, ["same"; 6]);
}

/// Bytes opened as a class that isn't theirs are refused with `OtherClass`, naming both, wherever
/// they are: in a tuple, in an option, in an array, in a list.
#[test]
fn a_value_of_one_class_is_refused_as_another() {
    let cipher = testing::cipher();
    let (secret, note): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
        cipher.seal(&("a", "b")).unwrap();
    let (secret, note) = (secret.as_bytes(), note.as_bytes());
    let regular_as_sensitive =
        OpenError::OtherClass { found: KeyId::Regular, expected: KeyId::Sensitive };
    let sensitive_as_regular =
        OpenError::OtherClass { found: KeyId::Sensitive, expected: KeyId::Regular };

    let swapped = cipher.open::<(Regular, Sensitive), (String, String), _>(&(secret, note));
    assert_eq!(swapped, Err(sensitive_as_regular));
    let second = cipher.open::<(Sensitive, Sensitive), (String, String), _>(&(secret, note));
    assert_eq!(second, Err(regular_as_sensitive));
    let optional = cipher.open::<Regular, Option<String>, _>(&Some(secret));
    assert_eq!(optional, Err(sensitive_as_regular));
    let array = cipher.open::<Sensitive, [String; 2], _>(&[secret, note]);
    assert_eq!(array, Err(regular_as_sensitive));
    let list = cipher.open::<Sensitive, Vec<String>, _>(&vec![secret, note]);
    assert_eq!(list, Err(regular_as_sensitive));
}

/// The first value that fails fails the call, with its own error, whether it is first or last:
/// an empty value doesn't seal, and bytes too short, a flipped tag, or bytes that aren't UTF-8
/// where text was asked for don't open.
#[test]
fn a_failure_in_one_value_fails_the_whole_call_and_says_which_kind() {
    let cipher = testing::cipher();

    assert_eq!(cipher.seal::<_, Pair>(&("a", "")), Err(SealError::Empty));
    assert_eq!(cipher.seal::<_, Pair>(&("", "a")), Err(SealError::Empty));
    let some_empty = cipher.seal::<_, Option<Ciphertext<Regular>>>(&Some(""));
    assert_eq!(some_empty, Err(SealError::Empty));
    let one_empty = cipher.seal::<_, [Ciphertext<Regular>; 3]>(&["a", "", "c"]);
    assert_eq!(one_empty, Err(SealError::Empty));
    let listed_empty = cipher.seal::<_, Vec<Ciphertext<Regular>>>(&vec!["a", ""]);
    assert_eq!(listed_empty, Err(SealError::Empty));

    let good: Ciphertext<Sensitive> = cipher.seal(b"a").unwrap();
    let good = good.as_bytes();
    let mut flipped = good.to_vec();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    let bytes: Ciphertext<Sensitive> = cipher.seal(&[0xff_u8]).unwrap();
    let short: &[u8] = &[0; 3];
    let cases: [(&[u8], OpenError); 3] = [
        (short, OpenError::TooShort(3)),
        (&flipped, OpenError::TagMismatch),
        (bytes.as_bytes(), OpenError::NotUtf8),
    ];
    for (bad, error) in cases {
        let last = cipher.open::<(Sensitive, Sensitive), (String, String), _>(&(good, bad));
        assert_eq!(last, Err(error), "{error:?}");
        let first = cipher.open::<(Sensitive, Sensitive), (String, String), _>(&(bad, good));
        assert_eq!(first, Err(error), "{error:?}");
        let array = cipher.open::<Sensitive, [String; 3], _>(&[good, bad, good]);
        assert_eq!(array, Err(error), "{error:?}");
        let listed = cipher.open::<Sensitive, Vec<String>, _>(&vec![good, good, bad]);
        assert_eq!(listed, Err(error), "{error:?}");
    }
}

/// What opened, as a test sees it: a probe that counts each time it is wiped.
#[derive(Debug)]
struct Wiped<'count>(&'count Cell<u32>);

impl Zeroize for Wiped<'_> {
    fn zeroize(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

/// A ciphertext as a test sees it: one that opens to a [`Wiped`], or one that fails, as its value
/// says, and never touches the cipher.
struct Probe<'count>(Option<&'count Cell<u32>>);

impl<'count> Opens<Sensitive, Wiped<'count>> for Probe<'count> {
    fn open_with(&self, _: &(impl Open + ?Sized)) -> Result<Wiped<'count>, OpenError> {
        self.0.map(Wiped).ok_or(OpenError::TagMismatch)
    }
}

/// What the values before one that fails opened to is wiped, each once, as the caller never gets
/// it, and what is given back is not.
#[test]
fn what_opened_before_a_failure_is_wiped() {
    let cipher = testing::cipher();
    let count = Cell::new(0);
    let (opens, fails) = (|| Probe(Some(&count)), || Probe(None));

    let pair = cipher.open::<(Sensitive, Sensitive), (Wiped, Wiped), _>(&(opens(), fails()));
    assert_eq!(pair.unwrap_err(), OpenError::TagMismatch);
    assert_eq!(count.get(), 1);
    let four = (opens(), opens(), opens(), fails());
    let four = cipher.open::<Four<Sensitive>, Four<Wiped>, _>(&four);
    assert_eq!(four.unwrap_err(), OpenError::TagMismatch);
    assert_eq!(count.get(), 4);
    let array = cipher.open::<Sensitive, [Wiped; 3], _>(&[opens(), opens(), fails()]);
    assert_eq!(array.unwrap_err(), OpenError::TagMismatch);
    assert_eq!(count.get(), 6);
    let list = cipher.open::<Sensitive, Vec<Wiped>, _>(&vec![opens(), fails()]);
    assert_eq!(list.unwrap_err(), OpenError::TagMismatch);
    assert_eq!(count.get(), 7);
    let optional = vec![Some(opens()), None, Some(opens()), Some(fails())];
    let optional = cipher.open::<Sensitive, Vec<Option<Wiped>>, _>(&optional);
    assert_eq!(optional.unwrap_err(), OpenError::TagMismatch);
    assert_eq!(count.get(), 9);

    let given = cipher.open::<(Sensitive, Sensitive), (Wiped, Wiped), _>(&(opens(), opens()));
    let array = cipher.open::<Sensitive, [Wiped; 2], _>(&[opens(), opens()]);
    let list = cipher.open::<Sensitive, Vec<Wiped>, _>(&vec![opens(), opens()]);
    let (given, array, list) = (given.unwrap(), array.unwrap(), list.unwrap());
    assert_eq!(count.get(), 9, "{given:?} {array:?} {list:?}");
}
