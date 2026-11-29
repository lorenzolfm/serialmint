pub const PARTS_PER_THOUSAND: u64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeOverflow;

impl std::fmt::Display for FeeOverflow {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("input fee sum overflowed 64-bit unsigned integer")
    }
}

impl std::error::Error for FeeOverflow {}

pub fn input_fee(input_fees_parts_per_thousand: &[u32]) -> Result<u64, FeeOverflow> {
    let mut sum: u64 = 0;
    for &fee_parts_per_thousand in input_fees_parts_per_thousand {
        sum = sum.checked_add(u64::from(fee_parts_per_thousand)).ok_or(FeeOverflow)?;
    }
    Ok(sum.div_ceil(PARTS_PER_THOUSAND))
}

#[must_use]
pub const fn blank_output_count(fee_reserve: u64) -> u32 {
    if fee_reserve == 0 {
        return 0;
    }
    if fee_reserve == 1 {
        return 1;
    }
    (fee_reserve - 1).bit_width()
}

#[must_use]
pub fn decompose_power_of_two(amount: u64) -> Vec<u64> {
    let capacity = usize::try_from(amount.count_ones())
        .unwrap_or_else(|_| unreachable!("count_ones is at most 64 and fits in usize"));
    let mut parts = Vec::with_capacity(capacity);
    let mut sum: u64 = 0;
    for bit in 0..u64::BITS {
        let value = 1_u64 << bit;
        if (amount & value) != 0 {
            parts.push(value);
            sum += value;
        }
    }
    assert_eq!(parts.len(), capacity);
    assert_eq!(sum, amount);
    parts
}
