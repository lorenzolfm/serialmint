pub const AMOUNT_MIN: u64 = 1;

pub const AMOUNT_MAX: u64 = 1_000_000;

pub const AMOUNT_CAP: u64 = 100 * database::queries::DENOMINATION_MAX;

pub const MILLISATOSHIS_PER_SATOSHI: u64 = 1_000;

pub const QUOTE_LIFE: std::time::Duration = std::time::Duration::from_mins(10);

pub const QUOTE_LIFE_MAX: std::time::Duration = std::time::Duration::from_hours(720);

const _: () = assert!(AMOUNT_MIN >= 1);
const _: () = assert!(AMOUNT_MIN <= AMOUNT_MAX);
const _: () = assert!(AMOUNT_MAX <= AMOUNT_CAP);
const _: () = assert!(AMOUNT_CAP.checked_mul(MILLISATOSHIS_PER_SATOSHI).is_some());
const _: () = assert!(AMOUNT_CAP * MILLISATOSHIS_PER_SATOSHI <= i64::MAX.cast_unsigned());
const _: () = assert!(QUOTE_LIFE.as_secs() <= QUOTE_LIFE_MAX.as_secs());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuoteLimitsError {
    MinAmountZero,
    MinExceedsMax,
    MaxAmountOverflow,
    QuoteLifeOutOfRange,
}

impl QuoteLimitsError {
    pub(crate) fn format(
        self,
        formatter: &mut std::fmt::Formatter<'_>,
        quote_life_min: std::time::Duration,
    ) -> std::fmt::Result {
        match self {
            Self::MinAmountZero => formatter.write_str("minimum amount must be at least 1"),
            Self::MinExceedsMax => {
                formatter.write_str("minimum amount must not exceed maximum amount")
            },
            Self::MaxAmountOverflow => {
                write!(formatter, "maximum amount must not exceed {AMOUNT_CAP}")
            },
            Self::QuoteLifeOutOfRange => write!(
                formatter,
                "quote lifetime must be between {}s and {}s",
                quote_life_min.as_secs(),
                QUOTE_LIFE_MAX.as_secs(),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuoteLimits {
    min_amount: u64,
    max_amount: u64,
    quote_life: std::time::Duration,
}

impl QuoteLimits {
    pub(crate) const DEFAULT: Self =
        Self { min_amount: AMOUNT_MIN, max_amount: AMOUNT_MAX, quote_life: QUOTE_LIFE };

    pub(crate) fn new(
        min_amount: u64,
        max_amount: u64,
        quote_life: std::time::Duration,
        quote_life_min: std::time::Duration,
    ) -> Result<Self, QuoteLimitsError> {
        if min_amount < 1 {
            return Err(QuoteLimitsError::MinAmountZero);
        }
        if min_amount > max_amount {
            return Err(QuoteLimitsError::MinExceedsMax);
        }
        if max_amount > AMOUNT_CAP {
            return Err(QuoteLimitsError::MaxAmountOverflow);
        }
        if !(quote_life_min..=QUOTE_LIFE_MAX).contains(&quote_life) {
            return Err(QuoteLimitsError::QuoteLifeOutOfRange);
        }
        let limits = Self { min_amount, max_amount, quote_life };
        assert!(limits.min_amount >= 1);
        assert!(limits.min_amount <= limits.max_amount);
        assert!(limits.max_amount <= AMOUNT_CAP);
        assert!((quote_life_min..=QUOTE_LIFE_MAX).contains(&limits.quote_life));
        Ok(limits)
    }

    #[must_use]
    pub(crate) const fn min_amount(&self) -> u64 {
        self.min_amount
    }

    #[must_use]
    pub(crate) const fn max_amount(&self) -> u64 {
        self.max_amount
    }

    #[must_use]
    pub(crate) const fn quote_life(&self) -> std::time::Duration {
        self.quote_life
    }
}
