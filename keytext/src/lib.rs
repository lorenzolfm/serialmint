//! A key's text: the base64, of the standard alphabet and padded, that a setting holds a key as,
//! decoded into bytes that are wiped. `seal::Key` and `blind_index::Key` each decode with
//! [`decode`], at their own count of bytes, so that the two can't come to read a key differently.
//!
//! It gives the bytes, as each key holds them, and no key: a key with a way back to its bytes
//! would let a feature reach them, so each crate keeps its key's field to itself, and this has no
//! type of a key at all.

use std::fmt;

use base64::{DecodeSliceError, Engine, decoded_len_estimate, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

/// Why text isn't a key of `BYTES` bytes. Neither case holds the text, which may be most of a key.
#[derive(Debug, PartialEq)]
pub enum KeyError<const BYTES: usize> {
    /// Not base64 of the standard alphabet, padded.
    NotBase64,
    /// Base64 of this many bytes, which isn't `BYTES`.
    Length(usize),
}

impl<const BYTES: usize> fmt::Display for KeyError<BYTES> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBase64 => formatter.write_str("not base64 of the standard alphabet, padded"),
            Self::Length(bytes) => write!(formatter, "{bytes} bytes, where a key is {BYTES}"),
        }
    }
}

impl<const BYTES: usize> std::error::Error for KeyError<BYTES> {}

/// The `BYTES` bytes that `text` is the base64 of, on the heap, where they are written once, so
/// that a move of them moves a pointer and leaves no copy behind, and wiped when they are dropped.
///
/// Decoded first into a buffer that is wiped, whether it is a key, too long or too short to be one,
/// or base64 that breaks off, and then copied onto the heap.
pub fn decode<const BYTES: usize>(
    text: &str,
) -> Result<Box<Zeroizing<[u8; BYTES]>>, KeyError<BYTES>> {
    let mut bytes = Zeroizing::new(vec![0; decoded_len_estimate(text.len())]);
    // The estimate is the most that `text` can decode to, so a buffer too small is a bug here or in
    // base64, and not text to refuse.
    let length = match STANDARD.decode_slice(text, &mut bytes) {
        Ok(length) => length,
        Err(DecodeSliceError::DecodeError(_)) => return Err(KeyError::NotBase64),
        Err(DecodeSliceError::OutputSliceTooSmall) => {
            unreachable!("{} bytes, under the estimate for {}", bytes.len(), text.len())
        },
    };
    if length != BYTES {
        return Err(KeyError::Length(length));
    }
    let mut key = Box::new(Zeroizing::new([0; BYTES]));
    key.copy_from_slice(&bytes[..length]);
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::{KeyError, decode};

    /// Each count of bytes that a key here is, and the edges either side, as the text that a
    /// setting would hold. Each crate's tests read its own key's count through its own `FromStr`,
    /// and only these run on a mutant of this crate.
    #[test]
    fn takes_base64_of_exactly_its_bytes() {
        let key = decode::<4>("AAECAw==").unwrap();
        assert_eq!(**key, [0, 1, 2, 3]);

        assert_eq!(decode::<4>("AAEC"), Err(KeyError::Length(3)));
        assert_eq!(decode::<4>("AAECAwQ="), Err(KeyError::Length(5)));
        assert_eq!(decode::<4>(""), Err(KeyError::Length(0)));
    }

    /// Text that isn't padded base64 of the standard alphabet, whatever its length.
    #[test]
    fn refuses_what_isnt_padded_standard_base64() {
        for text in ["AAECAw", "AAEC-w==", "AAEC_w==", "AAECAw=", "AAECAw===", " AAECAw==", "AAE"] {
            assert_eq!(decode::<4>(text), Err(KeyError::NotBase64), "{text:?}");
        }
    }

    #[test]
    fn says_why_without_the_text() {
        assert_eq!(
            KeyError::<4>::NotBase64.to_string(),
            "not base64 of the standard alphabet, padded"
        );
        assert_eq!(KeyError::<4>::Length(3).to_string(), "3 bytes, where a key is 4");
    }
}
