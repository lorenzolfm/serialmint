pub use crate::quote_limits::AMOUNT_CAP;
pub use crate::quote_limits::AMOUNT_MAX;
pub use crate::quote_limits::AMOUNT_MIN;
pub use crate::quote_limits::MILLISATOSHIS_PER_SATOSHI;
pub use crate::quote_limits::QUOTE_LIFE;
pub use crate::quote_limits::QUOTE_LIFE_MAX;

const AMOUNT_MILLI_SATOSHIS_MIN: u64 =
    crate::quote_limits::AMOUNT_MIN * crate::quote_limits::MILLISATOSHIS_PER_SATOSHI;

const AMOUNT_MILLI_SATOSHIS_MAX: u64 =
    crate::quote_limits::AMOUNT_MAX * crate::quote_limits::MILLISATOSHIS_PER_SATOSHI;

pub const QUOTE_LIFE_MIN: std::time::Duration = std::time::Duration::from_secs(1);

pub const PENDING_SETTLE_AGE: std::time::Duration = std::time::Duration::from_secs(15);

pub const PENDING_SETTLE_BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

pub const FEE_RESERVE_MIN: u64 = 2;

pub const FEE_RESERVE_PERCENT_DIVISOR: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeltLimitsError {
    MinAmountZero,
    MinExceedsMax,
    MaxAmountOverflow,
    QuoteLifeOutOfRange,
    FeeReserveDivisorZero,
    FeeReserveOverflow,
}

impl std::fmt::Display for MeltLimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let base = match self {
            Self::MinAmountZero => crate::quote_limits::QuoteLimitsError::MinAmountZero,
            Self::MinExceedsMax => crate::quote_limits::QuoteLimitsError::MinExceedsMax,
            Self::MaxAmountOverflow => crate::quote_limits::QuoteLimitsError::MaxAmountOverflow,
            Self::QuoteLifeOutOfRange => crate::quote_limits::QuoteLimitsError::QuoteLifeOutOfRange,
            Self::FeeReserveDivisorZero => {
                return formatter.write_str("fee reserve percent divisor must be at least 1");
            },
            Self::FeeReserveOverflow => {
                return write!(
                    formatter,
                    "maximum amount plus fee reserve must not exceed {}",
                    crate::quote_limits::AMOUNT_CAP
                );
            },
        };
        base.format(formatter, QUOTE_LIFE_MIN)
    }
}

impl std::error::Error for MeltLimitsError {}

impl From<crate::quote_limits::QuoteLimitsError> for MeltLimitsError {
    fn from(error: crate::quote_limits::QuoteLimitsError) -> Self {
        match error {
            crate::quote_limits::QuoteLimitsError::MinAmountZero => Self::MinAmountZero,
            crate::quote_limits::QuoteLimitsError::MinExceedsMax => Self::MinExceedsMax,
            crate::quote_limits::QuoteLimitsError::MaxAmountOverflow => Self::MaxAmountOverflow,
            crate::quote_limits::QuoteLimitsError::QuoteLifeOutOfRange => Self::QuoteLifeOutOfRange,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeltLimits {
    base: crate::quote_limits::QuoteLimits,
    fee_reserve_min: u64,
    fee_reserve_percent_divisor: std::num::NonZeroU64,
}

impl MeltLimits {
    pub const DEFAULT: Self = Self {
        base: crate::quote_limits::QuoteLimits::DEFAULT,
        fee_reserve_min: FEE_RESERVE_MIN,
        fee_reserve_percent_divisor: std::num::NonZeroU64::new(FEE_RESERVE_PERCENT_DIVISOR)
            .unwrap(),
    };

    pub fn new(
        min_amount: u64,
        max_amount: u64,
        quote_life: std::time::Duration,
        fee_reserve_min: u64,
        fee_reserve_percent_divisor: u64,
    ) -> Result<Self, MeltLimitsError> {
        let base = crate::quote_limits::QuoteLimits::new(
            min_amount,
            max_amount,
            quote_life,
            QUOTE_LIFE_MIN,
        )?;
        let Some(fee_reserve_percent_divisor) =
            std::num::NonZeroU64::new(fee_reserve_percent_divisor)
        else {
            return Err(MeltLimitsError::FeeReserveDivisorZero);
        };
        let limits = Self { base, fee_reserve_min, fee_reserve_percent_divisor };
        let total_max = max_amount.checked_add(limits.fee_reserve(max_amount));
        if total_max.is_none_or(|total| total > crate::quote_limits::AMOUNT_CAP) {
            return Err(MeltLimitsError::FeeReserveOverflow);
        }
        assert!(limits.fee_reserve(limits.min_amount()) >= 1);
        Ok(limits)
    }

    #[must_use]
    pub const fn min_amount(&self) -> u64 {
        self.base.min_amount()
    }

    #[must_use]
    pub const fn max_amount(&self) -> u64 {
        self.base.max_amount()
    }

    #[must_use]
    pub const fn min_milli_satoshis(&self) -> u64 {
        self.min_amount() * crate::quote_limits::MILLISATOSHIS_PER_SATOSHI
    }

    #[must_use]
    pub const fn max_milli_satoshis(&self) -> u64 {
        self.max_amount() * crate::quote_limits::MILLISATOSHIS_PER_SATOSHI
    }

    #[must_use]
    pub const fn quote_life(&self) -> std::time::Duration {
        self.base.quote_life()
    }

    #[must_use]
    pub const fn fee_reserve_min(&self) -> u64 {
        self.fee_reserve_min
    }

    #[must_use]
    pub const fn fee_reserve_percent_divisor(&self) -> std::num::NonZeroU64 {
        self.fee_reserve_percent_divisor
    }

    #[must_use]
    pub fn fee_reserve(&self, amount: u64) -> u64 {
        let reserve =
            amount.div_ceil(self.fee_reserve_percent_divisor.get()).max(self.fee_reserve_min);
        assert!(reserve >= self.fee_reserve_min);
        if amount >= 1 {
            assert!(reserve >= 1);
        }
        reserve
    }
}

impl Default for MeltLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

const _: () = assert!(AMOUNT_MILLI_SATOSHIS_MIN == 1_000);
const _: () = assert!(AMOUNT_MILLI_SATOSHIS_MAX == 1_000_000_000);
const _: () = assert!(AMOUNT_MILLI_SATOSHIS_MAX <= i64::MAX.cast_unsigned());
const _: () = assert!(QUOTE_LIFE_MIN.as_secs() >= 1);
const _: () = assert!(QUOTE_LIFE_MIN.as_secs() <= crate::quote_limits::QUOTE_LIFE.as_secs());
const _: () = assert!(
    crate::keysets::ARRAY_LENGTH_MAX == 100
        && crate::keysets::ARRAY_LENGTH_MAX_USIZE == 100
        && database::queries::proofs::BATCH_MAX.get() == 100
        && database::queries::melt_quotes::CHANGE_OUTPUTS_MAX == 100
);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE <= cashu::INPUT_FEES_MAX);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE <= cashu::DLEQ_BATCH_MAX);
const _: () = assert!(
    (1_u64 << (crate::keysets::DENOMINATION_COUNT - 1)) == database::queries::DENOMINATION_MAX
);
const _: () = assert!(100_u64.checked_mul(database::queries::DENOMINATION_MAX).is_some());
const _: () = assert!(
    crate::keysets::ARRAY_LENGTH_MAX_USIZE * 2
        <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE
);

type KeysetRowLookupBatch = database::queries::NonEmptyBatch<
    database::types::KeysetRowId,
    { database::queries::keysets::KEYSET_COUNT_MAX_USIZE },
>;

#[must_use]
pub fn fee_reserve(amount: u64) -> u64 {
    MeltLimits::DEFAULT.fee_reserve(amount)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MeltQuoteId(database::types::Uuidv7);

impl std::fmt::Debug for MeltQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MeltQuoteId(..)")
    }
}

impl std::fmt::Display for MeltQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&*self.0, formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMeltQuoteId;

impl std::fmt::Display for InvalidMeltQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not a UUIDv7 melt quote identifier")
    }
}

impl std::error::Error for InvalidMeltQuoteId {}

impl std::str::FromStr for MeltQuoteId {
    type Err = InvalidMeltQuoteId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parsed = uuid::Uuid::parse_str(text).map_err(|_| InvalidMeltQuoteId)?;
        let uuidv7 = database::types::Uuidv7::try_from(parsed).map_err(|_| InvalidMeltQuoteId)?;
        Ok(Self(uuidv7))
    }
}

impl MeltQuoteId {
    #[must_use]
    pub fn digest(self) -> database::queries::mint_quotes::QuoteDigest {
        database::queries::mint_quotes::QuoteDigest::from_uuidv7(self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeltQuoteSnapshot {
    pub quote: database::queries::melt_quotes::MeltQuote,
    pub change: Vec<crate::swap::IssuedSignature>,
}

pub struct MeltQuoteWatch;

impl crate::watch::Watch for MeltQuoteWatch {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("melt-quote");

    type Key = database::queries::mint_quotes::QuoteDigest;

    type Value = MeltQuoteSnapshot;

    fn format_key(key: &Self::Key) -> String {
        key.to_hex()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> Result<crate::watch::Values<Self>, database::Error> {
        assert!(keys.len() <= crate::watch::READ_KEYS_MAX, "{} quote digests", keys.len());
        let quotes = database::queries::melt_quotes::find_by_digests(connection, keys).await?;
        let paid_ids: Vec<database::types::MeltQuoteId> = quotes
            .iter()
            .filter(|quote| quote.paid_at().is_some())
            .map(database::queries::melt_quotes::MeltQuote::id)
            .collect();
        let mut change_by_quote: std::collections::HashMap<i64, Vec<crate::swap::IssuedSignature>> =
            std::collections::HashMap::with_capacity(paid_ids.len());
        let ordered =
            database::queries::blind_signatures::find_by_melt_quotes_ordered(connection, &paid_ids)
                .await?;
        for (quote_id, signature) in ordered {
            change_by_quote
                .entry(*quote_id)
                .or_default()
                .push(crate::swap::IssuedSignature::from_stored(&signature));
        }
        let mut results = Vec::with_capacity(quotes.len());
        for quote in quotes {
            let version = crate::watch::Version::new(u64::from(quote.state_version()));
            let change = change_by_quote.remove(&*quote.id()).unwrap_or_default();
            results.push((
                quote.quote_digest(),
                crate::watch::Versioned { version, value: MeltQuoteSnapshot { quote, change } },
            ));
        }
        Ok(results)
    }

    fn is_last(value: &Self::Value) -> bool {
        value.quote.paid_at().is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PayRequested {
    pub quote_digest_hex: String,
    pub state_version: u32,
}

impl crate::outbox::Message for PayRequested {
    const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("melt-pay-requested");

    const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;

    const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(4);
}

pub const BLANK_OUTPUT_AMOUNT: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlankOutputInput {
    pub keyset_id: cashu::KeysetId,
    pub blinded_message: cashu::Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightningNetwork {
    Mainnet,
    Testnet,
    Regtest,
    Simnet,
    Signet,
}

impl LightningNetwork {
    #[must_use]
    pub fn from_lnd_chain(chain: &str, network: &str) -> Option<Self> {
        if !chain.eq_ignore_ascii_case("bitcoin") {
            return None;
        }
        if network.eq_ignore_ascii_case("mainnet") {
            Some(Self::Mainnet)
        } else if network.eq_ignore_ascii_case("testnet")
            || network.eq_ignore_ascii_case("testnet4")
        {
            Some(Self::Testnet)
        } else if network.eq_ignore_ascii_case("regtest") {
            Some(Self::Regtest)
        } else if network.eq_ignore_ascii_case("simnet") {
            Some(Self::Simnet)
        } else if network.eq_ignore_ascii_case("signet") {
            Some(Self::Signet)
        } else {
            None
        }
    }
}

impl From<lightning_invoice::Currency> for LightningNetwork {
    fn from(currency: lightning_invoice::Currency) -> Self {
        match currency {
            lightning_invoice::Currency::Bitcoin => Self::Mainnet,
            lightning_invoice::Currency::BitcoinTestnet => Self::Testnet,
            lightning_invoice::Currency::Regtest => Self::Regtest,
            lightning_invoice::Currency::Simnet => Self::Simnet,
            lightning_invoice::Currency::Signet => Self::Signet,
        }
    }
}

pub const NODE_PUBKEY_BYTES: usize = cashu::POINT_COMPRESSED_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodePubkey(cashu::Point);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidNodePubkey;

impl std::fmt::Display for InvalidNodePubkey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not a 33-byte compressed secp256k1 public key")
    }
}

impl std::error::Error for InvalidNodePubkey {}

impl NodePubkey {
    pub fn from_bytes(bytes: [u8; NODE_PUBKEY_BYTES]) -> Result<Self, InvalidNodePubkey> {
        cashu::Point::from_compressed_bytes(&bytes).map(Self).map_err(|_| InvalidNodePubkey)
    }

    pub fn from_hex(text: &str) -> Result<Self, InvalidNodePubkey> {
        cashu::Point::from_hex(text).map(Self).map_err(|_| InvalidNodePubkey)
    }

    #[must_use]
    pub fn to_compressed_bytes(self) -> [u8; NODE_PUBKEY_BYTES] {
        self.0.to_compressed_bytes()
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        self.0.to_hex()
    }

    #[must_use]
    pub(crate) const fn into_point(self) -> cashu::Point {
        self.0
    }

    #[must_use]
    pub(crate) const fn from_point(point: cashu::Point) -> Self {
        Self(point)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightningNodeInfo {
    pub network: LightningNetwork,
    pub identity_pubkey: NodePubkey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteOption {
    Amountless { amount_milli_satoshis: u64 },
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum QuoteOutcome {
    Quoted { quote_id: MeltQuoteId, quote: Box<database::queries::melt_quotes::MeltQuote> },
    InvoiceUnreadable,
    WrongNetwork,
    SelfPayment,
    AmountlessNotSupported,
    InvoiceAmountMismatch,
    AmountNotRepresentable,
    AmountOutOfRange,
    Expired,
    AlreadyPending,
    AlreadyPaid,
    MeltDisabled,
}

#[derive(Debug)]
pub enum QuoteError {
    Database(database::Error),
    ParseCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for QuoteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "creating melt quote: {error}"),
            Self::ParseCancelled(error) => {
                write!(formatter, "bolt11 invoice parsing was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for QuoteError {}

struct PreparedMeltQuote {
    amount_positive: database::types::PositiveBigint,
    reserve_non_negative: database::types::NonNegativeBigint,
    melt_request: database::queries::melt_quotes::MeltRequest,
    payment_hash: database::queries::mint_quotes::PaymentHash,
    invoice_expires_at: time::OffsetDateTime,
}

enum PrepareQuoteOutcome {
    Prepared(PreparedMeltQuote),
    Refused(QuoteOutcome),
}

fn prepare_melt_quote(
    unit: database::queries::keysets::MintUnit,
    stored_request: database::queries::mint_quotes::Bolt11Invoice,
    option: Option<QuoteOption>,
    node_info: LightningNodeInfo,
    limits: MeltLimits,
) -> PrepareQuoteOutcome {
    let parsed: lightning_invoice::Bolt11Invoice = match stored_request.as_str().parse() {
        Ok(invoice) => invoice,
        Err(_) => return PrepareQuoteOutcome::Refused(QuoteOutcome::InvoiceUnreadable),
    };
    if LightningNetwork::from(parsed.currency()) != node_info.network {
        return PrepareQuoteOutcome::Refused(QuoteOutcome::WrongNetwork);
    }
    let payee = parsed.payee_pub_key().copied().unwrap_or_else(|| parsed.recover_payee_pub_key());
    if payee.serialize() == node_info.identity_pubkey.to_compressed_bytes() {
        return PrepareQuoteOutcome::Refused(QuoteOutcome::SelfPayment);
    }
    let (amount_satoshis, melt_request) =
        match (stored_request.into_kind(), parsed.amount_milli_satoshis(), option) {
            (
                database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice),
                Some(amount_milli_satoshis),
                None,
            ) => {
                let amount_satoshis =
                    amount_milli_satoshis.div_ceil(crate::quote_limits::MILLISATOSHIS_PER_SATOSHI);
                if !(limits.min_amount()..=limits.max_amount()).contains(&amount_satoshis) {
                    return PrepareQuoteOutcome::Refused(QuoteOutcome::AmountOutOfRange);
                }
                (amount_satoshis, database::queries::melt_quotes::MeltRequest::Fixed(invoice))
            },
            (database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(_), None, None) => {
                return PrepareQuoteOutcome::Refused(QuoteOutcome::AmountlessNotSupported);
            },
            (
                database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(_),
                Some(_),
                Some(QuoteOption::Amountless { .. }),
            ) => {
                return PrepareQuoteOutcome::Refused(QuoteOutcome::InvoiceAmountMismatch);
            },
            (
                database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(invoice),
                None,
                Some(QuoteOption::Amountless { amount_milli_satoshis }),
            ) => match unit {
                database::queries::keysets::MintUnit::Sat => {
                    if !(limits.min_milli_satoshis()..=limits.max_milli_satoshis())
                        .contains(&amount_milli_satoshis)
                    {
                        return PrepareQuoteOutcome::Refused(QuoteOutcome::AmountOutOfRange);
                    }
                    if !amount_milli_satoshis
                        .is_multiple_of(crate::quote_limits::MILLISATOSHIS_PER_SATOSHI)
                    {
                        return PrepareQuoteOutcome::Refused(QuoteOutcome::AmountNotRepresentable);
                    }
                    let amount_satoshis =
                        amount_milli_satoshis / crate::quote_limits::MILLISATOSHIS_PER_SATOSHI;
                    assert_eq!(
                        amount_satoshis * crate::quote_limits::MILLISATOSHIS_PER_SATOSHI,
                        amount_milli_satoshis
                    );
                    assert!((limits.min_amount()..=limits.max_amount()).contains(&amount_satoshis));
                    let amount_milli_satoshis_positive = i64::try_from(amount_milli_satoshis)
                        .ok()
                        .and_then(|value| database::types::PositiveBigint::try_from(value).ok())
                        .unwrap_or_else(|| {
                            unreachable!("MeltLimits max_milli_satoshis fits in PositiveBigint")
                        });
                    (
                        amount_satoshis,
                        database::queries::melt_quotes::MeltRequest::Amountless {
                            invoice,
                            amount_milli_satoshis: amount_milli_satoshis_positive,
                        },
                    )
                },
            },
            (database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(_), None, _)
            | (database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(_), Some(_), _) => {
                unreachable!(
                    "Bolt11Invoice kind agrees with lightning_invoice::Bolt11Invoice amount"
                );
            },
        };
    let amount_positive = i64::try_from(amount_satoshis)
        .ok()
        .and_then(|value| database::types::PositiveBigint::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("MeltLimits amount bounds fit in PositiveBigint"));
    let reserve_satoshis = limits.fee_reserve(amount_satoshis);
    let reserve_non_negative = i64::try_from(reserve_satoshis)
        .ok()
        .and_then(|value| database::types::NonNegativeBigint::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("MeltLimits fee_reserve fits in NonNegativeBigint"));
    let Some(invoice_expires_at) = parse_invoice_expires_at(&parsed) else {
        return PrepareQuoteOutcome::Refused(QuoteOutcome::InvoiceUnreadable);
    };
    let hash_slice: &[u8] = parsed.payment_hash().as_ref();
    let Ok(hash_bytes) = <[u8; database::queries::mint_quotes::DIGEST_BYTES]>::try_from(hash_slice)
    else {
        return PrepareQuoteOutcome::Refused(QuoteOutcome::InvoiceUnreadable);
    };
    let payment_hash = database::queries::mint_quotes::PaymentHash::new(hash_bytes);
    PrepareQuoteOutcome::Prepared(PreparedMeltQuote {
        amount_positive,
        reserve_non_negative,
        melt_request,
        payment_hash,
        invoice_expires_at,
    })
}

#[cfg(any(test, feature = "testing"))]
pub async fn quote(
    database: &database::Pool,
    unit: database::queries::keysets::MintUnit,
    raw_request: String,
    option: Option<QuoteOption>,
    node_info: &LightningNodeInfo,
) -> Result<QuoteOutcome, QuoteError> {
    quote_with_limits(database, unit, raw_request, option, node_info, &MeltLimits::DEFAULT).await
}

pub async fn quote_with_limits(
    database: &database::Pool,
    unit: database::queries::keysets::MintUnit,
    raw_request: String,
    option: Option<QuoteOption>,
    node_info: &LightningNodeInfo,
    limits: &MeltLimits,
) -> Result<QuoteOutcome, QuoteError> {
    let canonical = raw_request.trim().to_ascii_lowercase();
    let Ok(stored_request) = database::queries::mint_quotes::Bolt11Invoice::new(canonical) else {
        return Ok(QuoteOutcome::InvoiceUnreadable);
    };
    let node_info = *node_info;
    let limits = *limits;
    let prepared = crate::admins::off_the_workers(move || {
        prepare_melt_quote(unit, stored_request, option, node_info, limits)
    })
    .await
    .map_err(|cancelled| QuoteError::ParseCancelled(cancelled.0))?;
    let PreparedMeltQuote {
        amount_positive,
        reserve_non_negative,
        melt_request,
        payment_hash,
        invoice_expires_at,
    } = match prepared {
        PrepareQuoteOutcome::Prepared(prepared) => prepared,
        PrepareQuoteOutcome::Refused(outcome) => return Ok(outcome),
    };
    let quote_life = limits.quote_life();

    database
        .write(async move |connection| {
            let controls = database::queries::operational_controls::current(connection).await?;
            if controls.state.melt_disabled {
                return Ok(QuoteOutcome::MeltDisabled);
            }
            let now = connection.now().get();
            if invoice_expires_at <= now {
                return Ok(QuoteOutcome::Expired);
            }
            if let Some(existing) = database::queries::melt_quotes::find_active_by_payment_hash(
                connection,
                payment_hash,
            )
            .await?
            {
                return Ok(if existing.paid_at().is_some() {
                    QuoteOutcome::AlreadyPaid
                } else {
                    QuoteOutcome::AlreadyPending
                });
            }
            let quote_life_end = now + quote_life;
            let expires_at = invoice_expires_at.min(quote_life_end);
            let quote_id = MeltQuoteId(database::types::Uuidv7::new(connection.now()));
            let digest = quote_id.digest();
            let stored = database::queries::melt_quotes::create(
                connection,
                digest,
                unit,
                amount_positive,
                reserve_non_negative,
                &melt_request,
                payment_hash,
                expires_at,
                invoice_expires_at,
            )
            .await?;
            Ok(QuoteOutcome::Quoted { quote_id, quote: Box::new(stored) })
        })
        .await
        .map_err(QuoteError::Database)
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum FindQuoteOutcome {
    Found(Box<MeltQuoteSnapshot>),
    NotFound,
}

pub async fn find_quote(
    database: &database::Pool,
    quote_id: MeltQuoteId,
) -> Result<FindQuoteOutcome, database::Error> {
    let digest = quote_id.digest();
    database
        .read(async move |connection| {
            let Some(quote) =
                database::queries::melt_quotes::find_by_digest(connection, digest).await?
            else {
                return Ok(FindQuoteOutcome::NotFound);
            };
            let change = if quote.paid_at().is_some() {
                database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote.id(),
                )
                .await?
                .iter()
                .map(crate::swap::IssuedSignature::from_stored)
                .collect()
            } else {
                Vec::new()
            };
            Ok(FindQuoteOutcome::Found(Box::new(MeltQuoteSnapshot { quote, change })))
        })
        .await
}

pub async fn watch(
    database: &database::Pool,
    hub: &crate::watch::Hub<MeltQuoteWatch>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
) -> Result<crate::watch::Opened<MeltQuoteWatch>, database::Error> {
    hub.open(database, quote_digest).await
}

pub async fn watch_many(
    database: &database::Pool,
    hub: &crate::watch::Hub<MeltQuoteWatch>,
    quote_digests: crate::watch::KeyBatch<database::queries::mint_quotes::QuoteDigest>,
) -> Result<crate::watch::OpenedMany<MeltQuoteWatch>, database::Error> {
    hub.open_many_subscriber(database, quote_digests).await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum MeltOutcome {
    Sent {
        quote: Box<database::queries::melt_quotes::MeltQuote>,
    },
    Replayed {
        quote: Box<database::queries::melt_quotes::MeltQuote>,
        change: Vec<crate::swap::IssuedSignature>,
    },
    NotFound,
    QuotePending,
    AlreadyPaid,
    Expired,
    EmptyInputs,
    MaxInputsExceeded,
    MaxOutputsExceeded,
    DuplicateInputs,
    DuplicateOutputs,
    UnknownKeyset,
    InactiveKeyset,
    MultipleUnits,
    UnitMismatch,
    Unbalanced,
    ProofVerificationFailed,
    SpendingConditionFailed(cashu::SpendingConditionError),
    AlreadySpent,
    ProofsPending,
    OutputsAlreadySigned,
    OutputsPending,
    MeltDisabled,
}

#[derive(Debug)]
pub enum MeltError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    HashToCurve(cashu::HashToCurveError),
    CryptoCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for MeltError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "melting proofs: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "melt cryptography was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for MeltError {}

struct StagedInput {
    amount: database::queries::Denomination,
    keyset_id: cashu::KeysetId,
    secret: database::queries::proofs::HashedProofSecret,
    signature: cashu::Point,
    witness: Option<database::queries::proofs::ProofWitness>,
}

impl StagedInput {
    fn as_input_to_verify(&self) -> crate::swap::InputToVerify<'_> {
        crate::swap::InputToVerify {
            amount: self.amount,
            keyset_id: self.keyset_id,
            secret: &self.secret,
            signature: self.signature,
            witness: self.witness.as_ref(),
        }
    }
}

pub struct StagedMelt {
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    quote_id_string: String,
    request_digest: database::queries::RequestDigest,
    inputs: crate::swap::SwapBatch<StagedInput>,
    outputs: crate::swap::QueryBatch<BlankOutputInput>,
    input_sum: u64,
}

#[must_use]
pub enum StageOutcome {
    Staged(StagedMelt),
    Refused(MeltOutcome),
}

enum QuoteCheck {
    Unpaid(Box<database::queries::melt_quotes::MeltQuote>),
    Finished(MeltOutcome),
}

struct ResolvedMelt {
    input_keysets: crate::swap::SwapBatch<crate::keysets::CachedKeyset>,
    output_keyset: Option<database::queries::keysets::ActiveKeyset>,
    quote_unit: database::queries::keysets::MintUnit,
    quote_amount: u64,
    quote_fee_reserve: u64,
    balanced: bool,
}

enum PreflightOutcome {
    Ready(ResolvedMelt),
    Finished(MeltOutcome),
}

struct ReservedChangeOutputs {
    keyset: database::queries::keysets::ActiveKeyset,
    outputs: crate::swap::SwapBatch<database::queries::melt_quotes::NewChangeOutput>,
}

struct MeltCommit {
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    request_digest: database::queries::RequestDigest,
    proof_changes: crate::watch::PreparedChanges<crate::swap::QueryBatch<cashu::Point>>,
    quote_unit: database::queries::keysets::MintUnit,
    quote_amount: u64,
    quote_fee_reserve: u64,
    new_pending_proofs: crate::swap::SwapBatch<database::queries::proofs::NewSpentProof>,
    change_outputs: Option<ReservedChangeOutputs>,
}

enum VerifyOutcome {
    Verified(std::sync::Arc<MeltCommit>),
    Refused(MeltOutcome),
}

enum CommitOutcome {
    Outcome(MeltOutcome),
    InactiveOutputKeyset(database::queries::keysets::KeysetIdV2),
}

pub fn stage_melt(
    quote_id: MeltQuoteId,
    inputs: crate::swap::SwapBatch<crate::swap::ProofInput>,
    outputs: crate::swap::QueryBatch<BlankOutputInput>,
) -> Result<StageOutcome, cashu::HashToCurveError> {
    let staged_inputs = crate::swap::try_map_swap_batch(inputs, |input| {
        let secret = database::queries::proofs::HashedProofSecret::new(input.secret)?;
        Ok(StagedInput {
            amount: input.amount,
            keyset_id: input.keyset_id,
            secret,
            signature: input.signature,
            witness: input.witness,
        })
    })?;
    let mut seen_inputs = std::collections::HashSet::with_capacity(staged_inputs.len());
    let mut input_sum: u64 = 0;
    for input in staged_inputs.iter() {
        input_sum = input_sum
            .checked_add(input.amount.get())
            .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
        if !seen_inputs.insert(input.secret.hashed_secret().to_compressed_bytes()) {
            return Ok(StageOutcome::Refused(MeltOutcome::DuplicateInputs));
        }
    }

    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    for output in outputs.iter() {
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return Ok(StageOutcome::Refused(MeltOutcome::DuplicateOutputs));
        }
    }

    assert_eq!(staged_inputs.len(), seen_inputs.len());
    assert_eq!(seen_outputs.len(), outputs.len());
    assert!(input_sum > 0, "every denomination is at least one");

    let quote_digest = quote_id.digest();
    let quote_id_string = quote_id.to_string();
    let request_digest = melt_request_digest(quote_digest, &staged_inputs, &outputs);

    Ok(StageOutcome::Staged(StagedMelt {
        quote_digest,
        quote_id_string,
        request_digest,
        inputs: staged_inputs,
        outputs,
        input_sum,
    }))
}

async fn check_quote_for_melt(
    connection: &mut database::ReadConnection<'_>,
    quote: database::queries::melt_quotes::MeltQuote,
    request_digest: database::queries::RequestDigest,
) -> Result<QuoteCheck, database::Error> {
    match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {
            assert!(
                quote.request_digest().is_none(),
                "SQL enforces melt_quotes_request_digest_pending_or_paid"
            );
        },
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {
            if quote.request_digest() == Some(request_digest) {
                return Ok(QuoteCheck::Finished(MeltOutcome::Sent { quote: Box::new(quote) }));
            }
            return Ok(QuoteCheck::Finished(MeltOutcome::QuotePending));
        },
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            if quote.request_digest() == Some(request_digest) {
                let change = database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote.id(),
                )
                .await?;
                return Ok(QuoteCheck::Finished(MeltOutcome::Replayed {
                    quote: Box::new(quote),
                    change: change.iter().map(crate::swap::IssuedSignature::from_stored).collect(),
                }));
            }
            return Ok(QuoteCheck::Finished(MeltOutcome::AlreadyPaid));
        },
    }
    if quote.expires_at() <= connection.now().get() {
        return Ok(QuoteCheck::Finished(MeltOutcome::Expired));
    }
    Ok(QuoteCheck::Unpaid(Box::new(quote)))
}

async fn melt_preflight(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    controls: &crate::operational_controls::ControlsCache,
    staged: &StagedMelt,
) -> Result<PreflightOutcome, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest(connection, staged.quote_digest).await?
    else {
        return Ok(PreflightOutcome::Finished(MeltOutcome::NotFound));
    };
    assert_eq!(quote.quote_digest(), staged.quote_digest);
    let quote = match check_quote_for_melt(connection, quote, staged.request_digest).await? {
        QuoteCheck::Unpaid(quote) => quote,
        QuoteCheck::Finished(outcome) => return Ok(PreflightOutcome::Finished(outcome)),
    };
    if controls.snapshot().melt_disabled {
        return Ok(PreflightOutcome::Finished(MeltOutcome::MeltDisabled));
    }
    if let Some(active) = database::queries::melt_quotes::find_active_by_payment_hash(
        connection,
        quote.payment_hash(),
    )
    .await?
    {
        assert_eq!(active.payment_hash(), quote.payment_hash());
        assert_ne!(active.id(), quote.id(), "unpaid quote cannot match pending_at IS NOT NULL");
        return Ok(PreflightOutcome::Finished(match active.state() {
            database::queries::melt_quotes::MeltQuoteState::Paid { .. } => MeltOutcome::AlreadyPaid,
            database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {
                MeltOutcome::QuotePending
            },
            database::queries::melt_quotes::MeltQuoteState::Unpaid => {
                unreachable!("find_active_by_payment_hash filters pending_at IS NOT NULL");
            },
        }));
    }

    let mut input_keyset_ids = Vec::with_capacity(staged.inputs.len());
    let mut output_keyset_ids = Vec::with_capacity(staged.outputs.len());
    let mut distinct_keyset_ids = Vec::new();
    let mut seen_keyset_ids = std::collections::HashSet::new();
    for input in staged.inputs.iter() {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(input.keyset_id)
        else {
            return Ok(PreflightOutcome::Finished(MeltOutcome::UnknownKeyset));
        };
        if seen_keyset_ids.insert(keyset_id) {
            distinct_keyset_ids.push(keyset_id);
        }
        input_keyset_ids.push(keyset_id);
    }
    for output in staged.outputs.iter() {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(output.keyset_id)
        else {
            return Ok(PreflightOutcome::Finished(MeltOutcome::UnknownKeyset));
        };
        if seen_keyset_ids.insert(keyset_id) {
            distinct_keyset_ids.push(keyset_id);
        }
        output_keyset_ids.push(keyset_id);
    }
    assert_eq!(input_keyset_ids.len(), staged.inputs.len());
    assert_eq!(output_keyset_ids.len(), staged.outputs.len());
    assert_eq!(distinct_keyset_ids.len(), seen_keyset_ids.len());
    let distinct_keyset_ids = crate::keysets::KeysetLookupBatch::try_from_vec(distinct_keyset_ids)
        .unwrap_or_else(|_| {
            unreachable!("distinct_keyset_ids is non-empty and bounded by 2 * ARRAY_LENGTH_MAX")
        });

    let keysets =
        crate::keysets::resolve_metadata_on_connection(connection, mint_keys, &distinct_keyset_ids)
            .await?;

    let mut input_fees = Vec::with_capacity(staged.inputs.len());
    let mut input_keysets: Vec<crate::keysets::CachedKeyset> =
        Vec::with_capacity(staged.inputs.len());
    for keyset_id in input_keyset_ids {
        let Some(&keyset) = keysets.get(&keyset_id) else {
            return Ok(PreflightOutcome::Finished(MeltOutcome::UnknownKeyset));
        };
        if let Some(first) = input_keysets.first()
            && keyset.unit() != first.unit()
        {
            return Ok(PreflightOutcome::Finished(MeltOutcome::MultipleUnits));
        }
        input_fees.push(keyset.input_fee_parts_per_thousand().get());
        input_keysets.push(keyset);
    }
    let input_keysets = crate::swap::SwapBatch::try_from_vec(input_keysets)
        .unwrap_or_else(|_| unreachable!("input_keysets came from SwapBatch"));
    assert_eq!(input_keysets.len(), staged.inputs.len());
    assert_eq!(input_fees.len(), staged.inputs.len());
    if input_keysets.first().unit() != quote.unit() {
        return Ok(PreflightOutcome::Finished(MeltOutcome::UnitMismatch));
    }

    let mut output_keyset: Option<database::queries::keysets::ActiveKeyset> = None;
    for keyset_id in output_keyset_ids {
        let Some(&keyset) = keysets.get(&keyset_id) else {
            return Ok(PreflightOutcome::Finished(MeltOutcome::UnknownKeyset));
        };
        let crate::keysets::CachedKeyset::Active(active) = keyset else {
            return Ok(PreflightOutcome::Finished(MeltOutcome::InactiveKeyset));
        };
        if let Some(first_active) = output_keyset {
            if active.unit() != first_active.unit() {
                return Ok(PreflightOutcome::Finished(MeltOutcome::MultipleUnits));
            }
            assert_eq!(
                first_active.keyset_id(),
                active.keyset_id(),
                "at most one active keyset per unit"
            );
        } else {
            output_keyset = Some(active);
        }
    }
    assert_eq!(output_keyset.is_some(), !staged.outputs.is_empty());
    if let Some(active) = output_keyset
        && active.unit() != quote.unit()
    {
        return Ok(PreflightOutcome::Finished(MeltOutcome::UnitMismatch));
    }

    let input_fee = cashu::input_fee(&input_fees)
        .unwrap_or_else(|_| unreachable!("inputs bounded by ARRAY_LENGTH_MAX <= INPUT_FEES_MAX"));
    let required = quote
        .amount()
        .checked_add(quote.fee_reserve())
        .and_then(|subtotal| subtotal.checked_add(input_fee));
    let balanced = required.is_some_and(|needed| staged.input_sum >= needed);

    Ok(PreflightOutcome::Ready(ResolvedMelt {
        input_keysets,
        output_keyset,
        quote_unit: quote.unit(),
        quote_amount: quote.amount(),
        quote_fee_reserve: quote.fee_reserve(),
        balanced,
    }))
}

fn verify_spending_conditions_for_melt(
    staged: &StagedMelt,
    now_unix: i64,
) -> Result<(), cashu::SpendingConditionError> {
    assert_ne!(staged.quote_id_string, "");
    let condition_inputs = crate::swap::build_spending_condition_inputs(
        &staged.inputs,
        StagedInput::as_input_to_verify,
    );
    let condition_outputs: Vec<cashu::SpendingConditionOutputInput> = staged
        .outputs
        .iter()
        .map(|output| cashu::SpendingConditionOutputInput {
            amount: BLANK_OUTPUT_AMOUNT,
            blinded_message: output.blinded_message,
        })
        .collect();
    assert_eq!(condition_outputs.len(), staged.outputs.len());
    cashu::verify_spending_conditions(
        &condition_inputs,
        cashu::SpendingConditionOperation::Melt {
            outputs: &condition_outputs,
            quote_id: &staged.quote_id_string,
        },
        now_unix,
    )
}

fn verify_melt(
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedMelt,
    resolved: &ResolvedMelt,
    now_unix: i64,
) -> Result<VerifyOutcome, MeltError> {
    assert_eq!(resolved.input_keysets.len(), staged.inputs.len());
    assert_eq!(resolved.output_keyset.is_some(), !staged.outputs.is_empty());

    let derived_cache = crate::swap::derive_keysets(mint_keys, resolved.input_keysets.iter())
        .map_err(MeltError::Derivation)?;

    let verify_workers = crate::swap::available_batch_workers(staged.inputs.len());
    if !crate::swap::verify_inputs(
        &staged.inputs,
        &resolved.input_keysets,
        &derived_cache,
        verify_workers,
        StagedInput::as_input_to_verify,
    ) {
        return Ok(VerifyOutcome::Refused(MeltOutcome::ProofVerificationFailed));
    }

    if !resolved.balanced {
        return Ok(VerifyOutcome::Refused(MeltOutcome::Unbalanced));
    }

    if let Err(error) = verify_spending_conditions_for_melt(staged, now_unix) {
        return Ok(VerifyOutcome::Refused(MeltOutcome::SpendingConditionFailed(error)));
    }

    let new_pending_proofs = crate::swap::prepare_sorted_spent_proofs(
        &staged.inputs,
        &resolved.input_keysets,
        staged.input_sum,
        StagedInput::as_input_to_verify,
    );

    let hashed_secrets = crate::swap::QueryBatch::try_from_vec(
        staged.inputs.iter().map(|input| input.secret.hashed_secret()).collect(),
    )
    .unwrap_or_else(|_| unreachable!("staged inputs came from a SwapBatch"));
    assert_eq!(hashed_secrets.len(), staged.inputs.len());
    let proof_changes =
        crate::watch::PreparedChanges::new::<crate::swap::ProofStateWatch>(hashed_secrets);

    let change_outputs = resolved.output_keyset.map(|keyset| {
        let mut outputs = Vec::with_capacity(staged.outputs.len());
        for (index, output) in staged.outputs.iter().enumerate() {
            let slot = u16::try_from(index + 1)
                .unwrap_or_else(|_| unreachable!("outputs length <= 100 fits in u16"));
            outputs.push(database::queries::melt_quotes::NewChangeOutput {
                slot,
                blinded_message: output.blinded_message,
                keyset_row_id: keyset.id(),
            });
        }
        let mut outputs = crate::swap::SwapBatch::try_from_vec(outputs).unwrap_or_else(|_| {
            unreachable!("output_keyset is Some iff staged.outputs is non-empty")
        });
        outputs.sort_unstable_by_key(|output| output.blinded_message.to_compressed_bytes());
        assert_eq!(outputs.len(), staged.outputs.len());
        assert!(outputs.windows(2).all(|pair| {
            pair[0].blinded_message.to_compressed_bytes()
                < pair[1].blinded_message.to_compressed_bytes()
        }));
        ReservedChangeOutputs { keyset, outputs }
    });

    Ok(VerifyOutcome::Verified(std::sync::Arc::new(MeltCommit {
        quote_digest: staged.quote_digest,
        request_digest: staged.request_digest,
        proof_changes,
        quote_unit: resolved.quote_unit,
        quote_amount: resolved.quote_amount,
        quote_fee_reserve: resolved.quote_fee_reserve,
        new_pending_proofs,
        change_outputs,
    })))
}

#[cfg(any(test, feature = "testing"))]
pub async fn melt(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    quote_id: MeltQuoteId,
    inputs: Vec<crate::swap::ProofInput>,
    outputs: Vec<BlankOutputInput>,
) -> Result<MeltOutcome, MeltError> {
    if inputs.is_empty() {
        return Ok(MeltOutcome::EmptyInputs);
    }
    let Ok(inputs) = crate::swap::SwapBatch::try_from_vec(inputs) else {
        return Ok(MeltOutcome::MaxInputsExceeded);
    };
    let Ok(outputs) = crate::swap::QueryBatch::try_from_vec(outputs) else {
        return Ok(MeltOutcome::MaxOutputsExceeded);
    };

    let controls = crate::operational_controls::ControlsCache::default();
    melt_batched(database, mint_keys, &controls, quote_id, inputs, outputs).await
}

#[cfg(any(test, feature = "testing"))]
pub async fn melt_batched(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    controls: &crate::operational_controls::ControlsCache,
    quote_id: MeltQuoteId,
    inputs: crate::swap::SwapBatch<crate::swap::ProofInput>,
    outputs: crate::swap::QueryBatch<BlankOutputInput>,
) -> Result<MeltOutcome, MeltError> {
    let staged = crate::admins::off_the_workers(move || stage_melt(quote_id, inputs, outputs))
        .await
        .map_err(|cancelled| MeltError::CryptoCancelled(cancelled.0))?
        .map_err(MeltError::HashToCurve)?;
    match staged {
        StageOutcome::Staged(staged) => melt_staged(database, mint_keys, controls, staged).await,
        StageOutcome::Refused(outcome) => Ok(outcome),
    }
}

pub async fn melt_staged(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    controls: &crate::operational_controls::ControlsCache,
    staged: StagedMelt,
) -> Result<MeltOutcome, MeltError> {
    assert!(staged.input_sum > 0);
    let staged = std::sync::Arc::new(staged);

    let keys_for_preflight = std::sync::Arc::clone(mint_keys);
    let staged_for_preflight = std::sync::Arc::clone(&staged);
    let controls_for_preflight = controls.clone();
    let preflight = database
        .read(async move |connection| {
            melt_preflight(
                connection,
                &keys_for_preflight,
                &controls_for_preflight,
                &staged_for_preflight,
            )
            .await
        })
        .await
        .map_err(MeltError::Database)?;
    let resolved = match preflight {
        PreflightOutcome::Ready(resolved) => resolved,
        PreflightOutcome::Finished(outcome) => return Ok(outcome),
    };

    let now_unix = database.now().get().unix_timestamp();
    let keys_for_verify = std::sync::Arc::clone(mint_keys);
    let verified = crate::admins::off_the_workers(move || {
        verify_melt(&keys_for_verify, &staged, &resolved, now_unix)
    })
    .await
    .map_err(|cancelled| MeltError::CryptoCancelled(cancelled.0))??;
    let commit = match verified {
        VerifyOutcome::Verified(commit) => commit,
        VerifyOutcome::Refused(refused) => return Ok(refused),
    };

    let quote_digest = commit.quote_digest;
    let request_digest = commit.request_digest;
    let commit_for_write = std::sync::Arc::clone(&commit);
    let written = database
        .write(async move |connection| melt_commit(connection, &commit_for_write).await)
        .await;

    let outcome = match written {
        Ok(outcome) => outcome,
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT) => {
                let conflict = database
                    .read(async move |connection| {
                        if let Some(replayed) =
                            try_melt_replay(connection, quote_digest, request_digest).await?
                        {
                            return Ok(replayed);
                        }
                        let existing = database::queries::proofs::find_states_by_hashed_secrets(
                            connection,
                            commit.proof_changes.keys(),
                        )
                        .await?;
                        let any_spent = existing.iter().any(|proof| {
                            matches!(
                                proof.state(),
                                database::queries::proofs::ProofState::Spent { .. }
                            )
                        });
                        if any_spent {
                            Ok(MeltOutcome::AlreadySpent)
                        } else {
                            Ok(MeltOutcome::ProofsPending)
                        }
                    })
                    .await
                    .map_err(MeltError::Database)?;
                return Ok(conflict);
            },
            Some(database::queries::melt_quotes::ACTIVE_PAYMENT_HASH_CONSTRAINT) => {
                let conflict = database
                    .read(async move |connection| {
                        if let Some(replayed) =
                            try_melt_replay(connection, quote_digest, request_digest).await?
                        {
                            return Ok(replayed);
                        }
                        let Some(quote) = database::queries::melt_quotes::find_by_digest(
                            connection,
                            quote_digest,
                        )
                        .await?
                        else {
                            return Ok(MeltOutcome::NotFound);
                        };
                        let Some(active) =
                            database::queries::melt_quotes::find_active_by_payment_hash(
                                connection,
                                quote.payment_hash(),
                            )
                            .await?
                        else {
                            return Ok(MeltOutcome::QuotePending);
                        };
                        if active.paid_at().is_some() {
                            Ok(MeltOutcome::AlreadyPaid)
                        } else {
                            Ok(MeltOutcome::QuotePending)
                        }
                    })
                    .await
                    .map_err(MeltError::Database)?;
                return Ok(conflict);
            },
            Some(database::queries::blind_signatures::BLINDED_MESSAGES_PRIMARY_KEY_CONSTRAINT) => {
                let change = commit.change_outputs.as_ref().unwrap_or_else(|| {
                    unreachable!("only change outputs reserve blinded messages")
                });
                let blinded_messages = crate::swap::QueryBatch::try_from_vec(
                    change.outputs.iter().map(|output| output.blinded_message).collect(),
                )
                .unwrap_or_else(|_| unreachable!("change outputs came from a SwapBatch"));
                let conflict = database
                    .read(async move |connection| {
                        if let Some(replayed) =
                            try_melt_replay(connection, quote_digest, request_digest).await?
                        {
                            return Ok(replayed);
                        }
                        let existing_signatures =
                            database::queries::blind_signatures::find_by_blinded_messages(
                                connection,
                                &blinded_messages,
                            )
                            .await?;
                        if existing_signatures.is_empty() {
                            Ok(MeltOutcome::OutputsPending)
                        } else {
                            Ok(MeltOutcome::OutputsAlreadySigned)
                        }
                    })
                    .await
                    .map_err(MeltError::Database)?;
                return Ok(conflict);
            },
            _ => return Err(MeltError::Database(error)),
        },
    };

    match outcome {
        CommitOutcome::Outcome(result) => Ok(result),
        CommitOutcome::InactiveOutputKeyset(keyset_id) => {
            mint_keys.mark_inactive_metadata(keyset_id);
            Ok(MeltOutcome::InactiveKeyset)
        },
    }
}

async fn try_melt_replay(
    connection: &mut database::ReadConnection<'_>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    request_digest: database::queries::RequestDigest,
) -> Result<Option<MeltOutcome>, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest(connection, quote_digest).await?
    else {
        return Ok(None);
    };
    if quote.request_digest() != Some(request_digest) {
        return Ok(None);
    }
    if quote.paid_at().is_some() {
        let change =
            database::queries::blind_signatures::find_by_melt_quote_ordered(connection, quote.id())
                .await?;
        return Ok(Some(MeltOutcome::Replayed {
            quote: Box::new(quote),
            change: change.iter().map(crate::swap::IssuedSignature::from_stored).collect(),
        }));
    }
    if quote.pending_at().is_some() {
        return Ok(Some(MeltOutcome::Sent { quote: Box::new(quote) }));
    }
    Ok(None)
}

async fn melt_commit(
    connection: &mut database::WriteConnection<'_>,
    commit: &MeltCommit,
) -> Result<CommitOutcome, database::Error> {
    assert_eq!(commit.new_pending_proofs.len(), commit.proof_changes.keys().len());
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest_for_update(connection, commit.quote_digest)
            .await?
    else {
        return Ok(CommitOutcome::Outcome(MeltOutcome::NotFound));
    };
    assert_eq!(quote.quote_digest(), commit.quote_digest);
    let quote = match check_quote_for_melt(connection, quote, commit.request_digest).await? {
        QuoteCheck::Unpaid(quote) => quote,
        QuoteCheck::Finished(outcome) => return Ok(CommitOutcome::Outcome(outcome)),
    };
    let controls = database::queries::operational_controls::current(connection).await?;
    if controls.state.melt_disabled {
        return Ok(CommitOutcome::Outcome(MeltOutcome::MeltDisabled));
    }
    assert_eq!(quote.unit(), commit.quote_unit);
    assert_eq!(quote.amount(), commit.quote_amount);
    assert_eq!(quote.fee_reserve(), commit.quote_fee_reserve);

    if let Some(change) = &commit.change_outputs
        && !database::queries::keysets::is_active(connection, change.keyset.id()).await?
    {
        return Ok(CommitOutcome::InactiveOutputKeyset(change.keyset.keyset_id()));
    }
    let next_state_version = quote
        .state_version()
        .checked_add(1)
        .unwrap_or_else(|| unreachable!("state_version fits in u32"));
    let outgoing = crate::outbox::Outgoing::new(&PayRequested {
        quote_digest_hex: commit.quote_digest.to_hex(),
        state_version: next_state_version,
    })
    .unwrap_or_else(|error| unreachable!("PayRequested is small valid JSON: {error}"));
    let pay_message_id = crate::outbox::send(connection, &outgoing).await?;
    let pending_quote = database::queries::melt_quotes::mark_pending(
        connection,
        &quote,
        pay_message_id,
        Some(commit.request_digest),
    )
    .await?
    .unwrap_or_else(|| unreachable!("FOR UPDATE lock holds unpaid quote at state_version"));
    assert_eq!(pending_quote.state_version(), next_state_version);
    assert_eq!(pending_quote.request_digest(), Some(commit.request_digest));
    database::queries::proofs::insert_pending(
        connection,
        pending_quote.id(),
        &commit.new_pending_proofs,
    )
    .await?;
    database::queries::proofs::bump_state_versions(connection, commit.proof_changes.keys()).await?;
    commit.proof_changes.notify(connection).await?;
    if let Some(change) = &commit.change_outputs {
        database::queries::melt_quotes::insert_change_outputs(
            connection,
            pending_quote.id(),
            &change.outputs,
        )
        .await?;
    }
    crate::watch::changed::<MeltQuoteWatch>(connection, &commit.quote_digest).await?;

    Ok(CommitOutcome::Outcome(MeltOutcome::Sent { quote: Box::new(pending_quote) }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPayment {
    pub request: database::queries::melt_quotes::MeltRequest,
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
    pub fee_reserve: u64,
    pub state_version: u32,
}

fn parse_invoice_expires_at(
    parsed: &lightning_invoice::Bolt11Invoice,
) -> Option<time::OffsetDateTime> {
    let expires_since_epoch = parsed.expires_at()?;
    let expiry_seconds = i64::try_from(expires_since_epoch.as_secs()).ok()?;
    time::OffsetDateTime::from_unix_timestamp(expiry_seconds).ok()
}

fn invoice_expires_at(
    request: &database::queries::melt_quotes::MeltRequest,
) -> Option<time::OffsetDateTime> {
    let parsed: lightning_invoice::Bolt11Invoice = request.as_str().parse().ok()?;
    parse_invoice_expires_at(&parsed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum PendingPaymentOutcome {
    Pending { payment: PendingPayment, invoice_expired_for: Option<std::time::Duration> },
    NotPending,
    NotFound,
}

#[derive(Debug)]
pub enum PendingPaymentError {
    Database(database::Error),
    ParseCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for PendingPaymentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "reading pending melt payment: {error}"),
            Self::ParseCancelled(error) => {
                write!(formatter, "bolt11 invoice parsing was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for PendingPaymentError {}

enum PendingPaymentLookup {
    Pending {
        payment: PendingPayment,
        invoice_expires_at: Option<time::OffsetDateTime>,
        now: time::OffsetDateTime,
    },
    NotPending,
    NotFound,
}

pub async fn pending_payment(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
) -> Result<PendingPaymentOutcome, PendingPaymentError> {
    let lookup = database
        .read(async move |connection| {
            let now = connection.now().get();
            let Some(quote) =
                database::queries::melt_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(PendingPaymentLookup::NotFound);
            };
            let database::queries::melt_quotes::MeltQuoteState::Pending { .. } = quote.state()
            else {
                return Ok(PendingPaymentLookup::NotPending);
            };
            if quote.state_version() != expected_state_version {
                return Ok(PendingPaymentLookup::NotPending);
            }
            Ok(PendingPaymentLookup::Pending {
                payment: PendingPayment {
                    request: quote.melt_request().clone(),
                    payment_hash: quote.payment_hash(),
                    fee_reserve: quote.fee_reserve(),
                    state_version: quote.state_version(),
                },
                invoice_expires_at: quote.invoice_expires_at(),
                now,
            })
        })
        .await
        .map_err(PendingPaymentError::Database)?;
    Ok(match lookup {
        PendingPaymentLookup::Pending { payment, invoice_expires_at: Some(expires_at), now } => {
            let invoice_expired_for = std::time::Duration::try_from(now - expires_at).ok();
            PendingPaymentOutcome::Pending { payment, invoice_expired_for }
        },
        PendingPaymentLookup::Pending { payment, invoice_expires_at: None, now } => {
            let request = payment.request.clone();
            let expires_at = crate::admins::off_the_workers(move || invoice_expires_at(&request))
                .await
                .map_err(|cancelled| PendingPaymentError::ParseCancelled(cancelled.0))?;
            let invoice_expired_for = expires_at
                .and_then(|expires_at| std::time::Duration::try_from(now - expires_at).ok());
            PendingPaymentOutcome::Pending { payment, invoice_expired_for }
        },
        PendingPaymentLookup::NotPending => PendingPaymentOutcome::NotPending,
        PendingPaymentLookup::NotFound => PendingPaymentOutcome::NotFound,
    })
}

pub async fn stale_pending_melts(
    database: &database::Pool,
    minimum_age: std::time::Duration,
    after: Option<database::queries::melt_quotes::PendingMeltCursor>,
    limit: std::num::NonZeroU16,
) -> Result<PendingMeltsPage, database::Error> {
    database
        .read(async move |connection| {
            let before = connection.now().get() - minimum_age;
            let page = database::queries::melt_quotes::list_pending_older_than(
                connection, before, after, limit,
            )
            .await?;
            pending_melts_page(connection, page).await
        })
        .await
}

const _: () = assert!(
    database::queries::melt_quotes::BATCH_MAX.get()
        <= database::queries::outbox::MESSAGE_STATES_MAX.get()
);

fn pending_melt_cursor(
    quote: &database::queries::melt_quotes::PendingMeltQuote,
) -> database::queries::melt_quotes::PendingMeltCursor {
    let id = database::types::PositiveBigint::try_from(*quote.id())
        .unwrap_or_else(|_| unreachable!("identity id is positive"));
    database::queries::melt_quotes::PendingMeltCursor { pending_at: quote.pending_at(), id }
}

async fn pending_melts_page(
    connection: &mut database::ReadConnection<'_>,
    page: database::Page<database::queries::melt_quotes::PendingMeltQuote>,
) -> Result<PendingMeltsPage, database::Error> {
    let next_after = page.more_after().map(pending_melt_cursor);
    let melts = pending_with_outbox(connection, page.into_rows()).await?;
    Ok(PendingMeltsPage { melts, next_after })
}

async fn pending_with_outbox(
    connection: &mut database::ReadConnection<'_>,
    quotes: Vec<database::queries::melt_quotes::PendingMeltQuote>,
) -> Result<Vec<PendingMelt>, database::Error> {
    let pay_message_ids: Vec<database::queries::outbox::MessageId> = quotes
        .iter()
        .map(database::queries::melt_quotes::PendingMeltQuote::pay_message_id)
        .collect();
    let outbox_states =
        database::queries::outbox::message_states(connection, &pay_message_ids).await?;
    let melts = quotes
        .into_iter()
        .map(|quote| {
            let outbox_state = outbox_states
                .get(&quote.pay_message_id())
                .copied()
                .unwrap_or_else(|| unreachable!("message_states returns every requested"));
            PendingMelt { quote, outbox_state }
        })
        .collect();
    Ok(melts)
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum SettleOutcome {
    Settled { quote: Box<database::queries::melt_quotes::MeltQuote>, change_count: usize },
    AlreadySettled,
    NotPending,
    NotFound,
    PreimageMismatch,
}

#[derive(Debug)]
pub enum SettleError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
    CryptoCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for SettleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "settling melt quote: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "melt settlement cryptography was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for SettleError {}

struct ChangeOutputToSign {
    keyset: crate::keysets::CachedKeyset,
    output: database::queries::melt_quotes::StoredChangeOutput,
    denomination: database::queries::Denomination,
}

enum ChangePlan {
    None,
    UnusedOnly {
        blank_outputs_count: std::num::NonZeroUsize,
    },
    Sign {
        blank_outputs_count: std::num::NonZeroUsize,
        outputs: crate::swap::SwapBatch<ChangeOutputToSign>,
    },
}

struct Settlement<Change> {
    quote_id: database::types::MeltQuoteId,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: database::types::NonNegativeBigint,
    expected_state_version: u32,
    latest_seen_at: time::OffsetDateTime,
    spent_hashed_secrets: crate::swap::SwapBatch<cashu::Point>,
    change: Change,
}

enum SettlePreflight {
    Ready(Settlement<ChangePlan>),
    Early(SettleOutcome),
}

enum SignChangeError {
    Cancelled(tokio::task::JoinError),
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
}

impl From<SignChangeError> for SettleError {
    fn from(error: SignChangeError) -> Self {
        match error {
            SignChangeError::Derivation(error) => Self::Derivation(error),
            SignChangeError::Dleq(error) => Self::Dleq(error),
            SignChangeError::Cancelled(error) => Self::CryptoCancelled(error),
        }
    }
}

enum ChangeCommit {
    None,
    UnusedOnly {
        blank_outputs_count: std::num::NonZeroUsize,
    },
    Signed {
        blank_outputs_count: std::num::NonZeroUsize,
        signatures: crate::swap::SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    },
}

impl ChangeCommit {
    fn change_count(&self) -> usize {
        match self {
            Self::None | Self::UnusedOnly { .. } => 0,
            Self::Signed { signatures, .. } => signatures.len(),
        }
    }
}

pub async fn settled(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: u64,
) -> Result<SettleOutcome, SettleError> {
    let keys_for_preflight = std::sync::Arc::clone(mint_keys);
    let preflight = database
        .read(async move |connection| {
            settle_preflight(
                connection,
                &keys_for_preflight,
                quote_digest,
                preimage,
                fee_paid_satoshis,
            )
            .await
        })
        .await
        .map_err(SettleError::Database)?;

    let plan = match preflight {
        SettlePreflight::Ready(plan) => plan,
        SettlePreflight::Early(outcome) => return Ok(outcome),
    };
    let commit = prepare_settle_commit(mint_keys, plan).await.map_err(SettleError::from)?;
    let expected_change_count = commit.change.change_count();
    let outcome = database
        .write(async move |connection| settle_commit(connection, &commit).await)
        .await
        .map_err(SettleError::Database)?;
    if let SettleOutcome::Settled { ref quote, change_count } = outcome {
        assert_eq!(change_count, expected_change_count);
        assert!(matches!(
            quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));
    }
    Ok(outcome)
}

async fn resolve_keyset_metadata_by_row_ids(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    pending_proofs: &[database::queries::proofs::StoredProof],
    blank_outputs: &[database::queries::melt_quotes::StoredChangeOutput],
) -> Result<
    std::collections::HashMap<database::types::KeysetRowId, crate::keysets::CachedKeyset>,
    database::Error,
> {
    assert!(!pending_proofs.is_empty(), "a pending melt quote always holds its pending proofs");
    assert!(pending_proofs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    assert!(blank_outputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let mut seen_row_ids = std::collections::HashSet::new();
    let mut needed_row_ids = Vec::new();
    for proof in pending_proofs {
        let row_id = proof.keyset_row_id();
        if seen_row_ids.insert(row_id) {
            needed_row_ids.push(row_id);
        }
    }
    for output in blank_outputs {
        let row_id = output.keyset_row_id();
        if seen_row_ids.insert(row_id) {
            needed_row_ids.push(row_id);
        }
    }
    assert_ne!(needed_row_ids, Vec::new());
    assert_eq!(needed_row_ids.len(), seen_row_ids.len());
    let (cached_by_row_id, missing_row_ids) = mint_keys.cached_metadata_by_row_ids(&needed_row_ids);
    let Ok(missing) = KeysetRowLookupBatch::try_from_vec(missing_row_ids) else {
        assert_eq!(cached_by_row_id.len(), needed_row_ids.len());
        return Ok(cached_by_row_id);
    };
    let loaded = database::queries::keysets::find_by_ids(connection, &missing).await?;
    assert_eq!(
        loaded.len(),
        missing.len(),
        "FK enforces every proof and blank output keyset exists"
    );
    mint_keys.cache_metadata(&loaded);
    let (refreshed, remaining) = mint_keys.cached_metadata_by_row_ids(&needed_row_ids);
    assert!(remaining.is_empty(), "FK enforces every proof and blank output keyset exists");
    assert_eq!(refreshed.len(), needed_row_ids.len());
    Ok(refreshed)
}

async fn settle_preflight(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: u64,
) -> Result<SettlePreflight, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest(connection, quote_digest).await?
    else {
        return Ok(SettlePreflight::Early(SettleOutcome::NotFound));
    };
    assert_eq!(quote.quote_digest(), quote_digest);
    match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {},
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            return Ok(SettlePreflight::Early(SettleOutcome::AlreadySettled));
        },
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {
            return Ok(SettlePreflight::Early(SettleOutcome::NotPending));
        },
    }
    if !preimage.matches(quote.payment_hash()) {
        return Ok(SettlePreflight::Early(SettleOutcome::PreimageMismatch));
    }
    let fee_paid_satoshis = i64::try_from(fee_paid_satoshis)
        .ok()
        .and_then(|value| database::types::NonNegativeBigint::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("fee_paid_satoshis fits in NonNegativeBigint"));
    let plan =
        settle_plan_for_loaded_quote(connection, mint_keys, &quote, preimage, fee_paid_satoshis)
            .await?;
    Ok(SettlePreflight::Ready(plan))
}

async fn settle_plan_for_loaded_quote(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    quote: &database::queries::melt_quotes::MeltQuote,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: database::types::NonNegativeBigint,
) -> Result<Settlement<ChangePlan>, database::Error> {
    assert!(quote.pay_message_id().is_some());
    assert!(preimage.matches(quote.payment_hash()));
    let pending_proofs =
        database::queries::proofs::find_by_melt_quote(connection, quote.id()).await?;
    assert!(!pending_proofs.is_empty(), "a pending melt quote always holds its pending proofs");
    let blank_outputs =
        database::queries::melt_quotes::find_change_outputs_by_melt_quote(connection, quote.id())
            .await?;
    for (index, output) in blank_outputs.iter().enumerate() {
        assert_eq!(
            usize::from(output.slot()),
            index + 1,
            "melt_change_outputs slots are contiguous and 1-based"
        );
    }
    let by_row_id =
        resolve_keyset_metadata_by_row_ids(connection, mint_keys, &pending_proofs, &blank_outputs)
            .await?;

    let mut input_total: u64 = 0;
    let mut input_fees = Vec::with_capacity(pending_proofs.len());
    let mut latest_seen_at = pending_proofs[0].seen_at();
    let mut spent_hashed_secrets = Vec::with_capacity(pending_proofs.len());
    for proof in &pending_proofs {
        assert!(
            matches!(proof.state(), database::queries::proofs::ProofState::Pending),
            "a pending melt quote holds only pending proofs"
        );
        input_total = input_total
            .checked_add(proof.amount().get())
            .unwrap_or_else(|| unreachable!("stored pending proof sum fits in u64"));
        let keyset = by_row_id
            .get(&proof.keyset_row_id())
            .unwrap_or_else(|| unreachable!("FK enforces proof keyset exists"));
        assert_eq!(keyset.id(), proof.keyset_row_id());
        input_fees.push(keyset.input_fee_parts_per_thousand().get());
        latest_seen_at = latest_seen_at.max(proof.seen_at());
        spent_hashed_secrets.push(proof.hashed_secret());
    }
    assert_eq!(spent_hashed_secrets.len(), pending_proofs.len());
    let spent_hashed_secrets = crate::swap::SwapBatch::try_from_vec(spent_hashed_secrets)
        .unwrap_or_else(|_| unreachable!("pending_proofs is non-empty and <= BATCH_MAX"));
    let input_fee = cashu::input_fee(&input_fees)
        .unwrap_or_else(|_| unreachable!("stored input fee sum fits in u64"));

    let change_satoshis = input_total
        .saturating_sub(input_fee)
        .saturating_sub(quote.amount())
        .saturating_sub((*fee_paid_satoshis).unsigned_abs());

    let parts = decompose_change(change_satoshis);
    let skip = parts.len().saturating_sub(blank_outputs.len());
    let mut change_to_sign = Vec::with_capacity(blank_outputs.len().min(parts.len()));
    for (output, amount) in blank_outputs.iter().zip(parts.into_iter().skip(skip)) {
        let keyset = *by_row_id
            .get(&output.keyset_row_id())
            .unwrap_or_else(|| unreachable!("FK enforces blank output keyset exists"));
        assert_eq!(keyset.id(), output.keyset_row_id());
        let denomination = database::queries::Denomination::new(amount)
            .unwrap_or_else(|_| unreachable!("decompose_change yields denominations"));
        change_to_sign.push(ChangeOutputToSign { keyset, output: *output, denomination });
    }
    assert!(change_to_sign.len() <= blank_outputs.len());

    let change = match std::num::NonZeroUsize::new(blank_outputs.len()) {
        None => {
            assert!(change_to_sign.is_empty());
            ChangePlan::None
        },
        Some(blank_outputs_count) => {
            assert!(
                blank_outputs_count.get()
                    <= usize::from(database::queries::melt_quotes::CHANGE_OUTPUTS_MAX)
            );
            match crate::swap::SwapBatch::try_from_vec(change_to_sign) {
                Ok(outputs) => {
                    assert!(outputs.len() <= blank_outputs_count.get());
                    ChangePlan::Sign { blank_outputs_count, outputs }
                },
                Err(database::queries::NonEmptyBatchError::Empty) => {
                    ChangePlan::UnusedOnly { blank_outputs_count }
                },
                Err(database::queries::NonEmptyBatchError::TooLarge { .. }) => {
                    unreachable!("change_to_sign is bounded by blank_outputs <= CHANGE_OUTPUTS_MAX")
                },
            }
        },
    };

    Ok(Settlement {
        quote_id: quote.id(),
        quote_digest: quote.quote_digest(),
        preimage,
        fee_paid_satoshis,
        expected_state_version: quote.state_version(),
        latest_seen_at,
        spent_hashed_secrets,
        change,
    })
}

async fn prepare_settle_commit(
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    plan: Settlement<ChangePlan>,
) -> Result<Settlement<ChangeCommit>, SignChangeError> {
    let Settlement {
        quote_id,
        quote_digest,
        preimage,
        fee_paid_satoshis,
        expected_state_version,
        latest_seen_at,
        spent_hashed_secrets,
        change,
    } = plan;
    let change = match change {
        ChangePlan::None => ChangeCommit::None,
        ChangePlan::UnusedOnly { blank_outputs_count } => {
            ChangeCommit::UnusedOnly { blank_outputs_count }
        },
        ChangePlan::Sign { blank_outputs_count, outputs } => {
            let expected_count = outputs.len();
            assert!(expected_count <= blank_outputs_count.get());
            let keys = std::sync::Arc::clone(mint_keys);
            let signatures =
                crate::admins::off_the_workers(move || sign_change_outputs(&keys, &outputs))
                    .await
                    .map_err(|cancelled| SignChangeError::Cancelled(cancelled.0))??;
            assert_eq!(signatures.len(), expected_count);
            ChangeCommit::Signed { blank_outputs_count, signatures }
        },
    };
    Ok(Settlement {
        quote_id,
        quote_digest,
        preimage,
        fee_paid_satoshis,
        expected_state_version,
        latest_seen_at,
        spent_hashed_secrets,
        change,
    })
}

fn sign_change_chunk(
    change_to_sign: &[ChangeOutputToSign],
    derived_cache: &crate::swap::DerivedKeysetCache,
) -> Result<Vec<database::queries::blind_signatures::NewBlindSignature>, cashu::DleqError> {
    assert!(!change_to_sign.is_empty());
    assert!(change_to_sign.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let mut batch_inputs = Vec::with_capacity(change_to_sign.len());
    for item in change_to_sign {
        assert_eq!(item.keyset.id(), item.output.keyset_row_id());
        let derived = &derived_cache[&item.keyset.keyset_id()];
        batch_inputs.push((derived.keypair(item.denomination), item.output.blinded_message()));
    }
    assert_eq!(batch_inputs.len(), change_to_sign.len());
    let signed_batch = cashu::sign_with_dleq_batch(&batch_inputs)?;
    assert_eq!(signed_batch.len(), change_to_sign.len());
    let mut signatures = Vec::with_capacity(change_to_sign.len());
    for (item, signed) in change_to_sign.iter().zip(signed_batch) {
        signatures.push(database::queries::blind_signatures::NewBlindSignature::for_melt_change(
            &item.output,
            item.denomination,
            signed,
        ));
    }
    assert_eq!(signatures.len(), change_to_sign.len());
    Ok(signatures)
}

fn sign_change_outputs(
    mint_keys: &crate::keysets::MintKeys,
    change_to_sign: &crate::swap::SwapBatch<ChangeOutputToSign>,
) -> Result<
    crate::swap::SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    SignChangeError,
> {
    let expected_count = change_to_sign.len();
    let derived_cache =
        crate::swap::derive_keysets(mint_keys, change_to_sign.iter().map(|item| &item.keyset))
            .map_err(SignChangeError::Derivation)?;

    let chunk_results = crate::swap::run_batch_chunks(
        expected_count,
        crate::swap::available_batch_workers(expected_count),
        |chunk_size| change_to_sign.chunks(chunk_size),
        |chunk| sign_change_chunk(chunk, &derived_cache),
    );
    let mut change_signatures = Vec::with_capacity(expected_count);
    for chunk in chunk_results {
        change_signatures.extend(chunk.map_err(SignChangeError::Dleq)?);
    }
    let mut change_signatures = crate::swap::SwapBatch::try_from_vec(change_signatures)
        .unwrap_or_else(|_| unreachable!("change_signatures came from SwapBatch"));
    crate::swap::sort_and_verify_blind_signatures(&mut change_signatures, expected_count);
    Ok(change_signatures)
}

async fn settle_commit(
    connection: &mut database::WriteConnection<'_>,
    commit: &Settlement<ChangeCommit>,
) -> Result<SettleOutcome, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest_for_update(connection, commit.quote_digest)
            .await?
    else {
        return Ok(SettleOutcome::NotFound);
    };
    match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {
            if quote.state_version() != commit.expected_state_version {
                return Ok(SettleOutcome::NotPending);
            }
        },
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            return Ok(SettleOutcome::AlreadySettled);
        },
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {
            return Ok(SettleOutcome::NotPending);
        },
    }
    let (quote, change_count) = settle_commit_loaded(connection, quote, commit).await?;
    Ok(SettleOutcome::Settled { quote, change_count })
}

async fn settle_commit_loaded(
    connection: &mut database::WriteConnection<'_>,
    quote: database::queries::melt_quotes::MeltQuote,
    commit: &Settlement<ChangeCommit>,
) -> Result<(Box<database::queries::melt_quotes::MeltQuote>, usize), database::Error> {
    assert_eq!(quote.id(), commit.quote_id);
    assert_eq!(quote.quote_digest(), commit.quote_digest);
    assert_eq!(quote.state_version(), commit.expected_state_version);
    assert!(commit.preimage.matches(quote.payment_hash()));
    let pay_message_id = quote
        .pay_message_id()
        .unwrap_or_else(|| unreachable!("pending melt quote holds pay_message_id"));

    let change_count = match &commit.change {
        ChangeCommit::None => 0,
        ChangeCommit::UnusedOnly { blank_outputs_count } => {
            let deleted_unused =
                database::queries::melt_quotes::delete_change_outputs(connection, quote.id())
                    .await?;
            assert_eq!(deleted_unused, blank_outputs_count.get());
            0
        },
        ChangeCommit::Signed { blank_outputs_count, signatures } => {
            assert!(signatures.len() <= blank_outputs_count.get());
            database::queries::blind_signatures::insert_batch(
                connection,
                signatures,
                database::queries::blind_signatures::SignatureQuote::Melt(quote.id()),
                None,
            )
            .await?;
            let keep_slots = u16::try_from(signatures.len())
                .unwrap_or_else(|_| unreachable!("change_count <= CHANGE_OUTPUTS_MAX"));
            let deleted_unused = database::queries::melt_quotes::delete_change_outputs_after_slot(
                connection,
                quote.id(),
                keep_slots,
            )
            .await?;
            assert_eq!(deleted_unused, blank_outputs_count.get() - signatures.len());
            signatures.len()
        },
    };

    let now = connection.now().get();
    let spent_at = now.max(commit.latest_seen_at);
    database::queries::proofs::mark_spent_by_melt_quote(
        connection,
        quote.id(),
        spent_at,
        commit.spent_hashed_secrets.len(),
    )
    .await?;
    database::queries::proofs::bump_state_versions(connection, &commit.spent_hashed_secrets)
        .await?;
    crate::watch::changed_many::<crate::swap::ProofStateWatch>(
        connection,
        &commit.spent_hashed_secrets,
    )
    .await?;

    let fee_paid_satoshis = (*commit.fee_paid_satoshis).unsigned_abs();
    match fee_paid_satoshis.saturating_sub(quote.fee_reserve()) {
        0 => {},
        excess => {
            tracing::error!(
                melt_quote_id = *quote.id(),
                fee_paid_satoshis,
                fee_reserve = quote.fee_reserve(),
                excess,
                "lightning node reported fee_paid above fee_reserve"
            );
        },
    }
    let paid_quote = database::queries::melt_quotes::mark_paid(
        connection,
        &quote,
        commit.fee_paid_satoshis,
        commit.preimage,
    )
    .await?
    .unwrap_or_else(|| unreachable!("FOR UPDATE lock holds pending quote at state_version"));
    assert_eq!(
        paid_quote.state_version(),
        commit
            .expected_state_version
            .checked_add(1)
            .unwrap_or_else(|| unreachable!("state_version fits in u32"))
    );
    crate::watch::changed::<MeltQuoteWatch>(connection, &commit.quote_digest).await?;
    if database::queries::outbox::delete_inactive(connection, pay_message_id).await? {
        tracing::debug!(
            melt_quote_id = *paid_quote.id(),
            pay_message_id = *pay_message_id,
            "deleted inactive melt payment outbox message on settlement"
        );
    }

    Ok((Box::new(paid_quote), change_count))
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum FailOutcome {
    Failed { quote: Box<database::queries::melt_quotes::MeltQuote> },
    DispatchInProgress,
    DispatchChanged,
    AlreadyPaid,
    NotPending,
    NotFound,
}

pub async fn failed(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
) -> Result<FailOutcome, database::Error> {
    let cause = database::queries::melt_quotes::UnpaidCause::Failed;
    fail_quote(database, quote_digest, expected_state_version, None, cause).await
}

pub async fn payment_unavailable(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
) -> Result<FailOutcome, database::Error> {
    let cause = database::queries::melt_quotes::UnpaidCause::PaymentUnavailable;
    fail_quote(database, quote_digest, expected_state_version, None, cause).await
}

pub async fn reconcile_failed(
    database: &database::Pool,
    melt: &PendingMelt,
) -> Result<FailOutcome, database::Error> {
    let Some(dispatch) = InactiveDispatch::from_state(melt.outbox_state) else {
        return Ok(FailOutcome::DispatchInProgress);
    };
    fail_quote(
        database,
        melt.quote.quote_digest(),
        melt.quote.state_version(),
        Some(dispatch),
        database::queries::melt_quotes::UnpaidCause::Failed,
    )
    .await
}

async fn fail_quote(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
    expected_dispatch: Option<InactiveDispatch>,
    cause: database::queries::melt_quotes::UnpaidCause,
) -> Result<FailOutcome, database::Error> {
    database
        .write(async move |connection| {
            let Some(quote) =
                database::queries::melt_quotes::find_by_digest_for_update(connection, quote_digest)
                    .await?
            else {
                return Ok(FailOutcome::NotFound);
            };
            let pay_message_id = match quote.state() {
                database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
                    return Ok(FailOutcome::AlreadyPaid);
                },
                database::queries::melt_quotes::MeltQuoteState::Unpaid => {
                    return Ok(FailOutcome::NotPending);
                },
                database::queries::melt_quotes::MeltQuoteState::Pending {
                    pay_message_id, ..
                } => pay_message_id,
            };
            if quote.state_version() != expected_state_version {
                return Ok(FailOutcome::NotPending);
            }
            if let Some(expected) = expected_dispatch {
                let state =
                    database::queries::outbox::message_state_for_update(connection, pay_message_id)
                        .await?;
                let Some(actual) = InactiveDispatch::from_state(state) else {
                    return Ok(FailOutcome::DispatchInProgress);
                };
                if actual != expected {
                    return Ok(FailOutcome::DispatchChanged);
                }
            }
            let quote = fail_commit_loaded(connection, quote, cause).await?;
            Ok(FailOutcome::Failed { quote })
        })
        .await
}

async fn fail_commit_loaded(
    connection: &mut database::WriteConnection<'_>,
    quote: database::queries::melt_quotes::MeltQuote,
    cause: database::queries::melt_quotes::UnpaidCause,
) -> Result<Box<database::queries::melt_quotes::MeltQuote>, database::Error> {
    let quote_digest = quote.quote_digest();
    let pay_message_id = quote
        .pay_message_id()
        .unwrap_or_else(|| unreachable!("pending melt quote holds pay_message_id"));
    let pending_proofs =
        database::queries::proofs::find_by_melt_quote(connection, quote.id()).await?;
    let deleted_proofs =
        database::queries::proofs::delete_pending_by_melt_quote(connection, quote.id()).await?;
    assert_eq!(deleted_proofs, pending_proofs.len());
    assert!(deleted_proofs > 0, "a pending melt quote holds at least one pending proof");
    let failed_hashed_secrets: Vec<cashu::Point> =
        pending_proofs.iter().map(database::queries::proofs::StoredProof::hashed_secret).collect();
    database::queries::proofs::bump_state_versions(connection, &failed_hashed_secrets).await?;
    crate::watch::changed_many::<crate::swap::ProofStateWatch>(connection, &failed_hashed_secrets)
        .await?;
    let deleted_change =
        database::queries::melt_quotes::delete_change_outputs(connection, quote.id()).await?;
    assert!(deleted_change <= usize::from(database::queries::melt_quotes::CHANGE_OUTPUTS_MAX));
    let unpaid_quote = database::queries::melt_quotes::clear_pending(connection, &quote, cause)
        .await?
        .unwrap_or_else(|| unreachable!("FOR UPDATE lock holds pending quote at state_version"));
    crate::watch::changed::<MeltQuoteWatch>(connection, &quote_digest).await?;
    if database::queries::outbox::delete_inactive(connection, pay_message_id).await? {
        tracing::debug!(
            melt_quote_id = *unpaid_quote.id(),
            pay_message_id = *pay_message_id,
            "deleted inactive melt payment outbox message on failure"
        );
    }
    Ok(Box::new(unpaid_quote))
}

const _: () = assert!(
    database::queries::melt_quotes::PAGE_ROWS.get()
        <= database::queries::outbox::MESSAGE_STATES_MAX.get()
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingMelt {
    pub quote: database::queries::melt_quotes::PendingMeltQuote,
    pub outbox_state: database::queries::outbox::MessageState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingMeltsPage {
    pub melts: Vec<PendingMelt>,
    pub next_after: Option<database::queries::melt_quotes::PendingMeltCursor>,
}

pub async fn list_pending_melts(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    after: Option<database::queries::melt_quotes::PendingMeltCursor>,
) -> Result<PendingMeltsPage, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_PENDING_MELTS);
    let page = database::queries::melt_quotes::list_pending_page(connection, after).await?;
    pending_melts_page(connection, page).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InactiveDispatch {
    Dead { revivals: u32 },
    Expired,
    Finished,
}

impl std::fmt::Display for InactiveDispatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Dead { revivals: 1 } => f.write_str("dead after 1 revival"),
            Self::Dead { revivals } => write!(f, "dead after {revivals} revivals"),
            Self::Expired => f.write_str("expired"),
            Self::Finished => f.write_str("finished"),
        }
    }
}

impl InactiveDispatch {
    fn from_state(state: database::queries::outbox::MessageState) -> Option<Self> {
        match state {
            database::queries::outbox::MessageState::Live => None,
            database::queries::outbox::MessageState::Dead { revivals } => {
                Some(Self::Dead { revivals })
            },
            database::queries::outbox::MessageState::Expired => Some(Self::Expired),
            database::queries::outbox::MessageState::Finished => Some(Self::Finished),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileResolution {
    Settle {
        preimage: database::queries::melt_quotes::PaymentPreimage,
        fee_paid_satoshis: database::types::NonNegativeBigint,
    },
    Fail(InactiveDispatch),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeltAttempt {
    pub id: database::types::MeltQuoteId,
    pub expected_pay_message_id: database::queries::outbox::MessageId,
    pub expected_payment_hash: database::queries::mint_quotes::PaymentHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileStuckMelt {
    pub attempt: MeltAttempt,
    pub resolution: ReconcileResolution,
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum ReconcileStuckMeltOutcome {
    Settled { quote: Box<database::queries::melt_quotes::MeltQuote>, change_count: usize },
    Failed { quote: Box<database::queries::melt_quotes::MeltQuote> },
    Refused(crate::admin_permissions::Refused),
    NotFound,
    PaymentHashMismatch,
    AttemptChanged,
    AlreadyPaid,
    NotPending,
    PreimageMismatch,
    DispatchInProgress,
}

#[derive(Debug)]
pub enum ReconcileStuckMeltError {
    CryptoCancelled(tokio::task::JoinError),
    Session(crate::admin_sessions::Error),
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
}

impl std::fmt::Display for ReconcileStuckMeltError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "melt settlement cryptography was cancelled: {error}")
            },
            Self::Database(error) => write!(formatter, "reconciling stuck melt: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for ReconcileStuckMeltError {}

pub async fn reconcile_stuck_melt(
    database: &database::Pool,
    keys: &crate::admin_step_up::Keys<'_, impl seal::Open>,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    token: &crate::admin_sessions::Token,
    proof: crate::admin_step_up::Proof,
    reconcile: ReconcileStuckMelt,
) -> Result<ReconcileStuckMeltOutcome, ReconcileStuckMeltError> {
    let fresh = match crate::admin_step_up::prove(database, keys, token, proof)
        .await
        .map_err(ReconcileStuckMeltError::Session)?
    {
        std::ops::ControlFlow::Continue(fresh) => fresh,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(ReconcileStuckMeltOutcome::Refused(
                crate::admin_permissions::Refused::StepUp(refused),
            ));
        },
    };
    let digest = token.digest();
    let mint_keys = std::sync::Arc::clone(mint_keys);
    let outcome = database
        .write(async move |connection| {
            reconcile_stuck_melt_in_transaction(connection, &mint_keys, &digest, &fresh, reconcile)
                .await
        })
        .await
        .map_err(ReconcileStuckMeltError::Database)?;
    match outcome {
        std::ops::ControlFlow::Continue(result) => Ok(result),
        std::ops::ControlFlow::Break(SignChangeError::Cancelled(error)) => {
            Err(ReconcileStuckMeltError::CryptoCancelled(error))
        },
        std::ops::ControlFlow::Break(SignChangeError::Derivation(error)) => {
            Err(ReconcileStuckMeltError::Derivation(error))
        },
        std::ops::ControlFlow::Break(SignChangeError::Dleq(error)) => {
            Err(ReconcileStuckMeltError::Dleq(error))
        },
    }
}

async fn reconcile_stuck_melt_in_transaction(
    connection: &mut database::WriteConnection<'_>,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &crate::admin_step_up::Fresh,
    reconcile: ReconcileStuckMelt,
) -> Result<std::ops::ControlFlow<SignChangeError, ReconcileStuckMeltOutcome>, database::Error> {
    let ReconcileStuckMelt { attempt, resolution } = reconcile;
    let permission = crate::admin_permissions::Permission::RECONCILE_STUCK_MELT;
    let step_up = database::queries::admin_user_auth_attempts::StepUp::ReconcileStuckMelt;
    let rechecked =
        match crate::admin_permissions::fresh_admin(connection, digest, fresh, permission).await? {
            std::ops::ControlFlow::Continue(rechecked) => rechecked,
            std::ops::ControlFlow::Break(refused) => {
                return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::Refused(
                    refused,
                )));
            },
        };
    let passed = match crate::admin_step_up::judge(connection, &rechecked, step_up).await? {
        std::ops::ControlFlow::Continue(passed) => passed,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::Refused(
                crate::admin_permissions::Refused::StepUp(refused),
            )));
        },
    };
    let found =
        database::queries::melt_quotes::find_by_id_for_update(connection, attempt.id).await?;
    let Some(quote) = found else {
        return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::NotFound));
    };
    assert_eq!(quote.id(), attempt.id);
    if quote.payment_hash() != attempt.expected_payment_hash {
        return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::PaymentHashMismatch));
    }
    let pay_message_id = match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::AlreadyPaid));
        },
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {
            return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::NotPending));
        },
        database::queries::melt_quotes::MeltQuoteState::Pending { pay_message_id, .. } => {
            pay_message_id
        },
    };
    if pay_message_id != attempt.expected_pay_message_id {
        return Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::AttemptChanged));
    }
    match resolution {
        ReconcileResolution::Settle { preimage, fee_paid_satoshis } => {
            if !preimage.matches(quote.payment_hash()) {
                return Ok(std::ops::ControlFlow::Continue(
                    ReconcileStuckMeltOutcome::PreimageMismatch,
                ));
            }
            let plan = settle_plan_for_loaded_quote(
                connection,
                mint_keys,
                &quote,
                preimage,
                fee_paid_satoshis,
            )
            .await?;
            let commit = match prepare_settle_commit(mint_keys, plan).await {
                Ok(commit) => commit,
                Err(error) => return Ok(std::ops::ControlFlow::Break(error)),
            };
            crate::admin_step_up::record_passed(connection, passed).await?;
            let (quote, change_count) = settle_commit_loaded(connection, quote, &commit).await?;
            Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::Settled {
                quote,
                change_count,
            }))
        },
        ReconcileResolution::Fail(expected) => {
            let state =
                database::queries::outbox::message_state_for_update(connection, pay_message_id)
                    .await?;
            let Some(actual) = InactiveDispatch::from_state(state) else {
                return Ok(std::ops::ControlFlow::Continue(
                    ReconcileStuckMeltOutcome::DispatchInProgress,
                ));
            };
            if actual != expected {
                return Ok(std::ops::ControlFlow::Continue(
                    ReconcileStuckMeltOutcome::AttemptChanged,
                ));
            }
            crate::admin_step_up::record_passed(connection, passed).await?;
            let quote = fail_commit_loaded(
                connection,
                quote,
                database::queries::melt_quotes::UnpaidCause::Failed,
            )
            .await?;
            Ok(std::ops::ControlFlow::Continue(ReconcileStuckMeltOutcome::Failed { quote }))
        },
    }
}

fn melt_request_digest(
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    staged_inputs: &[StagedInput],
    outputs: &[BlankOutputInput],
) -> database::queries::RequestDigest {
    assert!(!staged_inputs.is_empty());
    assert!(staged_inputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    assert!(outputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let mut hasher = crate::swap::Nut19DigestHasher::new(b"cashu-mint:nut19:melt:v1");
    hasher.update_quote_digest(quote_digest);
    hasher.update_inputs(staged_inputs, StagedInput::as_input_to_verify);
    hasher.update_keyset_amount_outputs(outputs, |output| crate::swap::DigestOutput {
        keyset_id: output.keyset_id,
        amount: BLANK_OUTPUT_AMOUNT,
        blinded_message: output.blinded_message,
    });
    hasher.finish()
}

fn decompose_change(amount: u64) -> Vec<u64> {
    let max_denomination = 1_u64 << (crate::keysets::DENOMINATION_COUNT - 1);
    let max_count = amount / max_denomination;
    assert!(
        max_count <= u64::from(crate::keysets::ARRAY_LENGTH_MAX),
        "change amount {amount} exceeds maximum possible melt input sum"
    );
    let max_count = usize::try_from(max_count)
        .unwrap_or_else(|_| unreachable!("max_count is bounded by ARRAY_LENGTH_MAX"));
    let remaining = amount % max_denomination;
    let mut parts: Vec<u64> = cashu::decompose_power_of_two(remaining)
        .into_iter()
        .map(std::num::NonZeroU64::get)
        .collect();
    parts.extend(std::iter::repeat_n(max_denomination, max_count));
    parts
}

#[cfg(test)]
mod tests {
    use bitcoin::hashes::Hash as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    async fn setup(
        pool_size: u16,
    ) -> (
        database::testing::TestDatabase,
        database::Pool,
        std::sync::Arc<crate::keysets::MintKeys>,
        database::queries::keysets::ActiveKeyset,
    ) {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(pool_size).unwrap(),
            wait,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let booted =
            database::within(database::Budget::of(1), crate::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap();
        let crate::keysets::BootOutcome::CreatedInitial(keyset) = booted else {
            panic!("expected CreatedInitial, got {booted:?}");
        };
        (test_database, pool, mint_keys, keyset)
    }

    fn test_node_info() -> crate::melt::LightningNodeInfo {
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let mint_secret = bitcoin::secp256k1::SecretKey::from_slice(&[0x99; 32]).unwrap();
        let mint_pubkey = bitcoin::secp256k1::PublicKey::from_secret_key(&secp, &mint_secret);
        crate::melt::LightningNodeInfo {
            network: crate::melt::LightningNetwork::Regtest,
            identity_pubkey: crate::melt::NodePubkey::from_bytes(mint_pubkey.serialize()).unwrap(),
        }
    }

    fn signed_invoice_for(
        currency: lightning_invoice::Currency,
        signer_key: [u8; 32],
        amount_milli_satoshis: Option<u64>,
        preimage: database::queries::melt_quotes::PaymentPreimage,
        timestamp_seconds: u64,
        expiry_seconds: u64,
    ) -> String {
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&signer_key).unwrap();
        let payment_hash =
            bitcoin::hashes::sha256::Hash::from_slice(preimage.payment_hash().as_bytes()).unwrap();
        let mut builder = lightning_invoice::InvoiceBuilder::new(currency)
            .description("melt test".to_owned())
            .payment_hash(payment_hash)
            .payment_secret(lightning_invoice::PaymentSecret([0x55; 32]))
            .duration_since_epoch(std::time::Duration::from_secs(timestamp_seconds))
            .expiry_time(std::time::Duration::from_secs(expiry_seconds))
            .min_final_cltv_expiry_delta(144);
        if let Some(amount) = amount_milli_satoshis {
            builder = builder.amount_milli_satoshis(amount);
        }
        builder
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &secret_key))
            .unwrap()
            .to_string()
    }

    fn signed_invoice(
        amount_milli_satoshis: Option<u64>,
        preimage: database::queries::melt_quotes::PaymentPreimage,
        timestamp_seconds: u64,
        expiry_seconds: u64,
    ) -> String {
        signed_invoice_for(
            lightning_invoice::Currency::Regtest,
            [0x33; 32],
            amount_milli_satoshis,
            preimage,
            timestamp_seconds,
            expiry_seconds,
        )
    }

    fn make_proof(
        mint_keys: &crate::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
        label: &str,
    ) -> crate::swap::ProofInput {
        let derived = mint_keys.active_keyset_for(keyset).unwrap();
        let amount = database::queries::Denomination::new(amount).unwrap();
        let secret_key = derived.secret_key(amount);
        let secret_text = format!("melt-proof-secret-{label}");
        let secret = database::queries::proofs::ProofSecret::try_from(secret_text.clone()).unwrap();
        let hashed_secret = cashu::hash_to_curve(secret_text.as_bytes()).unwrap();
        let signature = cashu::sign(secret_key, &hashed_secret);
        crate::swap::ProofInput {
            amount,
            keyset_id: keyset.keyset_id().get(),
            secret,
            signature,
            witness: None,
        }
    }

    fn make_blank_output(
        keyset_id: cashu::KeysetId,
        label: &str,
    ) -> (crate::melt::BlankOutputInput, String, cashu::Scalar) {
        let secret = format!("melt-change-secret-{label}");
        let mut bytes = [0_u8; 32];
        for (slot, byte) in bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
            *slot = byte.wrapping_add(19);
        }
        bytes[0] |= 1;
        let blinding = cashu::Scalar::from_bytes(&bytes).unwrap();
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        (crate::melt::BlankOutputInput { keyset_id, blinded_message }, secret, blinding)
    }

    #[tokio::test]
    async fn quote_validates_invoices_and_melt_handles_change_dleq_failure_and_pending_outputs() {
        let (_test_database, pool, mint_keys, keyset) = setup(2).await;
        let future_seconds: u64 = 2_000_000_000;
        let past_seconds: u64 = 1_700_000_000;

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x12; 32]);
        let amountless = signed_invoice(None, preimage, future_seconds, 3600);
        let expired = signed_invoice(Some(10_000), preimage, past_seconds, 60);
        let too_large = signed_invoice(Some(2_000_000_000), preimage, future_seconds, 3600);

        let node_info = test_node_info();
        let wrong_network = signed_invoice_for(
            lightning_invoice::Currency::Bitcoin,
            [0x33; 32],
            Some(10_000),
            preimage,
            future_seconds,
            3600,
        );
        let self_payment = signed_invoice_for(
            lightning_invoice::Currency::Regtest,
            [0x99; 32],
            Some(10_000),
            preimage,
            future_seconds,
            3600,
        );

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    "not-an-invoice".to_owned(),
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::InvoiceUnreadable
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    wrong_network,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::WrongNetwork
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    self_payment,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::SelfPayment
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    amountless,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AmountlessNotSupported
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    expired,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::Expired
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    too_large,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AmountOutOfRange
        );

        let valid = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                valid.clone(),
                None,
                &node_info,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        assert_eq!(quote.amount(), 10);
        assert_eq!(quote.fee_reserve(), 2);
        assert_eq!(quote.expires_at(), quote.created_at() + crate::melt::QUOTE_LIFE);
        assert_eq!(crate::melt::fee_reserve(1), 2);
        assert_eq!(crate::melt::fee_reserve(200), 2);
        assert_eq!(crate::melt::fee_reserve(201), 3);
        assert_eq!(format!("{quote_id:?}"), "MeltQuoteId(..)");
        assert_eq!(quote_id.to_string().parse::<crate::melt::MeltQuoteId>(), Ok(quote_id));
        assert_eq!(
            crate::melt::InvalidMeltQuoteId.to_string(),
            "is not a UUIDv7 melt quote identifier"
        );
        assert!(!<crate::melt::MeltQuoteWatch as crate::watch::Watch>::is_last(
            &crate::melt::MeltQuoteSnapshot { quote: (*quote).clone(), change: Vec::new() }
        ));

        let proof_16 = make_proof(&mint_keys, &keyset, 16, "main-16");
        let (blank_a, secret_a, blinding_a) =
            make_blank_output(keyset.keyset_id().get(), "blank-a");
        let (blank_b, secret_b, blinding_b) =
            make_blank_output(keyset.keyset_id().get(), "blank-b");
        let (blank_c, _, _) = make_blank_output(keyset.keyset_id().get(), "blank-c");

        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_16.clone()],
                vec![blank_a, blank_b, blank_c],
            ),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending_quote } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        assert_eq!(pending_quote.state_version(), 1);
        assert!(!<crate::melt::MeltQuoteWatch as crate::watch::Watch>::is_last(
            &crate::melt::MeltQuoteSnapshot { quote: (*pending_quote).clone(), change: Vec::new() }
        ));
        assert!(matches!(
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), 1),
            )
            .await
            .unwrap(),
            crate::melt::PendingPaymentOutcome::Pending { .. }
        ));
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), 0),
            )
            .await
            .unwrap(),
            crate::melt::PendingPaymentOutcome::NotPending
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    valid.clone(),
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AlreadyPending
        );

        let swap_collision = database::within(
            database::Budget::of(2),
            crate::swap::swap(
                &pool,
                &mint_keys,
                crate::swap::SwapBatch::try_from_vec(vec![make_proof(
                    &mint_keys, &keyset, 4, "swap-4",
                )])
                .unwrap(),
                crate::swap::SwapBatch::try_from_vec(vec![crate::swap::BlindedMessageInput {
                    amount: database::queries::Denomination::new(4).unwrap(),
                    keyset_id: keyset.keyset_id().get(),
                    blinded_message: blank_a.blinded_message,
                }])
                .unwrap(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(swap_collision, crate::swap::SwapOutcome::OutputsPending);

        let wrong_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xff; 32]);
        let mismatched = database::within(
            database::Budget::of(1),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), wrong_preimage, 0),
        )
        .await
        .unwrap();
        assert_eq!(mismatched, crate::melt::SettleOutcome::PreimageMismatch);

        let failed = database::within(
            database::Budget::of(1),
            crate::melt::failed(&pool, quote_id.digest(), pending_quote.state_version()),
        )
        .await
        .unwrap();
        let crate::melt::FailOutcome::Failed { quote: unpaid_again } = failed else {
            panic!("expected Failed, got {failed:?}");
        };
        assert_eq!(unpaid_again.state_version(), 2);
        assert_eq!(unpaid_again.state(), database::queries::melt_quotes::MeltQuoteState::Unpaid);

        let sent_again = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_16],
                vec![blank_a, blank_b, blank_c],
            ),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending_again } = sent_again else {
            panic!("expected second Sent after failure, got {sent_again:?}");
        };
        assert_eq!(pending_again.state_version(), 3);

        let stale_fail = database::within(
            database::Budget::of(1),
            crate::melt::failed(&pool, quote_id.digest(), pending_quote.state_version()),
        )
        .await
        .unwrap();
        assert_eq!(stale_fail, crate::melt::FailOutcome::NotPending);

        let settled = database::within(
            database::Budget::of(2),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
        )
        .await
        .unwrap();
        let crate::melt::SettleOutcome::Settled { quote: paid, change_count } = settled else {
            panic!("expected Settled, got {settled:?}");
        };
        assert!(matches!(
            paid.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));
        assert_eq!(paid.state_version(), 4);
        assert_eq!(change_count, 2);

        let crate::melt::FindQuoteOutcome::Found(snapshot) =
            database::within(database::Budget::of(1), crate::melt::find_quote(&pool, quote_id))
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        assert!(<crate::melt::MeltQuoteWatch as crate::watch::Watch>::is_last(&snapshot));
        let watched = pool
            .read(async move |connection| {
                <crate::melt::MeltQuoteWatch as crate::watch::Watch>::read(
                    connection,
                    &[quote_id.digest()],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].1.value.change.len(), 2);
        let remaining_blank_c = pool
            .read(async move |connection| {
                database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
                    connection,
                    &[blank_c.blinded_message],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(remaining_blank_c, Vec::new());
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    valid,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AlreadyPaid
        );
        assert_eq!(snapshot.change.len(), 2);
        assert_eq!(snapshot.change[0].amount.get() + snapshot.change[1].amount.get(), 6);
        let derived = mint_keys.active_keyset_for(&keyset).unwrap();
        for (signature, (blank, secret, blinding)) in snapshot
            .change
            .iter()
            .zip([(blank_a, secret_a, blinding_a), (blank_b, secret_b, blinding_b)])
        {
            let secret_key = derived.secret_key(signature.amount);
            let public_key = secret_key.public_key();
            assert!(
                cashu::verify_dleq_blind_signature(
                    cashu::BlindSignature {
                        mint_public_key: &public_key,
                        blinded_message: &blank.blinded_message,
                        blinded_signature: &signature.blinded_signature,
                    },
                    &signature.dleq,
                )
                .is_ok()
            );
            let unblinded =
                cashu::unblind(&signature.blinded_signature, &blinding, &public_key).unwrap();
            assert!(cashu::verify(secret_key, secret.as_bytes(), &unblinded).is_ok());
        }
    }

    #[tokio::test]
    async fn concurrent_melts_of_the_same_proof_allow_only_one_winner() {
        const WORKERS: usize = 8;
        let (_test_database, pool, mint_keys, keyset) = setup(8).await;
        let future_seconds: u64 = 2_000_000_000;
        let shared_proof = make_proof(&mint_keys, &keyset, 16, "race-proof");

        let mut quote_ids = Vec::with_capacity(WORKERS);
        for index in 0..WORKERS {
            let mut bytes = [0_u8; 32];
            bytes[0] = u8::try_from(index + 1).unwrap();
            let preimage = database::queries::melt_quotes::PaymentPreimage::new(bytes);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice,
                    None,
                    &test_node_info(),
                ),
            )
            .await
            .unwrap() else {
                panic!("expected Quoted");
            };
            quote_ids.push(quote_id);
        }

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(WORKERS));
        let mut handles = Vec::with_capacity(WORKERS);
        for quote_id in quote_ids {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let proof = shared_proof.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(3),
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
                )
                .await
                .unwrap()
            }));
        }

        let mut sent = 0_usize;
        let mut rejected = 0_usize;
        for handle in handles {
            match handle.await.unwrap() {
                crate::melt::MeltOutcome::Sent { .. } => sent += 1,
                crate::melt::MeltOutcome::ProofsPending
                | crate::melt::MeltOutcome::AlreadySpent => {
                    rejected += 1;
                },
                other => panic!("unexpected concurrent melt outcome: {other:?}"),
            }
        }
        assert_eq!(sent, 1);
        assert_eq!(rejected, WORKERS - 1);
    }

    #[test]
    fn decompose_change_caps_denominations_at_keyset_maximum() {
        let max_denomination = 1_u64 << (crate::keysets::DENOMINATION_COUNT - 1);
        let parts = crate::melt::decompose_change(max_denomination * 2 + 5);
        assert_eq!(parts, vec![1, 4, max_denomination, max_denomination]);
        assert!(parts.iter().all(|part| *part <= max_denomination));
        assert_eq!(crate::melt::decompose_change(max_denomination), vec![max_denomination]);
        assert_eq!(crate::melt::decompose_change(0), Vec::<u64>::new());
    }

    #[tokio::test]
    async fn melt_bounds_balance_cold_cache_short_expiry_and_stale_age() {
        let test_database = database::testing::test_database().await;
        let now = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_900_000_000));
        let clock = {
            let now = std::sync::Arc::clone(&now);
            std::sync::Arc::new(move || {
                time::OffsetDateTime::from_unix_timestamp(
                    now.load(std::sync::atomic::Ordering::SeqCst),
                )
                .unwrap()
            })
        };
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let pool = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            wait,
            clock,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), crate::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x41; 32]);
        let short_invoice = signed_invoice(Some(10_000), preimage, 1_900_000_000, 120);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                short_invoice,
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        assert_eq!(quote.expires_at(), quote.created_at() + time::Duration::seconds(120));

        let proof_8 = make_proof(&mint_keys, &keyset, 8, "bounds-8");
        let proof_4 = make_proof(&mint_keys, &keyset, 4, "bounds-4");
        let (blank, _, _) = make_blank_output(keyset.keyset_id().get(), "bounds-blank");

        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8.clone(); 102], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::MaxInputsExceeded
        );
        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8.clone(); 100], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::DuplicateInputs
        );
        assert_eq!(
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_8.clone()],
                vec![blank; 102],
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::MaxOutputsExceeded
        );
        assert_eq!(
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_8.clone()],
                vec![blank; 100],
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::DuplicateOutputs
        );

        let cold_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let mut forged = proof_8.clone();
        forged.signature = cashu::hash_to_curve(b"forged-cold-signature").unwrap();
        assert_eq!(
            crate::melt::melt(&pool, &cold_keys, quote_id, vec![forged], Vec::new()).await.unwrap(),
            crate::melt::MeltOutcome::ProofVerificationFailed
        );

        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8.clone()], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::Unbalanced
        );

        let sent =
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8, proof_4], vec![blank])
                .await
                .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let limit = std::num::NonZeroU16::new(10).unwrap();
        now.store(1_900_000_010, std::sync::atomic::Ordering::SeqCst);
        let too_young = crate::melt::stale_pending_melts(
            &pool,
            std::time::Duration::from_secs(15),
            None,
            limit,
        )
        .await
        .unwrap();
        assert_eq!(too_young.melts, Vec::new());
        assert_eq!(too_young.next_after, None);

        now.store(1_900_000_020, std::sync::atomic::Ordering::SeqCst);
        let stale = crate::melt::stale_pending_melts(
            &pool,
            std::time::Duration::from_secs(15),
            None,
            std::num::NonZeroU16::MIN,
        )
        .await
        .unwrap();
        assert_eq!(stale.next_after, None);
        let stale = stale.melts;
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].quote.quote_digest(), quote_id.digest());
        let after_first = crate::melt::stale_pending_melts(
            &pool,
            std::time::Duration::from_secs(15),
            Some(crate::melt::pending_melt_cursor(&stale[0].quote)),
            limit,
        )
        .await
        .unwrap();
        assert_eq!(after_first.melts, Vec::new());
        assert_eq!(after_first.next_after, None);

        let crate::melt::PendingPaymentOutcome::Pending {
            invoice_expired_for: not_expired, ..
        } = crate::melt::pending_payment(&pool, quote_id.digest(), stale[0].quote.state_version())
            .await
            .unwrap()
        else {
            panic!("expected PendingPayment");
        };
        assert_eq!(not_expired, None);

        now.store(1_900_001_000, std::sync::atomic::Ordering::SeqCst);
        let crate::melt::PendingPaymentOutcome::Pending { invoice_expired_for: expired, .. } =
            crate::melt::pending_payment(&pool, quote_id.digest(), stale[0].quote.state_version())
                .await
                .unwrap()
        else {
            panic!("expected PendingPayment");
        };
        assert!(expired.is_some());

        now.store(1_900_000_020, std::sync::atomic::Ordering::SeqCst);

        let settled =
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 2).await.unwrap();
        assert!(matches!(settled, crate::melt::SettleOutcome::Settled { change_count: 0, .. }));
        let unused = pool
            .read(async move |connection| {
                database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
                    connection,
                    &[blank.blinded_message],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(unused, Vec::new());
    }

    async fn wait_for_peer_lock(client: &tokio_postgres::Client) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let waiting: i64 = client
                .query_one(
                    "SELECT count(*) FROM pg_stat_activity
                     WHERE datname = current_database()
                       AND pid <> pg_backend_pid()
                       AND wait_event_type = 'Lock'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            if waiting > 0 {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "peer never blocked on lock");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn melt_unique_violation_races_classify_proofs_payment_hash_and_outputs() {
        let (test_database, pool, mint_keys, keyset) = setup(4).await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });
        let future_seconds: u64 = 2_000_000_000;

        for (index, spent, expected) in [
            (0_u8, true, crate::melt::MeltOutcome::AlreadySpent),
            (1_u8, false, crate::melt::MeltOutcome::ProofsPending),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x50 + index; 32]);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            )
            .await
            .unwrap() else {
                panic!("expected Quoted");
            };
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("race-proof-{index}"));
            let secret_text = proof.secret.as_str().to_owned();
            let hashed_secret =
                database::queries::proofs::HashedProofSecret::new(proof.secret.clone())
                    .unwrap()
                    .hashed_secret();

            client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
            if spent {
                client
                    .execute(
                        "INSERT INTO proofs (
                           hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
                         ) VALUES ($1::bytea, $2, 16, $3::text, $4::bytea, now(), now())",
                        &[
                            &hashed_secret.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                            &secret_text,
                            &proof.signature.to_compressed_bytes().as_slice(),
                        ],
                    )
                    .await
                    .unwrap();
            } else {
                let holder_quote_id: i64 = client
                    .query_one(
                        "INSERT INTO melt_quotes (
                           quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                           created_at, expires_at, state_version
                         ) VALUES ($1::bytea, 'sat', 10, 2, 'lnbc100n1p0held', $2::bytea,
                           now(), now() + INTERVAL '10 minutes', 0)
                         RETURNING id",
                        &[&[0x60 + index; 32].as_slice(), &[0x70 + index; 32].as_slice()],
                    )
                    .await
                    .unwrap()
                    .get(0);
                client
                    .execute(
                        "INSERT INTO proofs (
                           hashed_secret, keyset_id, amount, secret, signature, seen_at,
                           spent_at, melt_quote_id
                         ) VALUES ($1::bytea, $2, 16, $3::text, $4::bytea, now(), NULL, $5)",
                        &[
                            &hashed_secret.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                            &secret_text,
                            &proof.signature.to_compressed_bytes().as_slice(),
                            &holder_quote_id,
                        ],
                    )
                    .await
                    .unwrap();
            }
            let task = tokio::spawn({
                let pool = pool.clone();
                let mint_keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()).await
                }
            });
            wait_for_peer_lock(&client).await;
            client.batch_execute("COMMIT").await.unwrap();
            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        for (index, paid, expected) in [
            (0_u8, false, crate::melt::MeltOutcome::QuotePending),
            (1_u8, true, crate::melt::MeltOutcome::AlreadyPaid),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x80 + index; 32]);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id: first_id, quote: first_quote } =
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice.clone(),
                    None,
                    &test_node_info(),
                )
                .await
                .unwrap()
            else {
                panic!("expected first Quoted");
            };
            let crate::melt::QuoteOutcome::Quoted { quote_id: second_id, .. } = crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            )
            .await
            .unwrap() else {
                panic!("expected second Quoted");
            };
            assert_ne!(first_id, second_id);
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("race-hash-{index}"));

            client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
            if paid {
                client
                    .execute(
                        "UPDATE melt_quotes
                            SET pending_at = now(),
                                paid_at = now(),
                                fee_paid = 0,
                                preimage = $1::bytea,
                                state_version = 2
                          WHERE id = $2",
                        &[&preimage.as_bytes().as_slice(), &*first_quote.id()],
                    )
                    .await
                    .unwrap();
            } else {
                client
                    .execute(
                        "UPDATE melt_quotes
                            SET pending_at = now(),
                                pay_message_id = 1,
                                state_version = 1
                          WHERE id = $1",
                        &[&*first_quote.id()],
                    )
                    .await
                    .unwrap();
            }
            let task = tokio::spawn({
                let pool = pool.clone();
                let mint_keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    crate::melt::melt(&pool, &mint_keys, second_id, vec![proof], Vec::new()).await
                }
            });
            wait_for_peer_lock(&client).await;
            client.batch_execute("COMMIT").await.unwrap();
            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        for (index, signed_output, expected) in [
            (0_u8, true, crate::melt::MeltOutcome::OutputsAlreadySigned),
            (1_u8, false, crate::melt::MeltOutcome::OutputsPending),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xa0 + index; 32]);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            )
            .await
            .unwrap() else {
                panic!("expected Quoted");
            };
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("race-out-proof-{index}"));
            let (blank, _, _) =
                make_blank_output(keyset.keyset_id().get(), &format!("race-out-blank-{index}"));

            client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
            client
                .execute(
                    "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                    &[&blank.blinded_message.to_compressed_bytes().as_slice()],
                )
                .await
                .unwrap();
            let task = tokio::spawn({
                let pool = pool.clone();
                let mint_keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], vec![blank]).await
                }
            });
            wait_for_peer_lock(&client).await;
            if signed_output {
                let derived = mint_keys.active_keyset_for(&keyset).unwrap();
                let denomination = database::queries::Denomination::new(4).unwrap();
                let signed =
                    cashu::sign_with_dleq(derived.secret_key(denomination), &blank.blinded_message)
                        .unwrap();
                client
                    .execute(
                        "INSERT INTO blind_signatures (
                           blinded_message, keyset_id, amount, blinded_signature,
                           dleq_challenge, dleq_response, created_at
                         ) VALUES ($1::bytea, $2, 4, $3::bytea, $4::bytea, $5::bytea, now())",
                        &[
                            &blank.blinded_message.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                            &signed.blinded_signature.to_compressed_bytes().as_slice(),
                            &signed.dleq.e.to_bytes().as_slice(),
                            &signed.dleq.s.to_bytes().as_slice(),
                        ],
                    )
                    .await
                    .unwrap();
            } else {
                let holder_quote_id: i64 = client
                    .query_one(
                        "INSERT INTO melt_quotes (
                           quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                           created_at, expires_at, state_version
                         ) VALUES ($1::bytea, 'sat', 10, 2, 'lnbc100n1p0uheld', $2::bytea,
                           now(), now() + INTERVAL '10 minutes', 0)
                         RETURNING id",
                        &[&[0xb0 + index; 32].as_slice(), &[0xc0 + index; 32].as_slice()],
                    )
                    .await
                    .unwrap()
                    .get(0);
                client
                    .execute(
                        "INSERT INTO melt_change_outputs (
                           melt_quote_id, slot, blinded_message, keyset_id
                         ) VALUES ($1, 1, $2::bytea, $3)",
                        &[
                            &holder_quote_id,
                            &blank.blinded_message.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                        ],
                    )
                    .await
                    .unwrap();
            }
            client.batch_execute("COMMIT").await.unwrap();
            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        drop(client);
        connection_task.await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_melt_and_swap_with_same_blinded_message_allow_only_one_winner() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x31; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let melt_proof = make_proof(&mint_keys, &keyset, 16, "cross-table-melt");
        let swap_proof = make_proof(&mint_keys, &keyset, 4, "cross-table-swap");
        let (shared_blank, _, _) =
            make_blank_output(keyset.keyset_id().get(), "cross-table-shared");
        let shared_swap_out = crate::swap::BlindedMessageInput {
            amount: database::queries::Denomination::new(4).unwrap(),
            keyset_id: keyset.keyset_id().get(),
            blinded_message: shared_blank.blinded_message,
        };

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let melt_task = {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(3),
                    crate::melt::melt(
                        &pool,
                        &mint_keys,
                        quote_id,
                        vec![melt_proof],
                        vec![shared_blank],
                    ),
                )
                .await
                .unwrap()
            })
        };
        let swap_task = {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(3),
                    crate::swap::swap(
                        &pool,
                        &mint_keys,
                        crate::swap::SwapBatch::try_from_vec(vec![swap_proof]).unwrap(),
                        crate::swap::SwapBatch::try_from_vec(vec![shared_swap_out]).unwrap(),
                    ),
                )
                .await
                .unwrap()
            })
        };

        let melt_result = melt_task.await.unwrap();
        let swap_result = swap_task.await.unwrap();
        match (melt_result, swap_result) {
            (crate::melt::MeltOutcome::Sent { .. }, crate::swap::SwapOutcome::OutputsPending) => {
                let settled = database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap();
                assert!(matches!(settled, crate::melt::SettleOutcome::Settled { .. }));
            },
            (
                crate::melt::MeltOutcome::OutputsAlreadySigned,
                crate::swap::SwapOutcome::Swapped(_),
            ) => {},
            other => panic!("unexpected cross-table race result: {other:?}"),
        }
    }

    #[tokio::test]
    async fn concurrent_same_quote_melts_concurrent_settles_and_fee_above_reserve_succeed_cleanly()
    {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x32; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut melt_handles = Vec::new();
        for index in 0..2 {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("same-quote-{index}"));
            let barrier = std::sync::Arc::clone(&barrier);
            melt_handles.push(tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(3),
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
                )
                .await
                .unwrap()
            }));
        }
        let mut sent = 0_usize;
        let mut pending = 0_usize;
        for handle in melt_handles {
            match handle.await.unwrap() {
                crate::melt::MeltOutcome::Sent { .. } => sent += 1,
                crate::melt::MeltOutcome::QuotePending => pending += 1,
                other => panic!("unexpected same-quote melt outcome: {other:?}"),
            }
        }
        assert_eq!(sent, 1);
        assert_eq!(pending, 1);

        let settle_barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut settle_handles = Vec::new();
        for _ in 0..2 {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let settle_barrier = std::sync::Arc::clone(&settle_barrier);
            settle_handles.push(tokio::spawn(async move {
                settle_barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 10),
                )
                .await
                .unwrap()
            }));
        }
        let mut settled_count = 0_usize;
        let mut already_settled = 0_usize;
        for handle in settle_handles {
            match handle.await.unwrap() {
                crate::melt::SettleOutcome::Settled { quote, change_count } => {
                    assert_eq!(quote.fee_paid(), Some(10));
                    assert_eq!(change_count, 0);
                    settled_count += 1;
                },
                crate::melt::SettleOutcome::AlreadySettled => already_settled += 1,
                other => panic!("unexpected concurrent settle outcome: {other:?}"),
            }
        }
        assert_eq!(settled_count, 1);
        assert_eq!(already_settled, 1);
    }

    #[tokio::test]
    async fn melt_replay_and_try_melt_replay_distinguish_matching_and_mismatched_digests() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x49; 32]);
        let invoice = signed_invoice(Some(8_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof_a = make_proof(&mint_keys, &keyset, 16, "melt-replay-a");
        let proof_b = make_proof(&mint_keys, &keyset, 16, "melt-replay-b");
        let (change_output, _, _) =
            make_blank_output(keyset.keyset_id().get(), "melt-replay-change");

        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_a.clone()],
                vec![change_output],
            ),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending_quote } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        let matching_digest = pending_quote.request_digest().unwrap();
        let wrong_digest = database::queries::RequestDigest::new([0xff; 32]);

        let (pending_match, pending_mismatch) = pool
            .read(async move |connection| {
                let matched =
                    super::try_melt_replay(connection, quote_id.digest(), matching_digest).await?;
                let mismatched =
                    super::try_melt_replay(connection, quote_id.digest(), wrong_digest).await?;
                Ok((matched, mismatched))
            })
            .await
            .unwrap();
        assert!(matches!(pending_match, Some(crate::melt::MeltOutcome::Sent { .. })));
        assert_eq!(pending_mismatch, None);

        let replayed_pending = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_a.clone()],
                vec![change_output],
            ),
        )
        .await
        .unwrap();
        assert!(matches!(replayed_pending, crate::melt::MeltOutcome::Sent { .. }));

        let settled = database::within(
            database::Budget::of(2),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 2),
        )
        .await
        .unwrap();
        assert!(matches!(settled, crate::melt::SettleOutcome::Settled { change_count: 1, .. }));

        let (paid_match, paid_mismatch) = pool
            .read(async move |connection| {
                let matched =
                    super::try_melt_replay(connection, quote_id.digest(), matching_digest).await?;
                let mismatched =
                    super::try_melt_replay(connection, quote_id.digest(), wrong_digest).await?;
                Ok((matched, mismatched))
            })
            .await
            .unwrap();
        assert!(matches!(
            paid_match,
            Some(crate::melt::MeltOutcome::Replayed { ref change, .. }) if change.len() == 1
        ));
        assert_eq!(paid_mismatch, None);

        let replayed_paid = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_a], vec![change_output]),
        )
        .await
        .unwrap();
        assert!(matches!(
            replayed_paid,
            crate::melt::MeltOutcome::Replayed { ref change, .. } if change.len() == 1
        ));

        let mismatched_paid = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_b], vec![change_output]),
        )
        .await
        .unwrap();
        assert_eq!(mismatched_paid, crate::melt::MeltOutcome::AlreadyPaid);
    }

    #[tokio::test]
    async fn amountless_quote_validates_bounds_divisibility_conflicts_and_propagates_msat() {
        let (_test_database, pool, mint_keys, keyset) = setup(2).await;
        let future_seconds: u64 = 2_000_000_000;

        let preimage_fixed = database::queries::melt_quotes::PaymentPreimage::new([0x71; 32]);
        let fixed_invoice = signed_invoice(Some(10_000), preimage_fixed, future_seconds, 3600);
        for amount_milli_satoshis in [5_000, 10_000] {
            assert_eq!(
                database::within(
                    database::Budget::of(1),
                    crate::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        fixed_invoice.clone(),
                        Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis }),
                        &test_node_info(),
                    ),
                )
                .await
                .unwrap(),
                crate::melt::QuoteOutcome::InvoiceAmountMismatch
            );
        }

        let preimage_amountless = database::queries::melt_quotes::PaymentPreimage::new([0x72; 32]);
        let amountless_invoice = signed_invoice(None, preimage_amountless, future_seconds, 3600);
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    amountless_invoice.clone(),
                    None,
                    &test_node_info(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AmountlessNotSupported
        );

        for out_of_range in [0, 999, 1_000_000_001, 1_000_001_000] {
            assert_eq!(
                database::within(
                    database::Budget::of(1),
                    crate::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        amountless_invoice.clone(),
                        Some(crate::melt::QuoteOption::Amountless {
                            amount_milli_satoshis: out_of_range,
                        }),
                        &test_node_info(),
                    ),
                )
                .await
                .unwrap(),
                crate::melt::QuoteOutcome::AmountOutOfRange,
                "expected AmountOutOfRange for {out_of_range} msat"
            );
        }

        for fractional in [1_001, 1_500, 999_999_999] {
            assert_eq!(
                database::within(
                    database::Budget::of(1),
                    crate::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        amountless_invoice.clone(),
                        Some(crate::melt::QuoteOption::Amountless {
                            amount_milli_satoshis: fractional,
                        }),
                        &test_node_info(),
                    ),
                )
                .await
                .unwrap(),
                crate::melt::QuoteOutcome::AmountNotRepresentable,
                "expected AmountNotRepresentable for {fractional} msat"
            );
        }

        let crate::melt::QuoteOutcome::Quoted { quote: min_quote, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                amountless_invoice.to_ascii_uppercase(),
                Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis: 1_000 }),
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted at minimum amount");
        };
        assert_eq!(min_quote.amount(), 1);
        assert_eq!(min_quote.fee_reserve(), 2);
        assert_eq!(
            min_quote.amountless_amount_milli_satoshis(),
            Some(database::types::PositiveBigint::try_from(1_000).unwrap())
        );

        let crate::melt::QuoteOutcome::Quoted { quote: max_quote, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                amountless_invoice.clone(),
                Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis: 1_000_000_000 }),
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted at maximum amount");
        };
        assert_eq!(max_quote.amount(), 1_000_000);
        assert_eq!(max_quote.fee_reserve(), 10_000);
        assert_eq!(
            max_quote.amountless_amount_milli_satoshis(),
            Some(database::types::PositiveBigint::try_from(1_000_000_000).unwrap())
        );

        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                amountless_invoice,
                Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis: 250_000 }),
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted at 250_000 msat");
        };
        let expected_250k = database::types::PositiveBigint::try_from(250_000).unwrap();
        assert_eq!(quote.amount(), 250);
        assert_eq!(quote.fee_reserve(), 3);
        assert_eq!(quote.amountless_amount_milli_satoshis(), Some(expected_250k));

        let proof_256 = make_proof(&mint_keys, &keyset, 256, "amountless-256");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_256], Vec::new()),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        let crate::melt::PendingPaymentOutcome::Pending { payment: pending_payment, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), pending.state_version()),
            )
            .await
            .unwrap()
        else {
            panic!("expected PendingPayment");
        };
        assert_eq!(pending_payment.request.amountless_amount_milli_satoshis(), Some(expected_250k));
        assert_eq!(pending_payment.fee_reserve, 3);

        let stale = database::within(
            database::Budget::of(1),
            crate::melt::stale_pending_melts(
                &pool,
                std::time::Duration::ZERO,
                None,
                std::num::NonZeroU16::new(10).unwrap(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(stale.melts.len(), 1);
        assert_eq!(stale.melts[0].quote.quote_digest(), quote_id.digest());
        assert_eq!(stale.melts[0].quote.amount(), 250);
        assert_eq!(stale.melts[0].quote.fee_reserve(), 3);
    }

    #[test]
    fn node_info_types_parse_and_validate() {
        for (chain, network, expected) in [
            ("bitcoin", "mainnet", Some(crate::melt::LightningNetwork::Mainnet)),
            ("BITCOIN", "TESTNET", Some(crate::melt::LightningNetwork::Testnet)),
            ("bitcoin", "testnet4", Some(crate::melt::LightningNetwork::Testnet)),
            ("bitcoin", "regtest", Some(crate::melt::LightningNetwork::Regtest)),
            ("bitcoin", "SIMNET", Some(crate::melt::LightningNetwork::Simnet)),
            ("bitcoin", "signet", Some(crate::melt::LightningNetwork::Signet)),
            ("bitcoin", "unknown", None),
            ("litecoin", "mainnet", None),
        ] {
            assert_eq!(
                crate::melt::LightningNetwork::from_lnd_chain(chain, network),
                expected,
                "{chain}/{network}"
            );
        }

        assert_eq!(
            crate::melt::LightningNetwork::from(lightning_invoice::Currency::Bitcoin),
            crate::melt::LightningNetwork::Mainnet
        );
        assert_eq!(
            crate::melt::LightningNetwork::from(lightning_invoice::Currency::BitcoinTestnet),
            crate::melt::LightningNetwork::Testnet
        );
        assert_eq!(
            crate::melt::LightningNetwork::from(lightning_invoice::Currency::Regtest),
            crate::melt::LightningNetwork::Regtest
        );
        assert_eq!(
            crate::melt::LightningNetwork::from(lightning_invoice::Currency::Simnet),
            crate::melt::LightningNetwork::Simnet
        );
        assert_eq!(
            crate::melt::LightningNetwork::from(lightning_invoice::Currency::Signet),
            crate::melt::LightningNetwork::Signet
        );

        assert_eq!(
            crate::melt::InvalidNodePubkey.to_string(),
            "is not a 33-byte compressed secp256k1 public key"
        );

        let hex_lower = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let parsed_lower = crate::melt::NodePubkey::from_hex(hex_lower).unwrap();
        let expected_bytes = parsed_lower.to_compressed_bytes();
        assert_eq!(expected_bytes[0], 0x02);
        assert_eq!(crate::melt::NodePubkey::from_bytes(expected_bytes).unwrap(), parsed_lower);

        let hex_upper = "0379BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798";
        let parsed_upper = crate::melt::NodePubkey::from_hex(hex_upper).unwrap();
        let mut expected_upper = expected_bytes;
        expected_upper[0] = 0x03;
        assert_eq!(parsed_upper.to_compressed_bytes(), expected_upper);
        assert_eq!(crate::melt::NodePubkey::from_bytes(expected_upper).unwrap(), parsed_upper);

        assert!(crate::melt::NodePubkey::from_bytes([0x04; 33]).is_err());
        assert!(crate::melt::NodePubkey::from_bytes([0x00; 33]).is_err());
        let mut off_curve = [0xff_u8; crate::melt::NODE_PUBKEY_BYTES];
        off_curve[0] = 0x02;
        assert!(crate::melt::NodePubkey::from_bytes(off_curve).is_err());
        let mut not_on_curve = [0_u8; crate::melt::NODE_PUBKEY_BYTES];
        not_on_curve[0] = 0x02;
        not_on_curve[32] = 0x05;
        assert!(crate::melt::NodePubkey::from_bytes(not_on_curve).is_err());

        assert!(crate::melt::NodePubkey::from_hex("02").is_err());
        assert!(crate::melt::NodePubkey::from_hex(&format!("{hex_lower}00")).is_err());
        assert!(
            crate::melt::NodePubkey::from_hex(
                "02zzbe667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
            )
            .is_err()
        );
        assert!(
            crate::melt::NodePubkey::from_hex(
                "02+1be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
            )
            .is_err()
        );
        assert!(
            crate::melt::NodePubkey::from_hex(
                "0479be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
            )
            .is_err()
        );
        assert!(
            crate::melt::NodePubkey::from_hex(
                "02ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
            )
            .is_err()
        );
    }

    fn make_proof_with_secret(
        mint_keys: &crate::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
        secret_text: &str,
        witness: Option<database::queries::proofs::ProofWitness>,
    ) -> crate::swap::ProofInput {
        let derived = mint_keys.active_keyset_for(keyset).unwrap();
        let amount = database::queries::Denomination::new(amount).unwrap();
        let secret_key = derived.secret_key(amount);
        let secret =
            database::queries::proofs::ProofSecret::try_from(secret_text.to_owned()).unwrap();
        let hashed_secret = cashu::hash_to_curve(secret_text.as_bytes()).unwrap();
        let signature = cashu::sign(secret_key, &hashed_secret);
        crate::swap::ProofInput {
            amount,
            keyset_id: keyset.keyset_id().get(),
            secret,
            signature,
            witness,
        }
    }

    #[tokio::test]
    async fn melt_rejects_quote_keysets_c_balance_and_over_cap_without_schnorr() {
        let test_database = database::testing::test_database().await;
        let now = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_900_000_000));
        let clock = {
            let now = std::sync::Arc::clone(&now);
            std::sync::Arc::new(move || {
                time::OffsetDateTime::from_unix_timestamp(
                    now.load(std::sync::atomic::Ordering::SeqCst),
                )
                .unwrap()
            })
        };
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let pool = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
            clock,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), crate::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let max_keys = u8::try_from(cashu::SPENDING_CONDITION_KEYS_MAX).unwrap();
        let p2pk_pubkeys: Vec<String> = (1_u8..=max_keys)
            .map(|byte| cashu::SecretKey::from_bytes(&[byte; 32]).unwrap().public_key().to_hex())
            .collect();
        let mut pubkeys_tag = vec!["pubkeys".to_owned()];
        pubkeys_tag.extend(p2pk_pubkeys[1..].iter().cloned());
        let heavy_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "melt-dos-heavy-p2pk-unique",
                "data": p2pk_pubkeys[0],
                "tags": [pubkeys_tag, ["n_sigs", "8"]],
            }
        ])
        .to_string();

        let make_junk_sig = |seed: u8| {
            let sk = cashu::SecretKey::from_bytes(&[seed; 32]).unwrap();
            cashu::sign_schnorr_message(&sk, &[seed, 0xca, 0xfe]).to_hex()
        };
        let within_cap_sigs: Vec<String> = (0..cashu::SPENDING_CONDITION_SIGNATURES_MAX)
            .map(|offset| make_junk_sig(u8::try_from(100 + offset).unwrap()))
            .collect();
        let within_cap_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": within_cap_sigs }).to_string(),
        )
        .unwrap();

        let mut over_cap_sigs = within_cap_sigs;
        over_cap_sigs.push(make_junk_sig(200));
        let over_cap_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": over_cap_sigs }).to_string(),
        )
        .unwrap();

        let valid_heavy_16 = make_proof_with_secret(
            &mint_keys,
            &keyset,
            16,
            &heavy_secret,
            Some(within_cap_witness.clone()),
        );
        let valid_heavy_8 =
            make_proof_with_secret(&mint_keys, &keyset, 8, &heavy_secret, Some(within_cap_witness));
        let (valid_blank, _, _) = make_blank_output(keyset.keyset_id().get(), "dos-blank");

        let mut unknown_v2_bytes = [0x99_u8; cashu::KEYSET_ID_V2_BYTES];
        unknown_v2_bytes[0] = 0x01;
        let unknown_v2_id = cashu::KeysetId::from_bytes(&unknown_v2_bytes).unwrap();
        let unknown_v1_id =
            cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();

        let probe = cashu::testing::SchnorrVerificationProbe::for_message(heavy_secret.as_bytes());

        let unknown_quote_id = crate::melt::MeltQuoteId(database::types::Uuidv7::new(pool.now()));
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    unknown_quote_id,
                    vec![valid_heavy_16.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::NotFound
        );
        assert_eq!(probe.count(), 0);

        let mut unknown_v1_input = valid_heavy_16.clone();
        unknown_v1_input.keyset_id = unknown_v1_id;
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    unknown_quote_id,
                    vec![unknown_v1_input.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::NotFound
        );
        assert_eq!(probe.count(), 0);

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xd1; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, 1_900_000_000, 120);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice.clone(),
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let crate::melt::QuoteOutcome::Quoted { quote_id: duplicate_hash_quote_id, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice,
                    None,
                    &test_node_info(),
                ),
            )
            .await
            .unwrap()
        else {
            panic!("expected second Quoted for same payment hash");
        };

        let mut unknown_v2_input = valid_heavy_16.clone();
        unknown_v2_input.keyset_id = unknown_v2_id;
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &mint_keys, quote_id, vec![unknown_v2_input], Vec::new(),),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &mint_keys, quote_id, vec![unknown_v1_input], Vec::new(),),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let mut second_unknown = make_proof(&mint_keys, &keyset, 8, "dos-second-unknown");
        second_unknown.keyset_id = unknown_v2_id;
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![valid_heavy_16.clone(), second_unknown],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let (unknown_v2_blank, _, _) = make_blank_output(unknown_v2_id, "dos-out-unknown-v2");
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![valid_heavy_16.clone()],
                    vec![unknown_v2_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let (unknown_v1_blank, _, _) = make_blank_output(unknown_v1_id, "dos-out-unknown-v1");
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![valid_heavy_16.clone()],
                    vec![unknown_v1_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let mut bad_c_input = valid_heavy_16.clone();
        bad_c_input.signature = valid_blank.blinded_message;
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![bad_c_input.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::ProofVerificationFailed
        );
        assert_eq!(probe.count(), 0);

        let cold_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        assert!(cold_keys.cached_keyset(keyset.keyset_id().get()).is_none());
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &cold_keys, quote_id, vec![bad_c_input], Vec::new()),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::ProofVerificationFailed
        );
        assert_eq!(probe.count(), 0);

        let mut second_bad_c = make_proof(&mint_keys, &keyset, 8, "dos-second-bad-c");
        second_bad_c.signature = valid_blank.blinded_message;
        let cold_keys_multi =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        assert!(cold_keys_multi.cached_keyset(keyset.keyset_id().get()).is_none());
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &cold_keys_multi,
                    quote_id,
                    vec![valid_heavy_16.clone(), second_bad_c],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::ProofVerificationFailed
        );
        assert_eq!(probe.count(), 0);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &mint_keys, quote_id, vec![valid_heavy_8], Vec::new(),),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Unbalanced
        );
        assert_eq!(probe.count(), 0);

        let mut over_cap_input = valid_heavy_16.clone();
        over_cap_input.witness = Some(over_cap_witness);
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &mint_keys, quote_id, vec![over_cap_input], Vec::new()),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::TooManySignatures,
            )
        );
        assert_eq!(probe.count(), 0);

        let one_sig_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "melt-dos-one-sig-cap",
                "data": p2pk_pubkeys[0],
            }
        ])
        .to_string();
        let one_sig_probe =
            cashu::testing::SchnorrVerificationProbe::for_message(one_sig_secret.as_bytes());
        let three_junk_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({
                "signatures": [make_junk_sig(210), make_junk_sig(211), make_junk_sig(212)],
            })
            .to_string(),
        )
        .unwrap();
        let one_sig_input = make_proof_with_secret(
            &mint_keys,
            &keyset,
            16,
            &one_sig_secret,
            Some(three_junk_witness),
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &mint_keys, quote_id, vec![one_sig_input], Vec::new()),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::TooManySignatures,
            )
        );
        assert_eq!(one_sig_probe.count(), 0);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![valid_heavy_16.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::InsufficientSignatures,
            )
        );
        let expected_bound_checks =
            (cashu::SPENDING_CONDITION_KEYS_MAX - 8 + 1) * cashu::SPENDING_CONDITION_SIGNATURES_MAX;
        assert_eq!(probe.count(), expected_bound_checks);

        let short_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xd2; 32]);
        let short_invoice = signed_invoice(Some(10_000), short_preimage, 1_900_000_000, 60);
        let crate::melt::QuoteOutcome::Quoted { quote_id: expired_quote_id, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    short_invoice,
                    None,
                    &test_node_info(),
                ),
            )
            .await
            .unwrap()
        else {
            panic!("expected Quoted");
        };
        now.store(1_900_000_060, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    expired_quote_id,
                    vec![valid_heavy_16.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Expired
        );
        assert_eq!(probe.count(), expected_bound_checks);

        let alice_secret = cashu::SecretKey::from_bytes(&[0x21; 32]).unwrap();
        let p2pk_single_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "melt-replay-p2pk-unique",
                "data": alice_secret.public_key().to_hex(),
            }
        ])
        .to_string();
        let replay_probe =
            cashu::testing::SchnorrVerificationProbe::for_message(p2pk_single_secret.as_bytes());
        let replay_sig = cashu::sign_schnorr_message(&alice_secret, p2pk_single_secret.as_bytes());
        let replay_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": [replay_sig.to_hex()] }).to_string(),
        )
        .unwrap();
        let p2pk_proof = make_proof_with_secret(
            &mint_keys,
            &keyset,
            16,
            &p2pk_single_secret,
            Some(replay_witness),
        );
        assert!(matches!(
            database::within(
                database::Budget::of(2),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![p2pk_proof.clone()],
                    vec![valid_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));
        assert_eq!(replay_probe.count(), 1);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![valid_heavy_16.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::QuotePending
        );
        assert_eq!(probe.count(), expected_bound_checks);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    duplicate_hash_quote_id,
                    vec![valid_heavy_16.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::QuotePending
        );
        assert_eq!(probe.count(), expected_bound_checks);

        assert!(matches!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![p2pk_proof.clone()],
                    vec![valid_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));
        assert_eq!(replay_probe.count(), 1);

        assert!(matches!(
            database::within(
                database::Budget::of(2),
                crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
            )
            .await
            .unwrap(),
            crate::melt::SettleOutcome::Settled { change_count: 1, .. }
        ));

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    quote_id,
                    vec![valid_heavy_16.clone()],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::AlreadyPaid
        );
        assert_eq!(probe.count(), expected_bound_checks);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &pool,
                    &mint_keys,
                    duplicate_hash_quote_id,
                    vec![valid_heavy_16],
                    Vec::new(),
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::AlreadyPaid
        );
        assert_eq!(probe.count(), expected_bound_checks);

        assert!(matches!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(&pool, &mint_keys, quote_id, vec![p2pk_proof], vec![valid_blank]),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Replayed { ref change, .. } if change.len() == 1
        ));
        assert_eq!(replay_probe.count(), 1);
    }

    #[tokio::test]
    async fn melt_rejects_inactive_output_keyset_across_rotation_without_schnorr_once_cached() {
        let setup = crate::admin_sessions::tests::setup().await;
        let leader_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let follower_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(initial) = database::within(
            database::Budget::of(1),
            crate::keysets::boot(&setup.database, &leader_keys),
        )
        .await
        .unwrap() else {
            panic!("expected CreatedInitial");
        };

        let future_seconds: u64 = 2_000_000_000;
        let preimage_warm = database::queries::melt_quotes::PaymentPreimage::new([0xe1; 32]);
        let invoice_warm = signed_invoice(Some(10_000), preimage_warm, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: warm_quote, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &setup.database,
                database::queries::keysets::MintUnit::Sat,
                invoice_warm,
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let warm_proof = make_proof(&leader_keys, &initial, 16, "rotate-warm-proof");
        let (warm_blank, _, _) = make_blank_output(initial.keyset_id().get(), "rotate-warm-blank");
        assert!(matches!(
            database::within(
                database::Budget::of(2),
                crate::melt::melt(
                    &setup.database,
                    &follower_keys,
                    warm_quote,
                    vec![warm_proof],
                    vec![warm_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator =
            crate::admin_permissions::tests::other(&setup, "melt-rotate-operator@example.com")
                .await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let make_password_proof = || {
            crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
                password: password::Password::try_from(
                    crate::admin_sessions::tests::NEW.to_owned(),
                )
                .unwrap(),
                offered: crate::admin_totp::Offered::Nothing,
                client_address: crate::admin_sessions::tests::client_address(),
            })
        };
        assert_eq!(
            crate::admin_permissions::grant(
                &setup.database,
                &step_up_keys,
                &first_admin.token,
                make_password_proof(),
                crate::admin_permissions::Grant {
                    admin: operator.public_id,
                    permission: crate::admin_permissions::Permission::ROTATE_KEYSET,
                    expiry: database::queries::admin_user_permissions::Expiry::Never,
                },
            )
            .await
            .unwrap(),
            crate::admin_permissions::GrantOutcome::Granted
        );
        let crate::keysets::RotateOutcome::Rotated(next_active) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &leader_keys,
            &operator.token,
            make_password_proof(),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let preimage_after = database::queries::melt_quotes::PaymentPreimage::new([0xe2; 32]);
        let invoice_after = signed_invoice(Some(10_000), preimage_after, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: after_quote, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &setup.database,
                database::queries::keysets::MintUnit::Sat,
                invoice_after,
                None,
                &test_node_info(),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let stale_input = make_proof(&leader_keys, &initial, 16, "rotate-stale-input");
        let (old_blank, _, _) = make_blank_output(initial.keyset_id().get(), "rotate-old-blank");
        assert_eq!(
            database::within(
                database::Budget::of(2),
                crate::melt::melt(
                    &setup.database,
                    &follower_keys,
                    after_quote,
                    vec![stale_input.clone()],
                    vec![old_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::InactiveKeyset
        );

        let p2pk_sk = cashu::SecretKey::from_bytes(&[0x33; 32]).unwrap();
        let p2pk_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "melt-inactive-out-no-schnorr",
                "data": p2pk_sk.public_key().to_hex(),
            }
        ])
        .to_string();
        let probe = cashu::testing::SchnorrVerificationProbe::for_message(p2pk_secret.as_bytes());
        let p2pk_junk = cashu::sign_schnorr_message(&p2pk_sk, b"wrong-msg").to_hex();
        let p2pk_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": [p2pk_junk] }).to_string(),
        )
        .unwrap();
        let p2pk_input =
            make_proof_with_secret(&leader_keys, &initial, 16, &p2pk_secret, Some(p2pk_witness));
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::melt(
                    &setup.database,
                    &follower_keys,
                    after_quote,
                    vec![p2pk_input],
                    vec![old_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::InactiveKeyset
        );
        assert_eq!(probe.count(), 0);

        let (new_blank, _, _) =
            make_blank_output(next_active.keyset_id().get(), "rotate-new-blank");
        assert!(matches!(
            database::within(
                database::Budget::of(2),
                crate::melt::melt(
                    &setup.database,
                    &follower_keys,
                    after_quote,
                    vec![stale_input],
                    vec![new_blank],
                ),
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));
    }

    #[tokio::test]
    async fn concurrent_settles_with_change_return_one_settled_and_one_already_settled() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x7a; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &node_info,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof = make_proof(&mint_keys, &keyset, 16, "conc-settle-change-16");
        let (blank_a, secret_a, blinding_a) =
            make_blank_output(keyset.keyset_id().get(), "conc-settle-change-a");
        let (blank_b, secret_b, blinding_b) =
            make_blank_output(keyset.keyset_id().get(), "conc-settle-change-b");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], vec![blank_a, blank_b]),
        )
        .await
        .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap()
            }));
        }

        let mut settled_count = 0_usize;
        let mut already_settled = 0_usize;
        for handle in handles {
            match handle.await.unwrap() {
                crate::melt::SettleOutcome::Settled { change_count, .. } => {
                    assert_eq!(change_count, 2);
                    settled_count += 1;
                },
                crate::melt::SettleOutcome::AlreadySettled => already_settled += 1,
                other => panic!("unexpected concurrent settle outcome: {other:?}"),
            }
        }
        assert_eq!(settled_count, 1);
        assert_eq!(already_settled, 1);

        let crate::melt::FindQuoteOutcome::Found(snapshot) =
            database::within(database::Budget::of(1), crate::melt::find_quote(&pool, quote_id))
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        assert_eq!(snapshot.change.len(), 2);
        assert_eq!(snapshot.change[0].amount.get() + snapshot.change[1].amount.get(), 6);
        let derived = mint_keys.active_keyset_for(&keyset).unwrap();
        for (signature, (blank, secret, blinding)) in snapshot
            .change
            .iter()
            .zip([(blank_a, secret_a, blinding_a), (blank_b, secret_b, blinding_b)])
        {
            let keypair = derived.keypair(signature.amount);
            let public_key = keypair.public_key();
            assert!(
                cashu::verify_dleq_blind_signature(
                    cashu::BlindSignature {
                        mint_public_key: &public_key,
                        blinded_message: &blank.blinded_message,
                        blinded_signature: &signature.blinded_signature,
                    },
                    &signature.dleq,
                )
                .is_ok()
            );
            let unblinded =
                cashu::unblind(&signature.blinded_signature, &blinding, &public_key).unwrap();
            assert!(cashu::verify(keypair.secret_key(), secret.as_bytes(), &unblinded).is_ok());
        }
    }

    #[tokio::test]
    async fn settle_returns_not_pending_without_persisting_signatures_when_unpaid_before_commit() {
        let (test_database, pool, mint_keys, keyset) = setup(4).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x7b; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &node_info,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof = make_proof(&mint_keys, &keyset, 16, "unpaid-race-16");
        let (blank_a, _, _) = make_blank_output(keyset.keyset_id().get(), "unpaid-race-a");
        let (blank_b, _, _) = make_blank_output(keyset.keyset_id().get(), "unpaid-race-b");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], vec![blank_a, blank_b]),
        )
        .await
        .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });

        client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        let locked_id: i64 = client
            .query_one("SELECT id FROM melt_quotes WHERE id = $1 FOR UPDATE", &[&*quote.id()])
            .await
            .unwrap()
            .get(0);
        assert_eq!(locked_id, *quote.id());

        let settle_task = tokio::spawn({
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            async move {
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap()
            }
        });

        wait_for_peer_lock(&client).await;

        client
            .execute("DELETE FROM proofs WHERE melt_quote_id = $1", &[&*quote.id()])
            .await
            .unwrap();
        client
            .execute("DELETE FROM melt_change_outputs WHERE melt_quote_id = $1", &[&*quote.id()])
            .await
            .unwrap();
        client
            .execute(
                "UPDATE melt_quotes
                    SET pending_at = NULL,
                        pay_message_id = NULL,
                        request_digest = NULL,
                        state_version = state_version + 1
                  WHERE id = $1",
                &[&*quote.id()],
            )
            .await
            .unwrap();
        client.batch_execute("COMMIT").await.unwrap();

        let outcome = settle_task.await.unwrap();
        assert_eq!(outcome, crate::melt::SettleOutcome::NotPending);

        let persisted = pool
            .read(async move |connection| {
                database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote.id(),
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(persisted, Vec::new());

        drop(client);
        connection_task.await.unwrap();
    }

    #[tokio::test]
    async fn settle_returns_not_pending_without_persisting_signatures_when_remelted_before_commit()
    {
        let (test_database, pool, mint_keys, keyset) = setup(4).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x7c; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &node_info,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof_v1 = make_proof(&mint_keys, &keyset, 16, "remelt-race-v1-16");
        let (blank_v1_a, _, _) = make_blank_output(keyset.keyset_id().get(), "remelt-race-v1-a");
        let (blank_v1_b, _, _) = make_blank_output(keyset.keyset_id().get(), "remelt-race-v1-b");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_v1],
                vec![blank_v1_a, blank_v1_b],
            ),
        )
        .await
        .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });

        client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        let locked_id: i64 = client
            .query_one("SELECT id FROM melt_quotes WHERE id = $1 FOR UPDATE", &[&*quote.id()])
            .await
            .unwrap()
            .get(0);
        assert_eq!(locked_id, *quote.id());

        let settle_task = tokio::spawn({
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            async move {
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap()
            }
        });

        wait_for_peer_lock(&client).await;

        client
            .execute(
                "UPDATE melt_quotes SET state_version = state_version + 2 WHERE id = $1",
                &[&*quote.id()],
            )
            .await
            .unwrap();
        client.batch_execute("COMMIT").await.unwrap();

        let outcome = settle_task.await.unwrap();
        assert_eq!(outcome, crate::melt::SettleOutcome::NotPending);

        let quote_row_id = quote.id();
        let persisted = pool
            .read(async move |connection| {
                database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote_row_id,
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(persisted, Vec::new());

        let remaining_proofs = pool
            .read(async move |connection| {
                database::queries::proofs::find_by_melt_quote(connection, quote_row_id).await
            })
            .await
            .unwrap();
        assert_eq!(remaining_proofs.len(), 1);
        assert_eq!(remaining_proofs[0].state(), &database::queries::proofs::ProofState::Pending);

        let remaining_blanks = pool
            .read(async move |connection| {
                database::queries::melt_quotes::find_change_outputs_by_melt_quote(
                    connection,
                    quote_row_id,
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(remaining_blanks.len(), 2);

        drop(client);
        connection_task.await.unwrap();
    }

    async fn only_pending_melt(pool: &database::Pool) -> crate::melt::PendingMelt {
        let page = database::within(
            database::Budget::of(1),
            crate::melt::stale_pending_melts(
                pool,
                std::time::Duration::ZERO,
                None,
                crate::melt::PENDING_SETTLE_BATCH_MAX,
            ),
        )
        .await
        .unwrap();
        let [melt] = page.melts[..] else {
            panic!("expected one pending melt, got {}", page.melts.len());
        };
        melt
    }

    #[tokio::test]
    async fn reconcile_failed_guards_live_outbox_and_unlocks_when_not_live() {
        let (test_database, pool, mint_keys, keyset) = setup(2).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x8a; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &node_info,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let input = make_proof(&mint_keys, &keyset, 16, "reconcile-failed-guard");
        let crate::melt::MeltOutcome::Sent { quote } = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![input], Vec::new()),
        )
        .await
        .unwrap() else {
            panic!("expected Sent");
        };
        let database::queries::melt_quotes::MeltQuoteState::Pending { pay_message_id, .. } =
            quote.state()
        else {
            panic!("expected Pending");
        };
        let mut melt = only_pending_melt(&pool).await;
        assert_eq!(melt.quote.quote_digest(), quote.quote_digest());
        assert_eq!(melt.quote.state_version(), quote.state_version());
        assert_eq!(melt.quote.pay_message_id(), pay_message_id);
        assert_eq!(melt.outbox_state, database::queries::outbox::MessageState::Live);
        let reconcile = async |melt: &crate::melt::PendingMelt| {
            database::within(database::Budget::of(1), crate::melt::reconcile_failed(&pool, melt))
                .await
                .unwrap()
        };
        assert_eq!(reconcile(&melt).await, crate::melt::FailOutcome::DispatchInProgress);

        melt.outbox_state = database::queries::outbox::MessageState::Dead { revivals: 0 };
        assert_eq!(reconcile(&melt).await, crate::melt::FailOutcome::DispatchInProgress);

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);
        let deleted = pg.execute("DELETE FROM outbox WHERE id = $1", &[&*pay_message_id]).await;
        assert_eq!(deleted.unwrap(), 1);
        drop(pg);
        pg_task.await.unwrap().unwrap();

        assert_eq!(reconcile(&melt).await, crate::melt::FailOutcome::DispatchChanged);
        melt.outbox_state = database::queries::outbox::MessageState::Finished;
        assert!(matches!(reconcile(&melt).await, crate::melt::FailOutcome::Failed { .. }));
    }

    #[tokio::test]
    async fn settle_and_fail_delete_inactive_outbox_rows_and_leave_live_rows_untouched() {
        let (test_database, pool, mint_keys, keyset) = setup(2).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;
        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);

        let make_pending = |tag: u8, secret_label: &str| {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let secret_label = secret_label.to_owned();
            async move {
                let preimage = database::queries::melt_quotes::PaymentPreimage::new([tag; 32]);
                let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
                let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice,
                    None,
                    &node_info,
                )
                .await
                .unwrap() else {
                    panic!("expected Quoted");
                };
                let input = make_proof(&mint_keys, &keyset, 16, &secret_label);
                let crate::melt::MeltOutcome::Sent { quote } =
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![input], Vec::new())
                        .await
                        .unwrap()
                else {
                    panic!("expected Sent");
                };
                let database::queries::melt_quotes::MeltQuoteState::Pending {
                    pay_message_id, ..
                } = quote.state()
                else {
                    panic!("expected Pending");
                };
                (*quote, pay_message_id, preimage)
            }
        };

        let (quote_dead_fail, dead_fail_id, _) = make_pending(0xa1, "dead-fail").await;
        pg.execute(
            "UPDATE outbox SET dead_at = now(), attempts = tries_max, last_error = 'boom' \
             WHERE id = $1",
            &[&*dead_fail_id],
        )
        .await
        .unwrap();
        let pending = only_pending_melt(&pool).await;
        assert_eq!(pending.quote.quote_digest(), quote_dead_fail.quote_digest());
        assert_eq!(
            pending.outbox_state,
            database::queries::outbox::MessageState::Dead { revivals: 0 }
        );
        assert!(matches!(
            crate::melt::reconcile_failed(&pool, &pending).await.unwrap(),
            crate::melt::FailOutcome::Failed { .. }
        ));
        let state = pool
            .read(async move |connection| {
                database::queries::outbox::message_states(connection, &[dead_fail_id]).await
            })
            .await
            .unwrap();
        assert_eq!(
            state.get(&dead_fail_id),
            Some(&database::queries::outbox::MessageState::Finished)
        );

        let (quote_dead_settle, dead_settle_id, preimage_dead_settle) =
            make_pending(0xa2, "dead-settle").await;
        pg.execute(
            "UPDATE outbox SET dead_at = now(), attempts = tries_max, last_error = 'boom' \
             WHERE id = $1",
            &[&*dead_settle_id],
        )
        .await
        .unwrap();
        assert!(matches!(
            crate::melt::settled(
                &pool,
                &mint_keys,
                quote_dead_settle.quote_digest(),
                preimage_dead_settle,
                0,
            )
            .await
            .unwrap(),
            crate::melt::SettleOutcome::Settled { .. }
        ));
        let state = pool
            .read(async move |connection| {
                database::queries::outbox::message_states(connection, &[dead_settle_id]).await
            })
            .await
            .unwrap();
        assert_eq!(
            state.get(&dead_settle_id),
            Some(&database::queries::outbox::MessageState::Finished)
        );

        let (quote_live_settle, live_settle_id, preimage_live_settle) =
            make_pending(0xa3, "live-settle").await;
        assert!(matches!(
            crate::melt::settled(
                &pool,
                &mint_keys,
                quote_live_settle.quote_digest(),
                preimage_live_settle,
                0,
            )
            .await
            .unwrap(),
            crate::melt::SettleOutcome::Settled { .. }
        ));
        let state = pool
            .read(async move |connection| {
                database::queries::outbox::message_states(connection, &[live_settle_id]).await
            })
            .await
            .unwrap();
        assert_eq!(
            state.get(&live_settle_id),
            Some(&database::queries::outbox::MessageState::Live)
        );

        let (quote_live_fail, live_fail_id, _) = make_pending(0xa4, "live-fail").await;
        assert!(matches!(
            crate::melt::failed(
                &pool,
                quote_live_fail.quote_digest(),
                quote_live_fail.state_version(),
            )
            .await
            .unwrap(),
            crate::melt::FailOutcome::Failed { .. }
        ));
        let state = pool
            .read(async move |connection| {
                database::queries::outbox::message_states(connection, &[live_fail_id]).await
            })
            .await
            .unwrap();
        assert_eq!(state.get(&live_fail_id), Some(&database::queries::outbox::MessageState::Live));

        drop(pg);
        pg_task.await.unwrap().unwrap();
    }

    async fn measure_statements<T, Fut>(
        test_database: &database::testing::TestDatabase,
        run: impl FnOnce(database::Pool) -> Fut,
    ) -> (T, u64)
    where
        Fut: std::future::Future<Output = T>,
    {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let measure_pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            wait,
        )
        .unwrap();
        let value = run(measure_pool).await;

        meters.force_flush().unwrap();
        let finished = exporter.get_finished_metrics().unwrap();
        let last = finished.last().expect("measure_pool must emit metrics");
        let operations: u64 = last
            .scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == "db.client.operation.duration")
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::F64(
                    opentelemetry_sdk::metrics::data::MetricData::Histogram(histogram),
                ) = metric.data()
                else {
                    panic!("db.client.operation.duration is an f64 histogram");
                };
                histogram
                    .data_points()
                    .map(opentelemetry_sdk::metrics::data::HistogramDataPoint::count)
                    .collect::<Vec<_>>()
            })
            .sum();
        meters.shutdown().unwrap();
        (value, operations)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn melt_keeps_input_point_math_off_the_runtime_through_commit() {
        let (_test_database, pool, warm_keys, keyset) = setup(1).await;
        let cold_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        assert!(warm_keys.cached_keyset(keyset.keyset_id().get()).is_some());
        assert!(cold_keys.cached_keyset(keyset.keyset_id().get()).is_none());

        for (tag, keys) in [(1, &warm_keys), (2, &cold_keys)] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([tag; 32]);
            let invoice = signed_invoice(Some(8_000), preimage, 2_000_000_000, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &test_node_info(),
            )
            .await
            .unwrap() else {
                panic!("expected Quoted");
            };
            let inputs: Vec<_> = (0..crate::keysets::ARRAY_LENGTH_MAX_USIZE)
                .map(|i| make_proof(&warm_keys, &keyset, 1, &format!("point-math-{tag}-{i}")))
                .collect();
            let (blank, _, _) =
                make_blank_output(keyset.keyset_id().get(), &format!("point-math-{tag}"));

            let before = cashu::testing::point_calls_on_current_thread();
            let result = database::within(
                database::Budget::of(2),
                crate::melt::melt(&pool, keys, quote_id, inputs, vec![blank]),
            )
            .await
            .unwrap();
            assert!(matches!(result, crate::melt::MeltOutcome::Sent { .. }));
            assert_eq!(cashu::testing::point_calls_on_current_thread(), before);
            assert!(keys.cached_keyset(keyset.keyset_id().get()).is_some());
        }
    }

    #[tokio::test]
    async fn a_cached_pause_refuses_new_melts_in_preflight_and_still_answers_replays() {
        let (_test_database, pool, mint_keys, keyset) = setup(1).await;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x90; 32]);
        let invoice = signed_invoice(Some(8_000), preimage, 2_000_000_000, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            invoice,
            None,
            &test_node_info(),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let proof = make_proof(&mint_keys, &keyset, 16, "cached-pause");
        let running = crate::operational_controls::ControlsCache::default();
        let paused = crate::operational_controls::ControlsCache::new(
            crate::operational_controls::VersionedSnapshot {
                state_version: 1,
                snapshot: crate::operational_controls::Snapshot {
                    melt_disabled: true,
                    ..crate::operational_controls::Snapshot::default()
                },
            },
        );
        let melt = async |controls: &crate::operational_controls::ControlsCache, budget| {
            let inputs = crate::swap::SwapBatch::try_from_vec(vec![proof.clone()]).unwrap();
            let outputs = crate::swap::QueryBatch::try_from_vec(Vec::new()).unwrap();
            database::within(
                budget,
                crate::melt::melt_batched(&pool, &mint_keys, controls, quote_id, inputs, outputs),
            )
            .await
            .unwrap()
        };

        let refused = melt(&paused, database::Budget::of(1)).await;
        assert_eq!(refused, crate::melt::MeltOutcome::MeltDisabled);

        let sent = melt(&running, database::Budget::of(2)).await;
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));
        let pending_replay = melt(&paused, database::Budget::of(1)).await;
        assert!(matches!(pending_replay, crate::melt::MeltOutcome::Sent { .. }));

        let settled = database::within(
            database::Budget::of(2),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
        )
        .await
        .unwrap();
        assert!(matches!(settled, crate::melt::SettleOutcome::Settled { .. }));
        let paid_replay = melt(&paused, database::Budget::of(1)).await;
        assert!(matches!(paid_replay, crate::melt::MeltOutcome::Replayed { .. }));
    }

    #[tokio::test]
    async fn warm_and_cold_melt_and_settle_statement_counts_and_cache_behavior() {
        let (test_database, pool, mint_keys, keyset) = setup(2).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;

        let preimage_with_change = database::queries::melt_quotes::PaymentPreimage::new([0x91; 32]);
        let invoice_with_change =
            signed_invoice(Some(8_000), preimage_with_change, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_with_change, .. } =
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice_with_change,
                None,
                &node_info,
            )
            .await
            .unwrap()
        else {
            panic!("expected Quoted");
        };
        let proof_with_change = make_proof(&mint_keys, &keyset, 16, "count-with-change");
        let (blank_with_change, _, _) =
            make_blank_output(keyset.keyset_id().get(), "count-blank-with-change");

        let (sent_with_change, melt_with_change_statements) =
            measure_statements(&test_database, |measure_pool| {
                let keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    database::within(
                        database::Budget::of(2),
                        crate::melt::melt(
                            &measure_pool,
                            &keys,
                            quote_with_change,
                            vec![proof_with_change],
                            vec![blank_with_change],
                        ),
                    )
                    .await
                    .unwrap()
                }
            })
            .await;
        assert!(matches!(sent_with_change, crate::melt::MeltOutcome::Sent { .. }));
        assert_eq!(melt_with_change_statements, 14);

        let (warm_settled, warm_settle_statements) =
            measure_statements(&test_database, |measure_pool| {
                let keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    database::within(
                        database::Budget::of(2),
                        crate::melt::settled(
                            &measure_pool,
                            &keys,
                            quote_with_change.digest(),
                            preimage_with_change,
                            2,
                        ),
                    )
                    .await
                    .unwrap()
                }
            })
            .await;
        assert!(matches!(
            warm_settled,
            crate::melt::SettleOutcome::Settled { change_count: 1, .. }
        ));
        assert_eq!(warm_settle_statements, 12);

        let preimage_no_change = database::queries::melt_quotes::PaymentPreimage::new([0x92; 32]);
        let invoice_no_change =
            signed_invoice(Some(8_000), preimage_no_change, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_no_change, .. } =
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice_no_change,
                None,
                &node_info,
            )
            .await
            .unwrap()
        else {
            panic!("expected Quoted");
        };
        let proof_no_change = make_proof(&mint_keys, &keyset, 16, "count-no-change");

        let (sent_no_change, melt_no_change_statements) =
            measure_statements(&test_database, |measure_pool| {
                let keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    database::within(
                        database::Budget::of(2),
                        crate::melt::melt(
                            &measure_pool,
                            &keys,
                            quote_no_change,
                            vec![proof_no_change],
                            Vec::new(),
                        ),
                    )
                    .await
                    .unwrap()
                }
            })
            .await;
        assert!(matches!(sent_no_change, crate::melt::MeltOutcome::Sent { .. }));
        assert_eq!(melt_no_change_statements, 11);

        let preimage_cold = database::queries::melt_quotes::PaymentPreimage::new([0x93; 32]);
        let invoice_cold = signed_invoice(Some(8_000), preimage_cold, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_cold, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            invoice_cold,
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let proof_cold = make_proof(&mint_keys, &keyset, 16, "count-cold");
        let (blank_cold, _, _) = make_blank_output(keyset.keyset_id().get(), "count-blank-cold");

        let cold_melt_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let (sent_cold, cold_melt_statements) =
            measure_statements(&test_database, |measure_pool| {
                let keys = std::sync::Arc::clone(&cold_melt_keys);
                async move {
                    database::within(
                        database::Budget::of(2),
                        crate::melt::melt(
                            &measure_pool,
                            &keys,
                            quote_cold,
                            vec![proof_cold],
                            vec![blank_cold],
                        ),
                    )
                    .await
                    .unwrap()
                }
            })
            .await;
        assert!(matches!(sent_cold, crate::melt::MeltOutcome::Sent { .. }));
        assert_eq!(cold_melt_statements, 15);
        let (cached_after_melt, missing_after_melt) =
            cold_melt_keys.cached_metadata(&[keyset.keyset_id()]);
        assert_eq!(missing_after_melt, Vec::new());
        assert_eq!(
            cached_after_melt.get(&keyset.keyset_id()),
            Some(&crate::keysets::CachedKeyset::Active(keyset))
        );

        let cold_settle_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let (cold_settled, cold_settle_statements) =
            measure_statements(&test_database, |measure_pool| {
                let keys = std::sync::Arc::clone(&cold_settle_keys);
                async move {
                    database::within(
                        database::Budget::of(2),
                        crate::melt::settled(
                            &measure_pool,
                            &keys,
                            quote_cold.digest(),
                            preimage_cold,
                            2,
                        ),
                    )
                    .await
                    .unwrap()
                }
            })
            .await;
        assert!(matches!(
            cold_settled,
            crate::melt::SettleOutcome::Settled { change_count: 1, .. }
        ));
        assert_eq!(cold_settle_statements, warm_settle_statements + 1);
        let (cached_after_settle, missing_after_settle) =
            cold_settle_keys.cached_metadata_by_row_ids(&[keyset.id()]);
        assert_eq!(missing_after_settle, Vec::new());
        assert_eq!(
            cached_after_settle.get(&keyset.id()),
            Some(&crate::keysets::CachedKeyset::Active(keyset))
        );
    }

    #[tokio::test]
    async fn melt_nut19_replay_succeeds_after_rotation_and_stale_cache_rejects_inactive_output() {
        let admin_setup = crate::admin_sessions::tests::setup().await;
        let node_info = test_node_info();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&admin_setup.database, &mint_keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let stale_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        stale_keys.cache_metadata(&[database::queries::keysets::Keyset::Active(initial)]);

        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x94; 32]);
        let invoice = signed_invoice(Some(8_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = crate::melt::quote(
            &admin_setup.database,
            database::queries::keysets::MintUnit::Sat,
            invoice,
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof_paid = make_proof(&mint_keys, &initial, 16, "rotate-replay-paid");
        let (blank_paid, _, _) =
            make_blank_output(initial.keyset_id().get(), "rotate-replay-blank");

        let sent = crate::melt::melt(
            &admin_setup.database,
            &mint_keys,
            quote_id,
            vec![proof_paid.clone()],
            vec![blank_paid],
        )
        .await
        .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let settled =
            crate::melt::settled(&admin_setup.database, &mint_keys, quote_id.digest(), preimage, 2)
                .await
                .unwrap();
        assert!(matches!(settled, crate::melt::SettleOutcome::Settled { change_count: 1, .. }));

        let first_admin = crate::admin_permissions::tests::first(&admin_setup).await;
        let operator =
            crate::admin_permissions::tests::other(&admin_setup, "melt-rot@example.com").await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &admin_setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let password_proof = |plain: &str| {
            crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
                password: password::Password::try_from(plain.to_owned()).unwrap(),
                offered: crate::admin_totp::Offered::Nothing,
                client_address: crate::admin_sessions::tests::client_address(),
            })
        };
        assert_eq!(
            crate::admin_permissions::grant(
                &admin_setup.database,
                &step_up_keys,
                &first_admin.token,
                password_proof(crate::admin_sessions::tests::NEW),
                crate::admin_permissions::Grant {
                    admin: operator.public_id,
                    permission: crate::admin_permissions::Permission::ROTATE_KEYSET,
                    expiry: database::queries::admin_user_permissions::Expiry::Never,
                },
            )
            .await
            .unwrap(),
            crate::admin_permissions::GrantOutcome::Granted
        );
        let crate::keysets::RotateOutcome::Rotated(second) = crate::keysets::rotate(
            &admin_setup.database,
            &step_up_keys,
            &mint_keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let replayed_warm = crate::melt::melt(
            &admin_setup.database,
            &mint_keys,
            quote_id,
            vec![proof_paid.clone()],
            vec![blank_paid],
        )
        .await
        .unwrap();
        assert!(matches!(
            replayed_warm,
            crate::melt::MeltOutcome::Replayed { ref change, .. } if change.len() == 1
        ));

        let cold_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let replayed_cold = crate::melt::melt(
            &admin_setup.database,
            &cold_keys,
            quote_id,
            vec![proof_paid],
            vec![blank_paid],
        )
        .await
        .unwrap();
        assert_eq!(replayed_cold, replayed_warm);

        let preimage_fresh = database::queries::melt_quotes::PaymentPreimage::new([0x95; 32]);
        let invoice_fresh = signed_invoice(Some(8_000), preimage_fresh, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: fresh_quote, .. } = crate::melt::quote(
            &admin_setup.database,
            database::queries::keysets::MintUnit::Sat,
            invoice_fresh,
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        let proof_from_initial = make_proof(&mint_keys, &initial, 16, "rotate-fresh-input");
        let (inactive_blank, _, _) =
            make_blank_output(initial.keyset_id().get(), "rotate-inactive-blank");
        let (active_blank, _, _) =
            make_blank_output(second.keyset_id().get(), "rotate-active-blank");

        let refused_warm = crate::melt::melt(
            &admin_setup.database,
            &mint_keys,
            fresh_quote,
            vec![proof_from_initial.clone()],
            vec![inactive_blank],
        )
        .await
        .unwrap();
        assert_eq!(refused_warm, crate::melt::MeltOutcome::InactiveKeyset);

        let refused_stale = crate::melt::melt(
            &admin_setup.database,
            &stale_keys,
            fresh_quote,
            vec![proof_from_initial.clone()],
            vec![inactive_blank],
        )
        .await
        .unwrap();
        assert_eq!(refused_stale, crate::melt::MeltOutcome::InactiveKeyset);
        let (stale_after, _) = stale_keys.cached_metadata(&[initial.keyset_id()]);
        assert!(matches!(
            stale_after.get(&initial.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));

        let sent_rotated = crate::melt::melt(
            &admin_setup.database,
            &mint_keys,
            fresh_quote,
            vec![proof_from_initial],
            vec![active_blank],
        )
        .await
        .unwrap();
        assert!(matches!(sent_rotated, crate::melt::MeltOutcome::Sent { .. }));
    }

    #[tokio::test]
    async fn melt_committed_conflicts_classify_quote_proofs_and_outputs() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let node_info = test_node_info();
        let future_seconds: u64 = 2_000_000_000;

        let hash_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x96; 32]);
        let shared_invoice = signed_invoice(Some(8_000), hash_preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_a, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            shared_invoice.clone(),
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected quote A");
        };
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_b, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            shared_invoice,
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected quote B");
        };

        let proof_a = make_proof(&mint_keys, &keyset, 16, "conflict-hash-a");
        let proof_b = make_proof(&mint_keys, &keyset, 16, "conflict-hash-b");
        assert!(matches!(
            crate::melt::melt(&pool, &mint_keys, quote_a, vec![proof_a], Vec::new()).await.unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));
        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_b, vec![proof_b.clone()], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::QuotePending
        );
        assert!(matches!(
            crate::melt::settled(&pool, &mint_keys, quote_a.digest(), hash_preimage, 0)
                .await
                .unwrap(),
            crate::melt::SettleOutcome::Settled { .. }
        ));
        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_b, vec![proof_b], Vec::new()).await.unwrap(),
            crate::melt::MeltOutcome::AlreadyPaid
        );

        let proof_preimage_c = database::queries::melt_quotes::PaymentPreimage::new([0x97; 32]);
        let proof_preimage_d = database::queries::melt_quotes::PaymentPreimage::new([0x98; 32]);
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_c, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            signed_invoice(Some(8_000), proof_preimage_c, future_seconds, 3600),
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected quote C");
        };
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_d, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            signed_invoice(Some(8_000), proof_preimage_d, future_seconds, 3600),
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected quote D");
        };
        let shared_proof = make_proof(&mint_keys, &keyset, 16, "conflict-proof-shared");
        assert!(matches!(
            crate::melt::melt(&pool, &mint_keys, quote_c, vec![shared_proof.clone()], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));
        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_d, vec![shared_proof.clone()], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::ProofsPending
        );
        assert!(matches!(
            crate::melt::settled(&pool, &mint_keys, quote_c.digest(), proof_preimage_c, 0)
                .await
                .unwrap(),
            crate::melt::SettleOutcome::Settled { .. }
        ));
        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_d, vec![shared_proof], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::AlreadySpent
        );

        let out_preimage_e = database::queries::melt_quotes::PaymentPreimage::new([0x99; 32]);
        let out_preimage_f = database::queries::melt_quotes::PaymentPreimage::new([0x9a; 32]);
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_e, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            signed_invoice(Some(8_000), out_preimage_e, future_seconds, 3600),
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected quote E");
        };
        let crate::melt::QuoteOutcome::Quoted { quote_id: quote_f, .. } = crate::melt::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            signed_invoice(Some(8_000), out_preimage_f, future_seconds, 3600),
            None,
            &node_info,
        )
        .await
        .unwrap() else {
            panic!("expected quote F");
        };
        let proof_e = make_proof(&mint_keys, &keyset, 16, "conflict-out-e");
        let proof_f = make_proof(&mint_keys, &keyset, 16, "conflict-out-f");
        let (shared_blank, _, _) =
            make_blank_output(keyset.keyset_id().get(), "conflict-out-shared");
        assert!(matches!(
            crate::melt::melt(&pool, &mint_keys, quote_e, vec![proof_e], vec![shared_blank])
                .await
                .unwrap(),
            crate::melt::MeltOutcome::Sent { .. }
        ));
        assert_eq!(
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_f,
                vec![proof_f.clone()],
                vec![shared_blank],
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::OutputsPending
        );
        assert!(matches!(
            crate::melt::settled(&pool, &mint_keys, quote_e.digest(), out_preimage_e, 2)
                .await
                .unwrap(),
            crate::melt::SettleOutcome::Settled { change_count: 1, .. }
        ));
        assert_eq!(
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_f,
                vec![proof_f.clone()],
                vec![shared_blank]
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::OutputsAlreadySigned
        );
        for quote_id in [quote_b, quote_d, quote_f] {
            let crate::melt::FindQuoteOutcome::Found(snapshot) =
                crate::melt::find_quote(&pool, quote_id).await.unwrap()
            else {
                panic!("expected unpaid quote");
            };
            assert_eq!(
                snapshot.quote.state(),
                database::queries::melt_quotes::MeltQuoteState::Unpaid
            );
        }
        let proof_f_hashed =
            database::queries::proofs::HashedProofSecret::new(proof_f.secret).unwrap();
        let proof_f_query =
            crate::swap::QueryBatch::try_from_vec(vec![proof_f_hashed.hashed_secret()]).unwrap();
        let stored_proof_f = pool
            .read(async move |connection| {
                database::queries::proofs::find_by_hashed_secrets(connection, &proof_f_query).await
            })
            .await
            .unwrap();
        assert_eq!(stored_proof_f, Vec::new());
    }

    #[test]
    fn melt_request_digest_matches_golden_vector() {
        use sha2::Digest as _;
        use std::fmt::Write as _;

        let quote_digest = database::queries::mint_quotes::QuoteDigest::from_hex(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        let keyset_a = cashu::KeysetId::from_hex(
            "01000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
        )
        .unwrap();
        let keyset_b = cashu::KeysetId::from_hex(
            "01202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f",
        )
        .unwrap();
        let point_1 = cashu::Point::from_hex(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        let point_2 = cashu::Point::from_hex(
            "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
        )
        .unwrap();
        let point_3 = cashu::Point::from_hex(
            "02f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9",
        )
        .unwrap();
        let point_4 = cashu::Point::from_hex(
            "02e493dbf1c10d80f3581e4904930b1404cc6c13900ee0758474fa94abe8c4cd13",
        )
        .unwrap();
        let secret_1 = database::queries::proofs::HashedProofSecret::new(
            database::queries::proofs::ProofSecret::try_from("nut19-golden-secret-1".to_owned())
                .unwrap(),
        )
        .unwrap();
        let secret_2 = database::queries::proofs::HashedProofSecret::new(
            database::queries::proofs::ProofSecret::try_from("nut19-golden-secret-2".to_owned())
                .unwrap(),
        )
        .unwrap();

        let inputs = vec![
            crate::melt::StagedInput {
                amount: database::queries::Denomination::new(8).unwrap(),
                keyset_id: keyset_a,
                secret: secret_1.clone(),
                signature: point_1,
                witness: None,
            },
            crate::melt::StagedInput {
                amount: database::queries::Denomination::new(4).unwrap(),
                keyset_id: keyset_b,
                secret: secret_2.clone(),
                signature: point_2,
                witness: None,
            },
        ];
        let outputs = vec![
            crate::melt::BlankOutputInput { keyset_id: keyset_a, blinded_message: point_3 },
            crate::melt::BlankOutputInput { keyset_id: keyset_b, blinded_message: point_4 },
        ];

        let mut reference = sha2::Sha256::new();
        reference.update(b"cashu-mint:nut19:melt:v1");
        reference.update(quote_digest.to_hex().as_bytes());
        reference.update(2_u32.to_be_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_a.as_bytes());
        reference.update(8_u64.to_be_bytes());
        reference.update(secret_1.hashed_secret().to_compressed_bytes());
        reference.update(point_1.to_compressed_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_b.as_bytes());
        reference.update(4_u64.to_be_bytes());
        reference.update(secret_2.hashed_secret().to_compressed_bytes());
        reference.update(point_2.to_compressed_bytes());
        let mut reference_no_outputs = reference.clone();
        reference_no_outputs.update(0_u32.to_be_bytes());
        let expected_no_outputs =
            database::queries::RequestDigest::new(reference_no_outputs.finalize().into());

        reference.update(2_u32.to_be_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_a.as_bytes());
        reference.update(crate::melt::BLANK_OUTPUT_AMOUNT.to_be_bytes());
        reference.update(point_3.to_compressed_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_b.as_bytes());
        reference.update(crate::melt::BLANK_OUTPUT_AMOUNT.to_be_bytes());
        reference.update(point_4.to_compressed_bytes());
        let expected = database::queries::RequestDigest::new(reference.finalize().into());

        let actual = crate::melt::melt_request_digest(quote_digest, &inputs, &outputs);
        assert_eq!(actual, expected);
        let mut actual_hex = String::with_capacity(64);
        for byte in actual.as_bytes() {
            write!(&mut actual_hex, "{byte:02x}").unwrap();
        }
        assert_eq!(actual_hex, "ed28b449f47bc73008214e70f1b41024ce27c3029b027850b5320c348c03f530");

        let actual_no_outputs = crate::melt::melt_request_digest(quote_digest, &inputs, &[]);
        assert_eq!(actual_no_outputs, expected_no_outputs);
        let mut actual_no_outputs_hex = String::with_capacity(64);
        for byte in actual_no_outputs.as_bytes() {
            write!(&mut actual_no_outputs_hex, "{byte:02x}").unwrap();
        }
        assert_eq!(
            actual_no_outputs_hex,
            "91533a8473612facd67f6e417df0b64f51c7a92b8104ce4cca386b8dc510e32b"
        );
    }

    #[tokio::test]
    async fn pending_payment_uses_stored_invoice_expiry_and_falls_back_when_null() {
        let test_database = database::testing::test_database().await;
        let start_unix = 1_900_000_000_i64;
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(start_unix));
        let clock = std::sync::Arc::clone(&current);
        let pool = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            database::WaitTimeout::new(WAIT_MAX).unwrap(),
            std::sync::Arc::new(move || {
                time::OffsetDateTime::from_unix_timestamp(
                    clock.load(std::sync::atomic::Ordering::SeqCst),
                )
                .unwrap()
            }),
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), crate::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let node_info = test_node_info();
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x5a; 32]);
        let invoice_expiry_seconds = 3600_u64;
        let invoice = signed_invoice(
            Some(10_000),
            preimage,
            u64::try_from(start_unix).unwrap(),
            invoice_expiry_seconds,
        );
        let expected_invoice_expires_at = time::OffsetDateTime::from_unix_timestamp(
            start_unix + i64::try_from(invoice_expiry_seconds).unwrap(),
        )
        .unwrap();

        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                invoice,
                None,
                &node_info,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        assert_eq!(quote.expires_at(), quote.created_at() + crate::melt::QUOTE_LIFE);
        assert_eq!(quote.invoice_expires_at(), Some(expected_invoice_expires_at));

        let proof_16 = make_proof(&mint_keys, &keyset, 16, "stored-expiry-16");
        let crate::melt::MeltOutcome::Sent { quote: pending_quote } = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_16], Vec::new()),
        )
        .await
        .unwrap() else {
            panic!("expected Sent");
        };
        let state_version = pending_quote.state_version();

        current.store(start_unix + 3599, std::sync::atomic::Ordering::SeqCst);
        let crate::melt::PendingPaymentOutcome::Pending { invoice_expired_for, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), state_version),
            )
            .await
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(invoice_expired_for, None);

        current.store(start_unix + 3600, std::sync::atomic::Ordering::SeqCst);
        let crate::melt::PendingPaymentOutcome::Pending { invoice_expired_for, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), state_version),
            )
            .await
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(invoice_expired_for, Some(std::time::Duration::ZERO));

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);

        let override_expiry = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(u64::try_from(start_unix + 700).unwrap());
        let updated = client
            .execute(
                "UPDATE melt_quotes SET invoice_expires_at = $1 WHERE id = $2",
                &[&override_expiry, &*quote.id()],
            )
            .await
            .unwrap();
        assert_eq!(updated, 1);

        current.store(start_unix + 705, std::sync::atomic::Ordering::SeqCst);
        let crate::melt::PendingPaymentOutcome::Pending { invoice_expired_for, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), state_version),
            )
            .await
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(invoice_expired_for, Some(std::time::Duration::from_secs(5)));

        let cleared = client
            .execute(
                "UPDATE melt_quotes SET invoice_expires_at = NULL WHERE id = $1",
                &[&*quote.id()],
            )
            .await
            .unwrap();
        assert_eq!(cleared, 1);

        current.store(start_unix + 3599, std::sync::atomic::Ordering::SeqCst);
        let crate::melt::PendingPaymentOutcome::Pending { invoice_expired_for, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), state_version),
            )
            .await
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(invoice_expired_for, None);

        current.store(start_unix + 3605, std::sync::atomic::Ordering::SeqCst);
        let crate::melt::PendingPaymentOutcome::Pending { invoice_expired_for, .. } =
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), state_version),
            )
            .await
            .unwrap()
        else {
            panic!("expected Pending");
        };
        assert_eq!(invoice_expired_for, Some(std::time::Duration::from_secs(5)));
    }

    const BATCH_SIZES: [usize; 6] = [1, 31, 32, 48, 64, crate::keysets::ARRAY_LENGTH_MAX_USIZE];

    fn caller_share(item_count: usize) -> usize {
        let parallelism = std::thread::available_parallelism().unwrap().get();
        let share = match item_count {
            0..32 => item_count,
            32..48 => item_count.div_ceil(parallelism.min(2)),
            48..64 => item_count.div_ceil(parallelism.min(3)),
            _ => item_count.div_ceil(parallelism.min(4)),
        };
        assert!(share <= item_count);
        share
    }

    fn staged_melt(
        mint_keys: &crate::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        input_count: usize,
        invalid_index: Option<usize>,
    ) -> crate::melt::StagedMelt {
        let mut inputs: Vec<_> = (0..input_count)
            .map(|index| make_proof(mint_keys, keyset, 1, &format!("staged-melt-{index}")))
            .collect();
        if let Some(index) = invalid_index {
            inputs[index].signature = cashu::hash_to_curve(b"not a signature").unwrap();
        }
        let quote_id = "01890f3e-7b1a-7cc0-98c4-dc0c0c07398f".parse().unwrap();
        let crate::melt::StageOutcome::Staged(staged) = crate::melt::stage_melt(
            quote_id,
            crate::swap::SwapBatch::try_from_vec(inputs).unwrap(),
            crate::swap::QueryBatch::try_from_vec(Vec::new()).unwrap(),
        )
        .unwrap() else {
            panic!("expected Staged");
        };
        staged
    }

    fn resolved_melt(
        keyset: database::queries::keysets::ActiveKeyset,
        input_count: usize,
        balanced: bool,
    ) -> crate::melt::ResolvedMelt {
        let input_keysets = vec![crate::keysets::CachedKeyset::Active(keyset); input_count];
        crate::melt::ResolvedMelt {
            input_keysets: crate::swap::SwapBatch::try_from_vec(input_keysets).unwrap(),
            output_keyset: None,
            quote_unit: keyset.unit(),
            quote_amount: 1,
            quote_fee_reserve: 0,
            balanced,
        }
    }

    async fn reserved_change_outputs(
        pool: &database::Pool,
        mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
        keyset: &database::queries::keysets::ActiveKeyset,
    ) -> Vec<database::queries::melt_quotes::StoredChangeOutput> {
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x27; 32]);
        let invoice = signed_invoice(Some(8_000), preimage, 2_000_000_000, 3600);
        let node_info = test_node_info();
        let quoted = crate::melt::quote(
            pool,
            database::queries::keysets::MintUnit::Sat,
            invoice,
            None,
            &node_info,
        );
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } =
            database::within(database::Budget::of(1), quoted).await.unwrap()
        else {
            panic!("expected Quoted");
        };
        let blanks: Vec<_> = (0..crate::keysets::ARRAY_LENGTH_MAX_USIZE)
            .map(|index| {
                make_blank_output(keyset.keyset_id().get(), &format!("{index}-reserved")).0
            })
            .collect();
        let proof = make_proof(mint_keys, keyset, 16, "reserved-change");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(pool, mint_keys, quote_id, vec![proof], blanks),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        let outputs = pool
            .read(async move |connection| {
                database::queries::melt_quotes::find_change_outputs_by_melt_quote(
                    connection,
                    quote.id(),
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(outputs.len(), crate::keysets::ARRAY_LENGTH_MAX_USIZE);
        outputs
    }

    fn change_batch(
        outputs: &[database::queries::melt_quotes::StoredChangeOutput],
        keyset: crate::keysets::CachedKeyset,
    ) -> crate::swap::SwapBatch<crate::melt::ChangeOutputToSign> {
        let change = outputs
            .iter()
            .rev()
            .enumerate()
            .map(|(index, output)| crate::melt::ChangeOutputToSign {
                keyset,
                output: *output,
                denomination: database::queries::Denomination::new(1 << (index % 8)).unwrap(),
            })
            .collect();
        crate::swap::SwapBatch::try_from_vec(change).unwrap()
    }

    fn sign_change_sequentially(
        mint_keys: &crate::keysets::MintKeys,
        change: &[crate::melt::ChangeOutputToSign],
    ) -> Vec<database::queries::blind_signatures::NewBlindSignature> {
        let mut signatures: Vec<_> = change
            .iter()
            .map(|item| {
                let derived = mint_keys.cached_keyset_for(&item.keyset).unwrap();
                let signed = cashu::sign_with_dleq_with_keypair(
                    derived.keypair(item.denomination),
                    &item.output.blinded_message(),
                )
                .unwrap();
                database::queries::blind_signatures::NewBlindSignature::for_melt_change(
                    &item.output,
                    item.denomination,
                    signed,
                )
            })
            .collect();
        signatures.sort_by_key(|signature| signature.blinded_message().to_compressed_bytes());
        signatures
    }

    #[tokio::test]
    async fn verify_melt_shares_large_batches_with_the_pool_and_keeps_refusal_order() {
        let (_test_database, _pool, mint_keys, keyset) = setup(1).await;
        for input_count in BATCH_SIZES {
            let staged = staged_melt(&mint_keys, &keyset, input_count, None);
            let resolved = resolved_melt(keyset, input_count, true);
            let before = cashu::testing::point_calls_on_current_thread().verify_point;
            let verified = crate::melt::verify_melt(&mint_keys, &staged, &resolved, 0).unwrap();
            let on_caller = cashu::testing::point_calls_on_current_thread().verify_point - before;
            assert_eq!(on_caller, caller_share(input_count), "{input_count} inputs");
            let crate::melt::VerifyOutcome::Verified(commit) = verified else {
                panic!("expected Verified for {input_count} inputs");
            };
            assert_eq!(commit.new_pending_proofs.len(), input_count);

            let unbalanced = resolved_melt(keyset, input_count, false);
            assert!(matches!(
                crate::melt::verify_melt(&mint_keys, &staged, &unbalanced, 0).unwrap(),
                crate::melt::VerifyOutcome::Refused(crate::melt::MeltOutcome::Unbalanced)
            ));
            for invalid_index in [0, input_count / 2, input_count - 1] {
                let staged = staged_melt(&mint_keys, &keyset, input_count, Some(invalid_index));
                assert!(
                    matches!(
                        crate::melt::verify_melt(&mint_keys, &staged, &unbalanced, 0).unwrap(),
                        crate::melt::VerifyOutcome::Refused(
                            crate::melt::MeltOutcome::ProofVerificationFailed
                        )
                    ),
                    "invalid proof {invalid_index} of {input_count}"
                );
            }
        }
    }

    #[tokio::test]
    async fn sign_change_outputs_shares_large_batches_with_the_pool_and_matches_sequential() {
        let (_test_database, pool, mint_keys, keyset) = setup(2).await;
        let outputs = reserved_change_outputs(&pool, &mint_keys, &keyset).await;
        let active = crate::keysets::CachedKeyset::Active(keyset);
        mint_keys.mark_inactive_metadata(keyset.keyset_id());
        let (cached, _) = mint_keys.cached_metadata(&[keyset.keyset_id()]);
        let inactive = cached[&keyset.keyset_id()];
        assert!(matches!(inactive, crate::keysets::CachedKeyset::Inactive(_)));

        for cached_keyset in [active, inactive] {
            for output_count in BATCH_SIZES {
                let change = change_batch(&outputs[..output_count], cached_keyset);
                let expected = sign_change_sequentially(&mint_keys, &change);
                let before = cashu::testing::point_calls_on_current_thread().sign_with_dleq;
                let signed = crate::melt::sign_change_outputs(&mint_keys, &change)
                    .unwrap_or_else(|_| panic!("signing {output_count} outputs failed"));
                let on_caller =
                    cashu::testing::point_calls_on_current_thread().sign_with_dleq - before;
                assert_eq!(on_caller, caller_share(output_count), "{output_count} outputs");
                assert_eq!(signed.into_vec(), expected);
            }
        }
    }

    fn fastest_of_rounds(mut run: impl FnMut()) -> std::time::Duration {
        (0..50)
            .map(|_| {
                let started = std::time::Instant::now();
                run();
                started.elapsed()
            })
            .min()
            .unwrap()
    }

    #[tokio::test]
    #[ignore = "a benchmark: dev test --release -p features --run-ignored only --no-capture"]
    #[expect(clippy::print_stdout, reason = "a benchmark reports its timings")]
    async fn benchmark_parallel_melt_crypto_against_one_thread() {
        let parallelism = std::thread::available_parallelism().unwrap().get();
        assert!(parallelism >= 2, "the benchmark needs a multi-core host");
        let (_test_database, pool, mint_keys, keyset) = setup(2).await;
        let count = crate::keysets::ARRAY_LENGTH_MAX_USIZE;

        let staged = staged_melt(&mint_keys, &keyset, count, None);
        let resolved = resolved_melt(keyset, count, true);
        let derived =
            crate::swap::derive_keysets(&mint_keys, resolved.input_keysets.iter()).unwrap();
        let verify_before = fastest_of_rounds(|| {
            assert!(crate::swap::verify_inputs(
                &staged.inputs,
                &resolved.input_keysets,
                &derived,
                crate::swap::batch_worker_count(count, 1),
                crate::melt::StagedInput::as_input_to_verify,
            ));
        });
        let verify_after = fastest_of_rounds(|| {
            assert!(matches!(
                crate::melt::verify_melt(&mint_keys, &staged, &resolved, 0).unwrap(),
                crate::melt::VerifyOutcome::Verified(_)
            ));
        });

        let outputs = reserved_change_outputs(&pool, &mint_keys, &keyset).await;
        let change = change_batch(&outputs, crate::keysets::CachedKeyset::Active(keyset));
        let sign_before = fastest_of_rounds(|| {
            assert_eq!(sign_change_sequentially(&mint_keys, &change).len(), count);
        });
        let sign_after = fastest_of_rounds(|| {
            assert!(crate::melt::sign_change_outputs(&mint_keys, &change).is_ok());
        });

        println!("verify {count} proofs: one thread {verify_before:?}, melt {verify_after:?}");
        println!("sign {count} outputs: one thread {sign_before:?}, melt {sign_after:?}");
        assert!(verify_after < verify_before);
        assert!(sign_after < sign_before);
    }

    #[test]
    fn stage_melt_hundred_inputs_preserves_order_and_duplicate_precedence() {
        let count = crate::keysets::ARRAY_LENGTH_MAX_USIZE;
        let quote_id =
            "0195a000-0000-7000-8000-000000000001".parse::<crate::melt::MeltQuoteId>().unwrap();
        let keyset_id = cashu::KeysetId::from_hex(
            "010101010101010101010101010101010101010101010101010101010101010101",
        )
        .unwrap();
        let denomination = database::queries::Denomination::new(4).unwrap();

        let make_inputs = || -> Vec<crate::swap::ProofInput> {
            (0..count)
                .map(|index| crate::swap::ProofInput {
                    amount: denomination,
                    keyset_id,
                    secret: database::queries::proofs::ProofSecret::try_from(format!(
                        "melt-stage-100-secret-{index:03}"
                    ))
                    .unwrap(),
                    signature: cashu::hash_to_curve(
                        format!("melt-stage-100-sig-{index}").as_bytes(),
                    )
                    .unwrap(),
                    witness: None,
                })
                .collect()
        };
        let make_outputs = || -> Vec<crate::melt::BlankOutputInput> {
            (0..count)
                .map(|index| crate::melt::BlankOutputInput {
                    keyset_id,
                    blinded_message: cashu::hash_to_curve(
                        format!("melt-stage-100-bm-{index}").as_bytes(),
                    )
                    .unwrap(),
                })
                .collect()
        };

        let expected_hashes: Vec<cashu::Point> = (0..count)
            .map(|index| {
                cashu::hash_to_curve(format!("melt-stage-100-secret-{index:03}").as_bytes())
                    .unwrap()
            })
            .collect();

        let crate::melt::StageOutcome::Staged(staged) = crate::melt::stage_melt(
            quote_id,
            crate::swap::SwapBatch::try_from_vec(make_inputs()).unwrap(),
            crate::swap::QueryBatch::try_from_vec(make_outputs()).unwrap(),
        )
        .unwrap() else {
            panic!("expected 100-item stage_melt to succeed");
        };
        let actual_hashes: Vec<cashu::Point> =
            staged.inputs.iter().map(|input| input.secret.hashed_secret()).collect();
        assert_eq!(actual_hashes, expected_hashes);
        assert_eq!(staged.input_sum, u64::try_from(count).unwrap() * 4);
        assert_eq!(staged.outputs.len(), count);

        let mut dup_inputs = make_inputs();
        dup_inputs[77].secret = dup_inputs[11].secret.clone();
        let mut dup_outputs = make_outputs();
        dup_outputs[88].blinded_message = dup_outputs[22].blinded_message;
        let outcome = crate::melt::stage_melt(
            quote_id,
            crate::swap::SwapBatch::try_from_vec(dup_inputs).unwrap(),
            crate::swap::QueryBatch::try_from_vec(dup_outputs.clone()).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            crate::melt::StageOutcome::Refused(crate::melt::MeltOutcome::DuplicateInputs)
        ));

        let outcome = crate::melt::stage_melt(
            quote_id,
            crate::swap::SwapBatch::try_from_vec(make_inputs()).unwrap(),
            crate::swap::QueryBatch::try_from_vec(dup_outputs).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            crate::melt::StageOutcome::Refused(crate::melt::MeltOutcome::DuplicateOutputs)
        ));
    }
}
