#![no_main]

const GENERATOR_HEX: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

fn generator_point() -> cashu::Point {
    static GENERATOR: std::sync::OnceLock<cashu::Point> = std::sync::OnceLock::new();
    *GENERATOR.get_or_init(|| {
        cashu::Point::from_hex(GENERATOR_HEX)
            .unwrap_or_else(|_| unreachable!("secp256k1 generator point is always valid"))
    })
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if data.len() < 10 {
        return;
    }
    let flags = data[0];
    let now_bytes = [data[1], data[2], data[3], data[4], data[5], data[6], data[7], data[8]];
    let now_unix_seconds = i64::from_le_bytes(now_bytes);
    let Ok(payload) = std::str::from_utf8(&data[9..]) else {
        return;
    };

    let mut parts = payload.split('\0');
    let secret_a = parts.next().unwrap_or("");
    let witness_a = parts.next().filter(|value| !value.is_empty());
    let secret_b = parts.next();
    let witness_b = parts.next().filter(|value| !value.is_empty());
    let quote_id = parts.next().unwrap_or("quote-fuzz");

    let point = generator_point();
    let outputs = [cashu::SpendingConditionOutputInput {
        amount: u64::from(flags.max(1)),
        blinded_message: point,
    }];

    let operation = if flags & 1 == 0 {
        cashu::SpendingConditionOperation::Swap { outputs: &outputs }
    } else {
        cashu::SpendingConditionOperation::Melt { outputs: &outputs, quote_id }
    };

    let first = cashu::SpendingConditionProofInput {
        secret: secret_a,
        signature: point,
        witness: witness_a,
    };

    if let Some(second_secret) = secret_b {
        let inputs = [
            first,
            cashu::SpendingConditionProofInput {
                secret: second_secret,
                signature: point,
                witness: witness_b,
            },
        ];
        std::hint::black_box(
            cashu::verify_spending_conditions(&inputs, operation, now_unix_seconds).is_ok(),
        );
    } else {
        let inputs = [first];
        std::hint::black_box(
            cashu::verify_spending_conditions(&inputs, operation, now_unix_seconds).is_ok(),
        );
    }
});
