const LOWER_HEX: [u8; 16] = *b"0123456789abcdef";

pub(crate) const ENCODE_BYTES_MAX: usize = crate::POINT_UNCOMPRESSED_BYTES;

const _: () = assert!(ENCODE_BYTES_MAX <= usize::MAX / 2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HexError;

pub(crate) fn encode_lowercase(source: &[u8]) -> String {
    assert!(source.len() <= ENCODE_BYTES_MAX);
    let output_bytes = source.len() * 2;
    let mut target = String::with_capacity(output_bytes);
    for &byte in source {
        target.push(char::from(LOWER_HEX[usize::from(byte >> 4)]));
        target.push(char::from(LOWER_HEX[usize::from(byte & 0x0f)]));
    }
    assert_eq!(target.len(), output_bytes);
    assert_eq!(target.capacity(), output_bytes);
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

pub(crate) fn decode_array<const N: usize>(text: &str) -> Result<[u8; N], HexError> {
    const {
        assert!(N <= usize::MAX / 2);
    }
    let raw = text.as_bytes();
    if raw.len() != N * 2 {
        return Err(HexError);
    }
    let mut bytes = [0_u8; N];
    for index in 0..N {
        let high = decode_array_nibble(raw[index * 2])?;
        let low = decode_array_nibble(raw[index * 2 + 1])?;
        assert!(high < 16);
        assert!(low < 16);
        bytes[index] = high * 16 + low;
    }
    Ok(bytes)
}

fn decode_array_nibble(byte: u8) -> Result<u8, HexError> {
    let nibble = match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => return Err(HexError),
    };
    assert!(nibble < 16);
    Ok(nibble)
}
