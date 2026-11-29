const LOWER_HEX: [u8; 16] = *b"0123456789abcdef";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HexError;

pub(crate) fn encode_lowercase(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(char::from(LOWER_HEX[usize::from(byte >> 4)]));
        output.push(char::from(LOWER_HEX[usize::from(byte & 0x0f)]));
    }
    assert_eq!(output.len(), bytes.len() * 2);
    output
}

pub(crate) fn encode_lowercase_into(bytes: &[u8], output: &mut [u8]) {
    assert_eq!(output.len(), bytes.len() * 2);
    for (index, &byte) in bytes.iter().enumerate() {
        output[index * 2] = LOWER_HEX[usize::from(byte >> 4)];
        output[index * 2 + 1] = LOWER_HEX[usize::from(byte & 0x0f)];
    }
}

pub(crate) fn decode_array<const N: usize>(text: &str) -> Result<[u8; N], HexError> {
    let raw = text.as_bytes();
    if raw.len() != N * 2 {
        return Err(HexError);
    }
    let mut bytes = [0_u8; N];
    for index in 0..N {
        let high = decode_nibble(raw[index * 2])?;
        let low = decode_nibble(raw[index * 2 + 1])?;
        bytes[index] = (high << 4) + low;
    }
    Ok(bytes)
}

fn decode_nibble(byte: u8) -> Result<u8, HexError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(HexError),
    }
}
