use std::fmt;

use base64::{DecodeSliceError, Engine, decoded_len_estimate, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

#[derive(Debug, PartialEq)]
pub enum KeyError<const BYTES: usize> {
    NotBase64,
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

pub fn decode<const BYTES: usize>(
    text: &str,
) -> Result<Box<Zeroizing<[u8; BYTES]>>, KeyError<BYTES>> {
    let mut bytes = Zeroizing::new(vec![0; decoded_len_estimate(text.len())]);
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

    #[test]
    fn takes_base64_of_exactly_its_bytes() {
        let key = decode::<4>("AAECAw==").unwrap();
        assert_eq!(**key, [0, 1, 2, 3]);

        assert_eq!(decode::<4>("AAEC"), Err(KeyError::Length(3)));
        assert_eq!(decode::<4>("AAECAwQ="), Err(KeyError::Length(5)));
        assert_eq!(decode::<4>(""), Err(KeyError::Length(0)));
    }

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
