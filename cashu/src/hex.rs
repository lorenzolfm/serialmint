const LOWER_HEX: [u8; 16] = *b"0123456789abcdef";

pub const ENCODE_BYTES_MAX: usize = crate::POINT_UNCOMPRESSED_BYTES;

const _: () = assert!(ENCODE_BYTES_MAX <= usize::MAX / 2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexError;

#[must_use]
pub fn encode_lowercase(source: &[u8]) -> String {
    assert!(source.len() <= ENCODE_BYTES_MAX, "use encode_lowercase_slice for longer inputs");
    encode_lowercase_slice(source)
}

#[must_use]
pub fn encode_lowercase_slice(source: &[u8]) -> String {
    assert!(source.len() <= usize::MAX / 2);
    let output_bytes = source.len() * 2;
    let mut target = String::with_capacity(output_bytes);
    assert!(target.capacity() >= output_bytes);
    for &byte in source {
        target.push(char::from(LOWER_HEX[usize::from(byte >> 4)]));
        target.push(char::from(LOWER_HEX[usize::from(byte & 0x0f)]));
    }
    assert_eq!(target.len(), output_bytes);
    target
}

pub(crate) fn encode_lowercase_into(source: &[u8], target: &mut [u8]) {
    assert!(source.len() <= ENCODE_BYTES_MAX);
    assert_eq!(target.len(), source.len() * 2);
    for (index, &byte) in source.iter().enumerate() {
        target[index * 2] = LOWER_HEX[usize::from(byte >> 4)];
        target[index * 2 + 1] = LOWER_HEX[usize::from(byte & 0x0f)];
    }
}

pub fn decode_array<const N: usize>(text: &str) -> Result<[u8; N], HexError> {
    decode_array_with(text, decode_mixed_nibble)
}

pub fn decode_lowercase_array<const N: usize>(text: &str) -> Result<[u8; N], HexError> {
    decode_array_with(text, decode_lowercase_nibble)
}

fn decode_array_with<const N: usize>(
    text: &str,
    decode_nibble: fn(u8) -> Result<u8, HexError>,
) -> Result<[u8; N], HexError> {
    const {
        assert!(N <= usize::MAX / 2);
    }
    let raw = text.as_bytes();
    if raw.len() != N * 2 {
        return Err(HexError);
    }
    let mut bytes = [0_u8; N];
    for index in 0..N {
        let high = decode_nibble(raw[index * 2])?;
        let low = decode_nibble(raw[index * 2 + 1])?;
        assert!(high < 16);
        assert!(low < 16);
        bytes[index] = high * 16 + low;
    }
    Ok(bytes)
}

fn decode_mixed_nibble(byte: u8) -> Result<u8, HexError> {
    let nibble = match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => return Err(HexError),
    };
    assert!(nibble < 16);
    Ok(nibble)
}

fn decode_lowercase_nibble(byte: u8) -> Result<u8, HexError> {
    let nibble = match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => return Err(HexError),
    };
    assert!(nibble < 16);
    Ok(nibble)
}

#[cfg(test)]
mod tests {
    #[test]
    fn encode_lowercase_accepts_the_maximum_length() {
        let bytes = [0xab; crate::hex::ENCODE_BYTES_MAX];
        assert_eq!(crate::hex::encode_lowercase(&bytes), "ab".repeat(bytes.len()));
    }

    #[test]
    #[should_panic = "use encode_lowercase_slice for longer inputs"]
    fn encode_lowercase_rejects_one_byte_over_the_limit() {
        let bytes = [0xab; crate::hex::ENCODE_BYTES_MAX + 1];
        let _ = crate::hex::encode_lowercase(&bytes);
    }

    #[test]
    fn encode_lowercase_slice_supports_empty_and_long_inputs() {
        assert_eq!(crate::hex::encode_lowercase_slice(&[]), "");
        assert_eq!(crate::hex::encode_lowercase_slice(&[0x00, 0x0a, 0xfe, 0xff]), "000afeff");
        let long = [0xab_u8; crate::hex::ENCODE_BYTES_MAX + 1];
        assert_eq!(
            crate::hex::encode_lowercase_slice(&long),
            "ab".repeat(crate::hex::ENCODE_BYTES_MAX + 1),
        );
    }

    #[test]
    fn decode_lowercase_array_rejects_uppercase_hex() {
        assert_eq!(
            crate::hex::decode_lowercase_array::<4>("000afeff"),
            Ok([0x00, 0x0a, 0xfe, 0xff]),
        );
        assert_eq!(crate::hex::decode_lowercase_array::<4>("000Afeff"), Err(crate::hex::HexError),);
        assert_eq!(crate::hex::decode_lowercase_array::<4>("000aFEFF"), Err(crate::hex::HexError),);
        assert_eq!(crate::hex::decode_lowercase_array::<4>("000afe"), Err(crate::hex::HexError));
        assert_eq!(crate::hex::decode_lowercase_array::<4>("000afeg0"), Err(crate::hex::HexError),);
    }

    #[test]
    fn decode_array_accepts_uppercase_and_lowercase_hex() {
        assert_eq!(crate::hex::decode_array::<4>("000afeff"), Ok([0x00, 0x0a, 0xfe, 0xff]));
        assert_eq!(crate::hex::decode_array::<4>("000AFEFF"), Ok([0x00, 0x0a, 0xfe, 0xff]));
        assert_eq!(crate::hex::decode_array::<4>("000aFeFf"), Ok([0x00, 0x0a, 0xfe, 0xff]));
        assert_eq!(crate::hex::decode_array::<4>("000afe"), Err(crate::hex::HexError));
        assert_eq!(crate::hex::decode_array::<4>("000afeg0"), Err(crate::hex::HexError));
    }
}
