#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(invoice) = text.parse::<lightning_invoice::Bolt11Invoice>() else {
        return;
    };
    std::hint::black_box(invoice.currency());
    let payee = invoice.payee_pub_key().copied().unwrap_or_else(|| invoice.recover_payee_pub_key());
    std::hint::black_box(payee.serialize());
    std::hint::black_box(invoice.amount_milli_satoshis());
    std::hint::black_box(invoice.payment_hash());
    std::hint::black_box(invoice.expires_at());
    std::hint::black_box(invoice.expiry_time());
});
