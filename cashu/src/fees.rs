pub const PARTS_PER_THOUSAND: u64 = 1000;
pub const INPUT_FEES_MAX: usize = 4096;

const INPUT_FEES_MAX_U64: u64 = 4096;
const U32_MAX_U64: u64 = (1_u64 << u32::BITS) - 1;

const _: () = assert!(INPUT_FEES_MAX == 4096);
const _: () = assert!(INPUT_FEES_MAX_U64 == 4096);
const _: () = assert!(U32_MAX_U64 == 4_294_967_295);
const _: () = assert!(INPUT_FEES_MAX_U64.checked_mul(U32_MAX_U64).is_some());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyInputs(pub usize);

impl std::fmt::Display for TooManyInputs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "input fee count {} exceeds the maximum {INPUT_FEES_MAX}", self.0)
    }
}

impl std::error::Error for TooManyInputs {}

pub fn input_fee(input_fees_parts_per_thousand: &[u32]) -> Result<u64, TooManyInputs> {
    if input_fees_parts_per_thousand.len() > INPUT_FEES_MAX {
        return Err(TooManyInputs(input_fees_parts_per_thousand.len()));
    }
    let mut sum: u64 = 0;
    for &fee_parts_per_thousand in input_fees_parts_per_thousand {
        sum = sum
            .checked_add(u64::from(fee_parts_per_thousand))
            .unwrap_or_else(|| unreachable!("at most INPUT_FEES_MAX u32 fees fit in u64"));
    }
    let fee = sum.div_ceil(PARTS_PER_THOUSAND);
    if sum == 0 {
        assert_eq!(fee, 0);
    } else {
        assert!(u128::from(fee) * u128::from(PARTS_PER_THOUSAND) >= u128::from(sum));
        assert!(u128::from(fee - 1) * u128::from(PARTS_PER_THOUSAND) < u128::from(sum));
    }
    Ok(fee)
}

#[must_use]
pub const fn blank_output_count(fee_reserve: u64) -> u32 {
    if fee_reserve == 0 {
        return 0;
    }
    if fee_reserve == 1 {
        return 1;
    }
    let count = (fee_reserve - 1).bit_width();
    assert!(count >= 1);
    assert!(count <= u64::BITS);
    assert!((1_u64 << (count - 1)) < fee_reserve);
    assert!(fee_reserve - 1 <= u64::MAX >> (u64::BITS - count));
    count
}

#[must_use]
pub fn decompose_power_of_two(amount: u64) -> Vec<std::num::NonZeroU64> {
    let capacity = usize::try_from(amount.count_ones())
        .unwrap_or_else(|_| unreachable!("count_ones is at most 64 and fits in usize"));
    let mut parts = Vec::with_capacity(capacity);
    let mut sum: u64 = 0;
    for bit in 0..u64::BITS {
        let value = 1_u64 << bit;
        if (amount & value) != 0 {
            let part = std::num::NonZeroU64::new(value)
                .unwrap_or_else(|| unreachable!("1 << bit is non-zero for bit < 64"));
            assert!(parts.len() < parts.capacity());
            parts.push(part);
            sum += value;
        }
    }
    assert_eq!(parts.len(), capacity);
    assert_eq!(sum, amount);
    parts
}
