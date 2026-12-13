const MINT_QUOTE_SIGNATURE_DOMAIN: &[u8] = b"Cashu_MintQuoteSig_v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MintQuoteOutput {
    pub amount: u64,
    pub blinded_message: crate::Point,
}

#[must_use]
pub fn mint_quote_signature_message(quote_id: &str, outputs: &[MintQuoteOutput]) -> Vec<u8> {
    let mut message = Vec::with_capacity(
        MINT_QUOTE_SIGNATURE_DOMAIN.len() + 4 + quote_id.len() + outputs.len() * 48,
    );
    message.extend_from_slice(MINT_QUOTE_SIGNATURE_DOMAIN);
    push_length_prefixed(&mut message, quote_id.as_bytes());
    for output in outputs {
        let amount_bytes = output.amount.to_be_bytes();
        push_length_prefixed(&mut message, minimal_big_endian(&amount_bytes));
        let point_bytes = output.blinded_message.to_compressed_bytes();
        push_length_prefixed(&mut message, &point_bytes);
    }
    assert!(message.starts_with(MINT_QUOTE_SIGNATURE_DOMAIN));
    message
}

pub fn verify_mint_quote_signature(
    public_key: &crate::Point,
    quote_id: &str,
    outputs: &[MintQuoteOutput],
    signature: &crate::SchnorrSignature,
) -> Result<(), crate::SchnorrError> {
    let message = mint_quote_signature_message(quote_id, outputs);
    crate::verify_schnorr_message(public_key, &message, signature)
}

fn push_length_prefixed(buffer: &mut Vec<u8>, bytes: &[u8]) {
    let before_len = buffer.len();
    let length = u32::try_from(bytes.len())
        .unwrap_or_else(|_| unreachable!("NUT-20 message field length fits in u32"));
    buffer.extend_from_slice(&length.to_be_bytes());
    buffer.extend_from_slice(bytes);
    assert_eq!(buffer.len(), before_len + 4 + bytes.len());
}

fn minimal_big_endian(bytes: &[u8; 8]) -> &[u8] {
    let Some(first_non_zero) = bytes.iter().position(|byte| *byte != 0) else {
        return &[];
    };
    let slice = &bytes[first_non_zero..];
    assert_ne!(slice.len(), 0);
    assert_ne!(slice[0], 0);
    slice
}
