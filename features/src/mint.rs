pub use crate::quote_limits::AMOUNT_CAP;
pub use crate::quote_limits::AMOUNT_MAX;
pub use crate::quote_limits::AMOUNT_MIN;
pub use crate::quote_limits::QUOTE_LIFE;
pub use crate::quote_limits::QUOTE_LIFE_MAX;

pub const QUOTE_LIFE_MIN: std::time::Duration = std::time::Duration::from_secs(10);

const _: () = assert!(QUOTE_LIFE_MIN.as_secs() > INVOICE_REQUEST_TIME_TO_LIVE.get().as_secs());
const _: () = assert!(QUOTE_LIFE_MIN.as_secs() <= crate::quote_limits::QUOTE_LIFE.as_secs());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintLimitsError {
    MinAmountZero,
    MinExceedsMax,
    MaxAmountOverflow,
    QuoteLifeOutOfRange,
}

impl std::fmt::Display for MintLimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let base = match self {
            Self::MinAmountZero => crate::quote_limits::QuoteLimitsError::MinAmountZero,
            Self::MinExceedsMax => crate::quote_limits::QuoteLimitsError::MinExceedsMax,
            Self::MaxAmountOverflow => crate::quote_limits::QuoteLimitsError::MaxAmountOverflow,
            Self::QuoteLifeOutOfRange => crate::quote_limits::QuoteLimitsError::QuoteLifeOutOfRange,
        };
        base.format(formatter, QUOTE_LIFE_MIN)
    }
}

impl std::error::Error for MintLimitsError {}

impl From<crate::quote_limits::QuoteLimitsError> for MintLimitsError {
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
pub struct MintLimits {
    base: crate::quote_limits::QuoteLimits,
    liabilities_max: Option<std::num::NonZeroU64>,
}

impl MintLimits {
    pub const DEFAULT: Self =
        Self { base: crate::quote_limits::QuoteLimits::DEFAULT, liabilities_max: None };

    pub fn new(
        min_amount: u64,
        max_amount: u64,
        quote_life: std::time::Duration,
    ) -> Result<Self, MintLimitsError> {
        let base = crate::quote_limits::QuoteLimits::new(
            min_amount,
            max_amount,
            quote_life,
            QUOTE_LIFE_MIN,
        )?;
        Ok(Self { base, liabilities_max: None })
    }

    #[must_use]
    pub const fn with_liabilities_max(self, liabilities_max: Option<std::num::NonZeroU64>) -> Self {
        Self { liabilities_max, ..self }
    }

    #[must_use]
    pub const fn liabilities_max(&self) -> Option<std::num::NonZeroU64> {
        self.liabilities_max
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
    pub const fn quote_life(&self) -> std::time::Duration {
        self.base.quote_life()
    }
}

impl Default for MintLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

pub const QUOTE_PURGE_GRACE: std::time::Duration = std::time::Duration::from_mins(20);

pub const INVOICE_REQUEST_TIME_TO_LIVE: crate::outbox::TimeToLive =
    crate::outbox::TimeToLive::new(std::time::Duration::from_secs(5));

pub const SETTLED_BATCH_MAX: usize = 100;

pub const SETTLED_WITHOUT_QUOTE_METRIC: &str = "serialmint.mint.settled_without_quote";

pub const LIABILITIES_FULL_METRIC: &str = "serialmint.mint.quote.liabilities_full";

const _: () = assert!(!QUOTE_PURGE_GRACE.is_zero());
const _: () = assert!(QUOTE_PURGE_GRACE.as_secs() > INVOICE_REQUEST_TIME_TO_LIVE.get().as_secs());

const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE == 100);
const _: () = assert!(database::queries::mint_quotes::BATCH_MAX.get() == 100);
const _: () = assert!(database::queries::mint_quotes::BATCH_MAX_USIZE == 100);
const _: () = assert!(database::listen::NOTIFY_BATCH_MAX == 100);
const _: () = assert!(database::queries::blind_signatures::BATCH_MAX_USIZE == 100);
const _: () = assert!(database::queries::unmatched_settled_invoices::BATCH_MAX_USIZE == 100);
const _: () = assert!(SETTLED_BATCH_MAX == 100);
const _: () = assert!(100_u64.checked_mul(database::queries::DENOMINATION_MAX).is_some());
const _: () = assert!(
    crate::keysets::ARRAY_LENGTH_MAX_USIZE <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct QuoteId(database::types::Uuidv7);

impl std::fmt::Debug for QuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("QuoteId(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidQuoteIdError;

impl std::fmt::Display for InvalidQuoteIdError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not a valid UUIDv7 mint quote id")
    }
}

impl std::error::Error for InvalidQuoteIdError {}

impl QuoteId {
    pub fn parse(text: &str) -> Result<Self, InvalidQuoteIdError> {
        let parsed = uuid::Uuid::try_parse(text).map_err(|_| InvalidQuoteIdError)?;
        let uuidv7 = database::types::Uuidv7::try_from(parsed).map_err(|_| InvalidQuoteIdError)?;
        Ok(Self(uuidv7))
    }

    #[must_use]
    pub fn digest(self) -> database::queries::mint_quotes::QuoteDigest {
        database::queries::mint_quotes::QuoteDigest::from_uuidv7(self.0)
    }

    #[must_use]
    pub fn to_hyphenated_string(self) -> String {
        self.0.hyphenated().to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintQuoteState {
    Unpaid,
    Paid,
    Issued,
}

impl MintQuoteState {
    #[must_use]
    pub const fn from_quote(quote: &database::queries::mint_quotes::MintQuote) -> Self {
        match quote {
            database::queries::mint_quotes::MintQuote::AwaitingInvoice(_)
            | database::queries::mint_quotes::MintQuote::Unpaid(_) => Self::Unpaid,
            database::queries::mint_quotes::MintQuote::Paid(_) => Self::Paid,
            database::queries::mint_quotes::MintQuote::Issued(_) => Self::Issued,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unpaid => "UNPAID",
            Self::Paid => "PAID",
            Self::Issued => "ISSUED",
        }
    }
}

pub struct MintQuoteWatch;

impl crate::watch::Watch for MintQuoteWatch {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("mint-quote");

    type Key = database::queries::mint_quotes::QuoteDigest;

    type Value = database::queries::mint_quotes::MintQuote;

    fn format_key(key: &Self::Key) -> String {
        key.to_hex()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> Result<crate::watch::Values<Self>, database::Error> {
        assert!(keys.len() <= crate::watch::READ_KEYS_MAX, "{} quote digests", keys.len());
        let quotes = database::queries::mint_quotes::find_by_digests(connection, keys).await?;
        let versioned = quotes
            .into_iter()
            .map(|quote| {
                let seconds = u64::try_from(quote.core().updated_at().unix_timestamp())
                    .unwrap_or_else(|_| unreachable!("mint quote updated_at is past UNIX epoch"));
                let version = crate::watch::Version::new(seconds);
                (quote.core().quote_digest(), crate::watch::Versioned { version, value: quote })
            })
            .collect();
        Ok(versioned)
    }

    fn is_last(quote: &Self::Value) -> bool {
        matches!(quote, database::queries::mint_quotes::MintQuote::Issued(_))
    }
}

pub fn reserve_watch(
    hub: &crate::watch::Hub<MintQuoteWatch>,
) -> Result<crate::watch::Permit<MintQuoteWatch>, crate::watch::Refused> {
    hub.reserve()
}

pub async fn watch_many(
    database: &database::Pool,
    hub: &crate::watch::Hub<MintQuoteWatch>,
    quote_digests: crate::watch::KeyBatch<database::queries::mint_quotes::QuoteDigest>,
) -> Result<crate::watch::OpenedMany<MintQuoteWatch>, database::Error> {
    hub.open_many_subscriber(database, quote_digests).await
}

mod quote_digest_hex {
    pub(super) fn serialize<S: serde::Serializer>(
        digest: &database::queries::mint_quotes::QuoteDigest,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&digest.to_hex())
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<database::queries::mint_quotes::QuoteDigest, D::Error> {
        let text: String = serde::Deserialize::deserialize(deserializer)?;
        database::queries::mint_quotes::QuoteDigest::from_hex(&text)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvoiceRequested {
    #[serde(with = "quote_digest_hex")]
    pub quote_digest: database::queries::mint_quotes::QuoteDigest,
}

impl crate::outbox::Message for InvoiceRequested {
    const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("mint-invoice-requested");
    const KIND: crate::outbox::Kind = crate::outbox::Kind::Expiring(INVOICE_REQUEST_TIME_TO_LIVE);
    const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(4);
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum QuoteOutcome {
    Quoted { quote_id: QuoteId, quote: Box<database::queries::mint_quotes::AwaitingInvoiceQuote> },
    AmountOutOfRange,
    LiabilitiesFull,
    MintDisabled,
}

async fn liabilities_leave_room(
    database: &database::Pool,
    amount: u64,
    liabilities_max: std::num::NonZeroU64,
) -> Result<bool, database::Error> {
    let liabilities = database
        .read(async |connection| {
            database::queries::solvency::liabilities_satoshis(connection).await
        })
        .await?;
    Ok(liabilities
        .checked_add(amount)
        .is_some_and(|liabilities| liabilities <= liabilities_max.get()))
}

#[cfg(any(test, feature = "testing"))]
pub async fn quote(
    database: &database::Pool,
    unit: database::queries::keysets::MintUnit,
    amount: u64,
    description: Option<database::queries::mint_quotes::QuoteDescription>,
    pubkey: Option<cashu::Point>,
) -> Result<QuoteOutcome, database::Error> {
    quote_with_limits(database, unit, amount, description, pubkey, &MintLimits::DEFAULT).await
}

pub async fn quote_with_limits(
    database: &database::Pool,
    unit: database::queries::keysets::MintUnit,
    amount: u64,
    description: Option<database::queries::mint_quotes::QuoteDescription>,
    pubkey: Option<cashu::Point>,
    limits: &MintLimits,
) -> Result<QuoteOutcome, database::Error> {
    assert!(limits.min_amount() >= 1);
    assert!(limits.min_amount() <= limits.max_amount());
    if !(limits.min_amount()..=limits.max_amount()).contains(&amount) {
        return Ok(QuoteOutcome::AmountOutOfRange);
    }
    let amount_i64 =
        i64::try_from(amount).unwrap_or_else(|_| unreachable!("MintLimits max_amount fits in i64"));
    let positive = database::types::PositiveBigint::try_from(amount_i64)
        .unwrap_or_else(|_| unreachable!("MintLimits min_amount is positive"));
    let quote_life = limits.quote_life();
    if let Some(liabilities_max) = limits.liabilities_max
        && !liabilities_leave_room(database, amount, liabilities_max).await?
    {
        let counter = opentelemetry::global::meter(crate::SERVICE_NAME)
            .u64_counter(LIABILITIES_FULL_METRIC)
            .with_description(
                "Mint quotes refused because they would take liabilities past MINT_LIABILITIES_MAX",
            )
            .with_unit("{quote}")
            .build();
        counter.add(1, &[]);
        tracing::warn!(
            liabilities_max_satoshis = liabilities_max.get(),
            amount_satoshis = amount,
            "refused a mint quote that would pass the liabilities cap"
        );
        return Ok(QuoteOutcome::LiabilitiesFull);
    }

    database
        .write(async move |connection| {
            let controls = database::queries::operational_controls::current(connection).await?;
            if controls.state.mint_disabled {
                return Ok(QuoteOutcome::MintDisabled);
            }
            let quote_id = QuoteId(database::types::Uuidv7::new(connection.now()));
            let digest = quote_id.digest();
            let stored = database::queries::mint_quotes::create(
                connection,
                digest,
                unit,
                positive,
                description.as_ref(),
                pubkey,
                quote_life,
            )
            .await?;
            assert_eq!(stored.core().amount().get(), amount);
            assert_eq!(stored.core().unit(), unit);
            let outgoing = crate::outbox::Outgoing::new(&InvoiceRequested { quote_digest: digest })
                .unwrap_or_else(|error| {
                    unreachable!("InvoiceRequested is small valid JSON: {error}")
                });
            crate::outbox::send(connection, &outgoing).await?;
            Ok(QuoteOutcome::Quoted { quote_id, quote: Box::new(stored) })
        })
        .await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum FindQuoteOutcome {
    Found(Box<database::queries::mint_quotes::MintQuote>),
    NotFound,
}

pub async fn find_quote(
    database: &database::Pool,
    quote_id: QuoteId,
) -> Result<FindQuoteOutcome, database::Error> {
    let quote_digest = quote_id.digest();
    let found = database
        .read(async move |connection| {
            database::queries::mint_quotes::find_by_digest(connection, quote_digest).await
        })
        .await?;
    Ok(match found {
        Some(quote) => FindQuoteOutcome::Found(Box::new(quote)),
        None => FindQuoteOutcome::NotFound,
    })
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum PendingInvoiceOutcome {
    Pending {
        amount: database::types::PositiveBigint,
        description: Option<database::queries::mint_quotes::QuoteDescription>,
        expires_at: time::OffsetDateTime,
    },
    AlreadyHasInvoice,
    Expired,
    NotFound,
}

pub async fn pending_invoice(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
) -> Result<PendingInvoiceOutcome, database::Error> {
    database
        .read(async move |connection| {
            let Some(quote) =
                database::queries::mint_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(PendingInvoiceOutcome::NotFound);
            };
            let database::queries::mint_quotes::MintQuote::AwaitingInvoice(awaiting) = quote else {
                return Ok(PendingInvoiceOutcome::AlreadyHasInvoice);
            };
            if awaiting.core().expires_at() <= connection.now().get() {
                return Ok(PendingInvoiceOutcome::Expired);
            }
            let amount_i64 = i64::try_from(awaiting.core().amount().get())
                .unwrap_or_else(|_| unreachable!("stored positive_bigint fits in i64"));
            let amount = database::types::PositiveBigint::try_from(amount_i64)
                .unwrap_or_else(|_| unreachable!("stored amount is positive"));
            Ok(PendingInvoiceOutcome::Pending {
                amount,
                description: awaiting.core().description().cloned(),
                expires_at: awaiting.core().expires_at(),
            })
        })
        .await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum RecordInvoiceOutcome {
    Recorded(Box<database::queries::mint_quotes::UnpaidQuote>),
    AlreadyHasInvoice(Box<database::queries::mint_quotes::MintQuote>),
    NotFound,
}

pub async fn record_invoice(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    request: database::queries::mint_quotes::Bolt11Invoice,
    payment_hash: database::queries::mint_quotes::PaymentHash,
) -> Result<RecordInvoiceOutcome, database::Error> {
    database
        .write(async move |connection| {
            let Some(quote) =
                database::queries::mint_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(RecordInvoiceOutcome::NotFound);
            };
            let database::queries::mint_quotes::MintQuote::AwaitingInvoice(awaiting) = quote else {
                return Ok(RecordInvoiceOutcome::AlreadyHasInvoice(Box::new(quote)));
            };
            let updated = database::queries::mint_quotes::record_invoice(
                connection,
                &awaiting,
                &request,
                payment_hash,
            )
            .await?;
            assert_eq!(updated.core().quote_digest(), quote_digest);
            assert_eq!(updated.invoice().payment_hash(), payment_hash);
            crate::watch::changed::<MintQuoteWatch>(connection, &quote_digest).await?;
            Ok(RecordInvoiceOutcome::Recorded(Box::new(updated)))
        })
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct CursorSnapshot {
    pub settle_index: u64,
    pub read_at: time::OffsetDateTime,
    pub synced_at: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum LightningNodeBinding {
    Recorded,
    Matched,
}

#[derive(Debug)]
pub enum LightningNodeError {
    Database(database::Error),
    Mismatch { expected: crate::melt::NodePubkey, observed: crate::melt::NodePubkey },
}

impl std::fmt::Display for LightningNodeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "the lightning node binding: {error}"),
            Self::Mismatch { expected, observed } => write!(
                formatter,
                "LND identity_pubkey mismatch: database is bound to {}, connected LND node is {}; \
                 refusing to start to prevent silent settlement cursor skew \
                 (see docs/runbooks/disaster-recovery.md)",
                expected.to_hex(),
                observed.to_hex(),
            ),
        }
    }
}

impl std::error::Error for LightningNodeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum LightningNodeInspection {
    Unbound,
    Matched,
}

pub async fn inspect_lightning_node(
    database: &database::Pool,
    observed: crate::melt::NodePubkey,
) -> Result<LightningNodeInspection, LightningNodeError> {
    let stored = database
        .read(async |connection| database::queries::lightning_cursor::read_node(connection).await)
        .await
        .map_err(LightningNodeError::Database)?;
    let Some(expected) = stored.map(crate::melt::NodePubkey::from_point) else {
        return Ok(LightningNodeInspection::Unbound);
    };
    if expected == observed {
        Ok(LightningNodeInspection::Matched)
    } else {
        Err(LightningNodeError::Mismatch { expected, observed })
    }
}

pub async fn verify_lightning_node(
    database: &database::Pool,
    identity_pubkey: crate::melt::NodePubkey,
) -> Result<LightningNodeBinding, LightningNodeError> {
    let binding = database
        .write(async move |connection| {
            database::queries::lightning_cursor::bind_node(connection, identity_pubkey.into_point())
                .await
        })
        .await
        .map_err(LightningNodeError::Database)?;
    match binding {
        database::queries::lightning_cursor::NodeBinding::Recorded => {
            Ok(LightningNodeBinding::Recorded)
        },
        database::queries::lightning_cursor::NodeBinding::Matched => {
            Ok(LightningNodeBinding::Matched)
        },
        database::queries::lightning_cursor::NodeBinding::Mismatch { expected } => {
            Err(LightningNodeError::Mismatch {
                expected: crate::melt::NodePubkey::from_point(expected),
                observed: identity_pubkey,
            })
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum CursorBootstrapState {
    AlreadySeeded { settle_index: std::num::NonZeroU64 },
    EmptyWithoutUnpaidQuotes,
    EmptyWithUnpaidQuotes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum SeedCursorOutcome {
    Seeded { settle_index: std::num::NonZeroU64, synced_at: time::OffsetDateTime },
    SyncedEmptyHistory { synced_at: time::OffsetDateTime },
    AlreadySeeded,
    BlockedByUnpaidQuotes,
}

pub async fn inspect_cursor_bootstrap(
    database: &database::Pool,
) -> Result<CursorBootstrapState, database::Error> {
    let state = database
        .read(async |connection| {
            database::queries::lightning_cursor::inspect_bootstrap(connection).await
        })
        .await?;
    Ok(match state {
        database::queries::lightning_cursor::CursorBootstrapState::AlreadySeeded(cursor) => {
            CursorBootstrapState::AlreadySeeded { settle_index: cursor.settle_index() }
        },
        database::queries::lightning_cursor::CursorBootstrapState::EmptyWithoutUnpaidQuotes => {
            CursorBootstrapState::EmptyWithoutUnpaidQuotes
        },
        database::queries::lightning_cursor::CursorBootstrapState::EmptyWithUnpaidQuotes => {
            CursorBootstrapState::EmptyWithUnpaidQuotes
        },
    })
}

pub async fn seed_cursor_if_empty(
    database: &database::Pool,
    tip: Option<database::types::PositiveBigint>,
) -> Result<SeedCursorOutcome, database::Error> {
    let outcome = database
        .write(async move |connection| {
            database::queries::lightning_cursor::seed_if_empty(connection, tip).await
        })
        .await?;
    Ok(match outcome {
        database::queries::lightning_cursor::SeedCursorOutcome::Seeded { cursor, synced_at } => {
            let Some(expected_tip) = tip else {
                unreachable!("seed_if_empty returned Seeded without a tip");
            };
            assert_eq!(i64::try_from(cursor.settle_index().get()), Ok(*expected_tip));
            SeedCursorOutcome::Seeded { settle_index: cursor.settle_index(), synced_at }
        },
        database::queries::lightning_cursor::SeedCursorOutcome::SyncedEmptyHistory {
            synced_at,
        } => {
            assert!(tip.is_none());
            SeedCursorOutcome::SyncedEmptyHistory { synced_at }
        },
        database::queries::lightning_cursor::SeedCursorOutcome::AlreadySeeded => {
            SeedCursorOutcome::AlreadySeeded
        },
        database::queries::lightning_cursor::SeedCursorOutcome::BlockedByUnpaidQuotes => {
            SeedCursorOutcome::BlockedByUnpaidQuotes
        },
    })
}

pub async fn read_cursor(database: &database::Pool) -> Result<CursorSnapshot, database::Error> {
    database
        .read(async |connection| {
            let cursor = database::queries::lightning_cursor::read(connection).await?;
            let synced_at = database::queries::lightning_cursor::read_synced_at(connection).await?;
            Ok(CursorSnapshot {
                settle_index: cursor.map_or(0, |cursor| cursor.settle_index().get()),
                read_at: connection.now().get(),
                synced_at,
            })
        })
        .await
}

pub async fn record_settlement_sync(
    database: &database::Pool,
    synced_at: time::OffsetDateTime,
) -> Result<time::OffsetDateTime, database::Error> {
    database
        .write(async move |connection| {
            database::queries::lightning_cursor::record_synced_at(connection, synced_at).await
        })
        .await
}

pub async fn record_settlement_sync_now(
    database: &database::Pool,
) -> Result<time::OffsetDateTime, database::Error> {
    database
        .write(async |connection| {
            let now = connection.now().get();
            database::queries::lightning_cursor::record_synced_at(connection, now).await
        })
        .await
}

pub async fn delete_expired_unpaid_batch(
    database: &database::Pool,
    batch: std::num::NonZeroU16,
) -> Result<usize, database::Error> {
    database
        .write(async move |connection| {
            let Some(synced_at) =
                database::queries::lightning_cursor::read_synced_at(connection).await?
            else {
                return Ok(0);
            };
            let Some(purge_before) = purge_cutoff(connection.now().get(), synced_at) else {
                return Ok(0);
            };
            database::queries::mint_quotes::delete_unpaid_expired_before(
                connection,
                purge_before,
                batch,
            )
            .await
        })
        .await
}

fn purge_cutoff(
    now: time::OffsetDateTime,
    synced_at: time::OffsetDateTime,
) -> Option<time::OffsetDateTime> {
    let grace = time::Duration::try_from(QUOTE_PURGE_GRACE)
        .unwrap_or_else(|_| unreachable!("QUOTE_PURGE_GRACE fits in time::Duration"));
    let cutoff = synced_at.min(now).checked_sub(grace)?;
    assert!(cutoff < now);
    assert!(cutoff < synced_at);
    Some(cutoff)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettledInvoice {
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
    pub amount_paid_satoshis: database::types::NonNegativeBigint,
    pub settle_index: database::types::PositiveBigint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct PaidOutcome {
    pub credited: usize,
    pub unmatched: usize,
    pub cursor: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct PaidBatchOutcome {
    pub credited: usize,
    pub unmatched: usize,
    pub cursor: std::num::NonZeroU64,
    pub committed_at: time::OffsetDateTime,
}

pub async fn paid(
    database: &database::Pool,
    settled: Vec<SettledInvoice>,
    synced_at: Option<time::OffsetDateTime>,
) -> Result<PaidOutcome, database::Error> {
    assert!(
        settled.len() <= SETTLED_BATCH_MAX,
        "settled batch {} exceeds SETTLED_BATCH_MAX",
        settled.len()
    );
    match database::queries::NonEmptyBatch::<SettledInvoice, SETTLED_BATCH_MAX>::try_from_vec(
        settled,
    ) {
        Ok(batch) => {
            let outcome = paid_batch(database, batch, synced_at).await?;
            Ok(PaidOutcome {
                credited: outcome.credited,
                unmatched: outcome.unmatched,
                cursor: Some(outcome.cursor.get()),
            })
        },
        Err(database::queries::NonEmptyBatchError::Empty) => {
            if let Some(synced_at) = synced_at {
                database
                    .write(async move |connection| {
                        let recorded = database::queries::lightning_cursor::record_synced_at(
                            connection, synced_at,
                        )
                        .await?;
                        assert!(recorded >= synced_at);
                        Ok(())
                    })
                    .await?;
            }
            Ok(PaidOutcome { credited: 0, unmatched: 0, cursor: None })
        },
        Err(database::queries::NonEmptyBatchError::TooLarge { .. }) => {
            unreachable!("settled batch length was checked against SETTLED_BATCH_MAX")
        },
    }
}

pub async fn paid_batch(
    database: &database::Pool,
    settled: database::queries::NonEmptyBatch<SettledInvoice, SETTLED_BATCH_MAX>,
    synced_at: Option<time::OffsetDateTime>,
) -> Result<PaidBatchOutcome, database::Error> {
    assert!(!settled.is_empty());
    assert!(settled.len() <= SETTLED_BATCH_MAX);
    let max_settle_index_raw = settled
        .iter()
        .map(|invoice| *invoice.settle_index)
        .max()
        .unwrap_or_else(|| unreachable!("NonEmptyBatch has at least one settled invoice"));
    let max_settle_index_stored = database::types::PositiveBigint::try_from(max_settle_index_raw)
        .unwrap_or_else(|_| unreachable!("settle_index is positive"));

    let mut settled_by_hash: std::collections::HashMap<
        database::queries::mint_quotes::PaymentHash,
        (database::types::PositiveBigint, database::types::PositiveBigint),
    > = std::collections::HashMap::with_capacity(settled.len());
    let mut unique_hashes = Vec::with_capacity(settled.len());
    for invoice in settled.iter() {
        let Ok(amount_paid) =
            database::types::PositiveBigint::try_from(*invoice.amount_paid_satoshis)
        else {
            assert_eq!(*invoice.amount_paid_satoshis, 0);
            continue;
        };
        match settled_by_hash.entry(invoice.payment_hash) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert((amount_paid, invoice.settle_index));
                unique_hashes.push(invoice.payment_hash);
            },
            std::collections::hash_map::Entry::Occupied(slot) => {
                let (amount, index) = slot.into_mut();
                *amount = (*amount).max(amount_paid);
                *index = (*index).max(invoice.settle_index);
            },
        }
    }
    assert!(unique_hashes.len() <= settled.len());

    let (outcome, unmatched) = database
        .write(async move |connection| {
            let mut quotes =
                database::queries::mint_quotes::find_by_payment_hashes(connection, &unique_hashes)
                    .await?;
            quotes.sort_unstable_by_key(|quote| *quote.core().id());

            let mut found_hashes = std::collections::HashSet::with_capacity(quotes.len());
            for quote in &quotes {
                let Some(payment_hash) = quote
                    .invoice()
                    .map(database::queries::mint_quotes::MintQuoteInvoice::payment_hash)
                else {
                    unreachable!("find_by_payment_hashes returns only quotes with a payment_hash");
                };
                assert!(found_hashes.insert(payment_hash), "duplicate payment_hash in mint_quotes");
            }
            assert_eq!(found_hashes.len(), quotes.len());

            let mut unmatched =
                Vec::with_capacity(unique_hashes.len().saturating_sub(found_hashes.len()));
            for &payment_hash in &unique_hashes {
                if !found_hashes.contains(&payment_hash) {
                    let &(amount_paid, settle_index) = settled_by_hash
                        .get(&payment_hash)
                        .unwrap_or_else(|| unreachable!("unique_hashes came from settled_by_hash"));
                    unmatched.push(
                        database::queries::unmatched_settled_invoices::NewUnmatchedSettledInvoice {
                            payment_hash,
                            amount_paid,
                            settle_index,
                        },
                    );
                }
            }
            assert_eq!(found_hashes.len() + unmatched.len(), unique_hashes.len());

            let mut to_pay = Vec::with_capacity(quotes.len());
            for quote in &quotes {
                let database::queries::mint_quotes::MintQuote::Unpaid(unpaid) = quote else {
                    continue;
                };
                assert_eq!(
                    unpaid.core().unit(),
                    database::queries::keysets::MintUnit::Sat,
                    "satoshi payment credited only to sat quotes"
                );
                let Some(&(amount_paid, _)) = settled_by_hash.get(&unpaid.invoice().payment_hash())
                else {
                    continue;
                };
                let quote_amount_i64 = i64::try_from(unpaid.core().amount().get())
                    .unwrap_or_else(|_| unreachable!("quote amount fits in i64"));
                let quote_amount = database::types::PositiveBigint::try_from(quote_amount_i64)
                    .unwrap_or_else(|_| unreachable!("quote amount is positive"));
                let credit_positive = amount_paid.min(quote_amount);
                to_pay.push((unpaid, credit_positive));
            }
            let credited = to_pay.len();
            assert!(credited <= quotes.len());

            if !to_pay.is_empty() {
                let to_pay =
                    database::queries::NonEmptyBatch::try_from_vec(to_pay).unwrap_or_else(|_| {
                        unreachable!("to_pay is non-empty and holds at most one per loaded quote")
                    });
                let updated =
                    database::queries::mint_quotes::mark_paid(connection, &to_pay).await?;
                let digests: Vec<_> =
                    updated.iter().map(|quote| quote.core().quote_digest()).collect();
                crate::watch::changed_many::<MintQuoteWatch>(connection, &digests).await?;
            }

            let unmatched_count = unmatched.len();
            let unmatched = if unmatched.is_empty() {
                None
            } else {
                let unmatched_batch = database::queries::NonEmptyBatch::try_from_vec(unmatched)
                    .unwrap_or_else(|_| {
                        unreachable!("unmatched is non-empty and holds at most SETTLED_BATCH_MAX")
                    });
                let recorded = database::queries::unmatched_settled_invoices::record_many(
                    connection,
                    &unmatched_batch,
                )
                .await?;
                assert!(recorded <= unmatched_batch.len());
                Some(unmatched_batch)
            };

            let cursor =
                database::queries::lightning_cursor::advance(connection, max_settle_index_stored)
                    .await?;
            if let Some(synced_at) = synced_at {
                let recorded =
                    database::queries::lightning_cursor::record_synced_at(connection, synced_at)
                        .await?;
                assert!(recorded >= synced_at);
            }
            let outcome = PaidBatchOutcome {
                credited,
                unmatched: unmatched_count,
                cursor: cursor.settle_index(),
                committed_at: connection.now().get(),
            };
            Ok((outcome, unmatched))
        })
        .await?;

    if let Some(unmatched) = unmatched {
        let counter = opentelemetry::global::meter(crate::SERVICE_NAME)
            .u64_counter(SETTLED_WITHOUT_QUOTE_METRIC)
            .with_description("Settled Lightning invoices whose payment hash matched no mint quote")
            .with_unit("{invoice}")
            .build();
        for invoice in unmatched.iter() {
            tracing::error!(
                payment_hash = %invoice.payment_hash.to_hex(),
                amount_paid_satoshis = *invoice.amount_paid,
                settle_index = *invoice.settle_index,
                "settled Lightning invoice matched no mint quote"
            );
        }
        let count = u64::try_from(unmatched.len())
            .unwrap_or_else(|_| unreachable!("unmatched length <= SETTLED_BATCH_MAX fits in u64"));
        counter.add(count, &[]);
    }

    Ok(outcome)
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum MintOutcome {
    Minted(Vec<crate::swap::IssuedSignature>),
    DuplicateOutputs,
    NotFound,
    NotPaid,
    Expired,
    AlreadyIssued,
    InvalidSignature,
    UnknownKeyset,
    InactiveKeyset,
    MultipleUnits,
    UnitMismatch,
    Unbalanced,
    AlreadySigned,
    OutputsPending,
}

#[derive(Debug)]
pub enum MintError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
    CryptoCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for MintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "minting proofs: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "mint cryptography was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for MintError {}

struct StagedMint {
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    quote_id_string: String,
    request_digest: database::queries::RequestDigest,
    outputs: crate::swap::SwapBatch<crate::swap::BlindedMessageInput>,
    blinded_messages: crate::swap::QueryBatch<cashu::Point>,
    output_sum: u64,
    signature: Option<cashu::SchnorrSignature>,
}

enum StageOutcome {
    Staged(StagedMint),
    Refused(MintOutcome),
}

enum PreflightOutcome {
    Refused(MintOutcome),
    Evaluated { pubkey_check: Option<Box<QuotePubkeyCheck>>, evaluation: MintEvaluation },
}

enum MintEvaluation {
    Ready(database::queries::keysets::ActiveKeyset),
    Replayed(Vec<crate::swap::IssuedSignature>),
    Refused(MintOutcome),
}

struct QuotePubkeyCheck {
    pubkey: cashu::Point,
    signature: cashu::SchnorrSignature,
}

enum SignOutcome {
    Signed(SignedMint),
    InvalidSignature,
}

struct MintCommit {
    new_signatures: crate::swap::SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    output_keyset: database::queries::keysets::ActiveKeyset,
}

struct SignedMint {
    commit: MintCommit,
    issued: Vec<crate::swap::IssuedSignature>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MintableRefusal {
    NotPaid,
    Expired,
    AlreadyIssued,
    Unbalanced,
}

impl MintableRefusal {
    const fn into_outcome(self) -> MintOutcome {
        match self {
            Self::NotPaid => MintOutcome::NotPaid,
            Self::Expired => MintOutcome::Expired,
            Self::AlreadyIssued => MintOutcome::AlreadyIssued,
            Self::Unbalanced => MintOutcome::Unbalanced,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitRefusal {
    NotFound,
    Mintable(MintableRefusal),
}

impl CommitRefusal {
    const fn into_outcome(self) -> MintOutcome {
        match self {
            Self::NotFound => MintOutcome::NotFound,
            Self::Mintable(refusal) => refusal.into_outcome(),
        }
    }
}

enum CommitOutcome {
    Committed,
    Replayed(Vec<crate::swap::IssuedSignature>),
    ReplayedAfterRotation(Vec<crate::swap::IssuedSignature>),
    InactiveKeyset,
    Refused(CommitRefusal),
}

fn stage_mint(
    quote_id: QuoteId,
    outputs: crate::swap::SwapBatch<crate::swap::BlindedMessageInput>,
    signature: Option<cashu::SchnorrSignature>,
) -> StageOutcome {
    let mut blinded_messages = Vec::with_capacity(outputs.len());
    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    let mut output_sum: u64 = 0;
    for output in outputs.iter() {
        output_sum = output_sum
            .checked_add(output.amount.get())
            .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return StageOutcome::Refused(MintOutcome::DuplicateOutputs);
        }
        blinded_messages.push(output.blinded_message);
    }
    assert_eq!(blinded_messages.len(), outputs.len());
    assert!(output_sum > 0, "every denomination is at least one");
    let quote_digest = quote_id.digest();
    let quote_id_string = quote_id.to_hyphenated_string();
    let request_digest = mint_request_digest(quote_digest, &outputs);
    let blinded_messages = crate::swap::QueryBatch::try_from_vec(blinded_messages)
        .unwrap_or_else(|_| unreachable!("outputs are bounded by ARRAY_LENGTH_MAX"));
    StageOutcome::Staged(StagedMint {
        quote_digest,
        quote_id_string,
        request_digest,
        outputs,
        blinded_messages,
        output_sum,
        signature,
    })
}

fn verify_quote_pubkey(check: &QuotePubkeyCheck, staged: &StagedMint) -> Result<(), ()> {
    let QuotePubkeyCheck { pubkey, signature } = check;
    let nut20_outputs: Vec<cashu::MintQuoteOutput> = staged
        .outputs
        .iter()
        .map(|output| cashu::MintQuoteOutput {
            amount: output.amount.get(),
            blinded_message: output.blinded_message,
        })
        .collect();
    cashu::verify_mint_quote_signature(pubkey, &staged.quote_id_string, &nut20_outputs, signature)
        .map_err(|_| ())
}

async fn outcome_after_pubkey_check(
    staged: std::sync::Arc<StagedMint>,
    pubkey_check: Option<Box<QuotePubkeyCheck>>,
    outcome: MintOutcome,
) -> Result<MintOutcome, MintError> {
    let Some(check) = pubkey_check else {
        return Ok(outcome);
    };
    let verified = crate::admins::off_the_workers(move || verify_quote_pubkey(&check, &staged))
        .await
        .map_err(|cancelled| MintError::CryptoCancelled(cancelled.0))?;
    match verified {
        Ok(()) => Ok(outcome),
        Err(()) => Ok(MintOutcome::InvalidSignature),
    }
}

fn mint_request_digest(
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    outputs: &crate::swap::SwapBatch<crate::swap::BlindedMessageInput>,
) -> database::queries::RequestDigest {
    let mut hasher = crate::swap::Nut19DigestHasher::new(b"cashu-mint:nut19:mint:v1");
    hasher.update_quote_digest(quote_digest);
    hasher.update_amount_keyset_outputs(outputs, |output| crate::swap::DigestOutput {
        keyset_id: output.keyset_id,
        amount: output.amount.get(),
        blinded_message: output.blinded_message,
    });
    hasher.finish()
}

fn match_mint_replay(
    quote_id: database::types::MintQuoteId,
    request_digest: database::queries::RequestDigest,
    outputs: &crate::swap::SwapBatch<crate::swap::BlindedMessageInput>,
    stored: &[database::queries::blind_signatures::StoredBlindSignature],
) -> Option<Vec<crate::swap::IssuedSignature>> {
    if stored.len() != outputs.len() {
        return None;
    }
    let by_blinded_message: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        &database::queries::blind_signatures::StoredBlindSignature,
    > = stored
        .iter()
        .map(|signature| (signature.blinded_message().to_compressed_bytes(), signature))
        .collect();
    let mut replayed = Vec::with_capacity(outputs.len());
    for output in outputs.iter() {
        let matched = by_blinded_message.get(&output.blinded_message.to_compressed_bytes())?;
        if matched.request_digest() != Some(request_digest) {
            return None;
        }
        assert_eq!(matched.mint_quote_id(), Some(quote_id));
        assert_eq!(matched.amount(), output.amount);
        assert_eq!(matched.keyset_id().get(), output.keyset_id);
        replayed.push(crate::swap::IssuedSignature::from_stored(matched));
    }
    Some(replayed)
}

fn check_mintable(
    quote: &database::queries::mint_quotes::MintQuote,
    now: time::OffsetDateTime,
    output_sum: u64,
) -> Result<&database::queries::mint_quotes::PaidQuote, MintableRefusal> {
    assert!(output_sum > 0);
    match quote {
        database::queries::mint_quotes::MintQuote::Issued(_) => Err(MintableRefusal::AlreadyIssued),
        database::queries::mint_quotes::MintQuote::AwaitingInvoice(_)
        | database::queries::mint_quotes::MintQuote::Unpaid(_) => {
            if now >= quote.core().expires_at() {
                Err(MintableRefusal::Expired)
            } else {
                Err(MintableRefusal::NotPaid)
            }
        },
        database::queries::mint_quotes::MintQuote::Paid(paid) => {
            if output_sum > paid.mintable_amount().get() {
                Err(MintableRefusal::Unbalanced)
            } else {
                Ok(paid)
            }
        },
    }
}

async fn try_mint_replay_on_connection(
    connection: &mut database::ReadConnection<'_>,
    quote_id: database::types::MintQuoteId,
    staged: &StagedMint,
) -> Result<Option<Vec<crate::swap::IssuedSignature>>, database::Error> {
    let existing_signatures = database::queries::blind_signatures::find_by_blinded_messages(
        connection,
        &staged.blinded_messages,
    )
    .await?;
    Ok(match_mint_replay(quote_id, staged.request_digest, &staged.outputs, &existing_signatures))
}

async fn mint_preflight(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedMint,
) -> Result<PreflightOutcome, database::Error> {
    let Some(quote) =
        database::queries::mint_quotes::find_by_digest(connection, staged.quote_digest).await?
    else {
        return Ok(PreflightOutcome::Refused(MintOutcome::NotFound));
    };
    assert_eq!(quote.core().quote_digest(), staged.quote_digest);
    let pubkey_check = match (quote.core().pubkey(), staged.signature) {
        (Some(_), None) => {
            return Ok(PreflightOutcome::Refused(MintOutcome::InvalidSignature));
        },
        (Some(pubkey), Some(signature)) => Some(Box::new(QuotePubkeyCheck { pubkey, signature })),
        (None, _) => None,
    };
    let evaluation = mint_evaluate(connection, mint_keys, staged, &quote).await?;
    Ok(PreflightOutcome::Evaluated { pubkey_check, evaluation })
}

async fn mint_evaluate(
    connection: &mut database::ReadConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedMint,
    quote: &database::queries::mint_quotes::MintQuote,
) -> Result<MintEvaluation, database::Error> {
    let existing_signatures = if quote.amount_issued() > 0 {
        let signatures = database::queries::blind_signatures::find_by_blinded_messages(
            connection,
            &staged.blinded_messages,
        )
        .await?;
        if let Some(replayed) = match_mint_replay(
            quote.core().id(),
            staged.request_digest,
            &staged.outputs,
            &signatures,
        ) {
            return Ok(MintEvaluation::Replayed(replayed));
        }
        signatures
    } else {
        Vec::new()
    };
    let paid = match check_mintable(quote, connection.now().get(), staged.output_sum) {
        Ok(paid) => paid,
        Err(refused) => return Ok(MintEvaluation::Refused(refused.into_outcome())),
    };

    let mut distinct_keyset_ids = Vec::new();
    let mut seen_keyset_ids = std::collections::HashSet::new();
    for output in staged.outputs.iter() {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(output.keyset_id)
        else {
            return Ok(MintEvaluation::Refused(MintOutcome::UnknownKeyset));
        };
        if seen_keyset_ids.insert(keyset_id) {
            distinct_keyset_ids.push(keyset_id);
        }
    }
    assert_eq!(distinct_keyset_ids.len(), seen_keyset_ids.len());
    let distinct_keyset_ids = crate::keysets::KeysetLookupBatch::try_from_vec(distinct_keyset_ids)
        .unwrap_or_else(|_| unreachable!("staged.outputs is non-empty and bounded"));
    let keysets =
        crate::keysets::resolve_metadata_on_connection(connection, mint_keys, &distinct_keyset_ids)
            .await?;

    let mut output_keyset: Option<database::queries::keysets::ActiveKeyset> = None;
    for &keyset_id in distinct_keyset_ids.iter() {
        let Some(keyset) = keysets.get(&keyset_id).copied() else {
            return Ok(MintEvaluation::Refused(MintOutcome::UnknownKeyset));
        };
        let crate::keysets::CachedKeyset::Active(active) = keyset else {
            return Ok(MintEvaluation::Refused(MintOutcome::InactiveKeyset));
        };
        if let Some(first) = output_keyset {
            assert_ne!(
                first.unit(),
                active.unit(),
                "keysets_one_active_per_unit: two active keysets share unit {}",
                active.unit()
            );
            return Ok(MintEvaluation::Refused(MintOutcome::MultipleUnits));
        }
        output_keyset = Some(active);
    }
    let output_keyset =
        output_keyset.unwrap_or_else(|| unreachable!("distinct_keyset_ids is non-empty"));
    if output_keyset.unit() != paid.core().unit() {
        return Ok(MintEvaluation::Refused(MintOutcome::UnitMismatch));
    }

    if !existing_signatures.is_empty() {
        return Ok(MintEvaluation::Refused(MintOutcome::AlreadySigned));
    }

    Ok(MintEvaluation::Ready(output_keyset))
}

fn mint_sign(
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedMint,
    output_keyset: database::queries::keysets::ActiveKeyset,
) -> Result<SignedMint, MintError> {
    let output_derived =
        mint_keys.active_keyset_for(&output_keyset).map_err(MintError::Derivation)?;

    let sign_workers = crate::swap::available_batch_workers(staged.outputs.len());
    let signed = crate::swap::sign_outputs_for_keyset(
        &staged.outputs,
        &output_keyset,
        &output_derived,
        sign_workers,
        |output| crate::swap::OutputToSign {
            amount: output.amount,
            keyset_id: output.keyset_id,
            blinded_message: output.blinded_message,
        },
    )
    .map_err(MintError::Dleq)?;
    let crate::swap::SignedOutputs { new_signatures, issued } =
        crate::swap::sort_and_verify_signed_outputs(
            signed,
            staged.outputs.len(),
            staged.output_sum,
        );

    Ok(SignedMint { commit: MintCommit { new_signatures, output_keyset }, issued })
}

async fn mint_commit(
    connection: &mut database::WriteConnection<'_>,
    staged: &StagedMint,
    commit: &MintCommit,
) -> Result<CommitOutcome, database::Error> {
    assert_eq!(commit.new_signatures.len(), staged.outputs.len());
    let Some(quote) =
        database::queries::mint_quotes::find_by_digest(connection, staged.quote_digest).await?
    else {
        return Ok(CommitOutcome::Refused(CommitRefusal::NotFound));
    };
    assert_eq!(quote.core().quote_digest(), staged.quote_digest);
    let paid = match check_mintable(&quote, connection.now().get(), staged.output_sum) {
        Ok(paid) => paid,
        Err(refused) => {
            if let Some(replayed) =
                try_mint_replay_on_connection(connection, quote.core().id(), staged).await?
            {
                return Ok(CommitOutcome::Replayed(replayed));
            }
            return Ok(CommitOutcome::Refused(CommitRefusal::Mintable(refused)));
        },
    };
    assert_eq!(paid.core().unit(), commit.output_keyset.unit());

    if !database::queries::keysets::is_active(connection, commit.output_keyset.id()).await? {
        if let Some(replayed) =
            try_mint_replay_on_connection(connection, quote.core().id(), staged).await?
        {
            return Ok(CommitOutcome::ReplayedAfterRotation(replayed));
        }
        return Ok(CommitOutcome::InactiveKeyset);
    }

    database::queries::blind_signatures::insert_batch(
        connection,
        &commit.new_signatures,
        database::queries::blind_signatures::SignatureQuote::Mint(paid.core().id()),
        Some(staged.request_digest),
    )
    .await?;

    let next_issued = paid
        .amount_issued()
        .checked_add(staged.output_sum)
        .unwrap_or_else(|| unreachable!("output_sum <= mintable_amount"));
    assert!(next_issued <= paid.amount_paid().get());
    let next_issued_i64 =
        i64::try_from(next_issued).unwrap_or_else(|_| unreachable!("amount fits in i64"));
    let next_issued_positive = database::types::PositiveBigint::try_from(next_issued_i64)
        .unwrap_or_else(|_| unreachable!("next_issued is positive"));
    let updated =
        database::queries::mint_quotes::record_issuance(connection, paid, next_issued_positive)
            .await?;
    assert_eq!(updated.amount_issued(), next_issued);
    crate::watch::changed::<MintQuoteWatch>(connection, &staged.quote_digest).await?;

    Ok(CommitOutcome::Committed)
}

pub async fn mint(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    quote_id: QuoteId,
    outputs: crate::swap::SwapBatch<crate::swap::BlindedMessageInput>,
    signature: Option<cashu::SchnorrSignature>,
) -> Result<MintOutcome, MintError> {
    let outputs_count = outputs.len();
    let staged = match stage_mint(quote_id, outputs, signature) {
        StageOutcome::Staged(staged) => std::sync::Arc::new(staged),
        StageOutcome::Refused(outcome) => return Ok(outcome),
    };

    let staged_for_preflight = std::sync::Arc::clone(&staged);
    let mint_keys_for_preflight = std::sync::Arc::clone(mint_keys);
    let preflight = database
        .read(async move |connection| {
            mint_preflight(connection, &mint_keys_for_preflight, &staged_for_preflight).await
        })
        .await
        .map_err(MintError::Database)?;
    let (pubkey_check, evaluation) = match preflight {
        PreflightOutcome::Refused(outcome) => return Ok(outcome),
        PreflightOutcome::Evaluated { pubkey_check, evaluation } => (pubkey_check, evaluation),
    };
    let output_keyset = match evaluation {
        MintEvaluation::Ready(output_keyset) => output_keyset,
        MintEvaluation::Replayed(signatures) => {
            assert_eq!(signatures.len(), outputs_count);
            let minted = MintOutcome::Minted(signatures);
            return outcome_after_pubkey_check(staged, pubkey_check, minted).await;
        },
        MintEvaluation::Refused(outcome) => {
            return outcome_after_pubkey_check(staged, pubkey_check, outcome).await;
        },
    };

    let owned_mint_keys = std::sync::Arc::clone(mint_keys);
    let staged_for_sign = std::sync::Arc::clone(&staged);
    let signed = crate::admins::off_the_workers(move || {
        if let Some(check) = pubkey_check
            && verify_quote_pubkey(&check, &staged_for_sign).is_err()
        {
            return Ok(SignOutcome::InvalidSignature);
        }
        mint_sign(&owned_mint_keys, &staged_for_sign, output_keyset).map(SignOutcome::Signed)
    })
    .await
    .map_err(|cancelled| MintError::CryptoCancelled(cancelled.0))??;
    let SignedMint { commit, issued } = match signed {
        SignOutcome::Signed(signed) => signed,
        SignOutcome::InvalidSignature => return Ok(MintOutcome::InvalidSignature),
    };

    let output_keyset_id = commit.output_keyset.keyset_id();
    let staged_for_commit = std::sync::Arc::clone(&staged);
    let written = database
        .write(async move |connection| mint_commit(connection, &staged_for_commit, &commit).await)
        .await;

    match written {
        Ok(CommitOutcome::Committed) => {
            assert_eq!(issued.len(), outputs_count);
            Ok(MintOutcome::Minted(issued))
        },
        Ok(CommitOutcome::Replayed(signatures)) => {
            assert_eq!(signatures.len(), outputs_count);
            Ok(MintOutcome::Minted(signatures))
        },
        Ok(CommitOutcome::ReplayedAfterRotation(signatures)) => {
            assert_eq!(signatures.len(), outputs_count);
            mint_keys.mark_inactive_metadata(output_keyset_id);
            Ok(MintOutcome::Minted(signatures))
        },
        Ok(CommitOutcome::InactiveKeyset) => {
            mint_keys.mark_inactive_metadata(output_keyset_id);
            Ok(MintOutcome::InactiveKeyset)
        },
        Ok(CommitOutcome::Refused(refusal)) => Ok(refusal.into_outcome()),
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::blind_signatures::BLINDED_MESSAGES_PRIMARY_KEY_CONSTRAINT) => {
                let staged_for_conflict = std::sync::Arc::clone(&staged);
                let conflict = database
                    .read(async move |connection| {
                        let quote = database::queries::mint_quotes::find_by_digest(
                            connection,
                            staged_for_conflict.quote_digest,
                        )
                        .await?;
                        let existing =
                            database::queries::blind_signatures::find_by_blinded_messages(
                                connection,
                                &staged_for_conflict.blinded_messages,
                            )
                            .await?;
                        if let Some(quote) = quote
                            && let Some(replayed) = match_mint_replay(
                                quote.core().id(),
                                staged_for_conflict.request_digest,
                                &staged_for_conflict.outputs,
                                &existing,
                            )
                        {
                            return Ok(MintOutcome::Minted(replayed));
                        }
                        if existing.is_empty() {
                            Ok(MintOutcome::OutputsPending)
                        } else {
                            Ok(MintOutcome::AlreadySigned)
                        }
                    })
                    .await
                    .map_err(MintError::Database)?;
                Ok(conflict)
            },
            _ => Err(MintError::Database(error)),
        },
    }
}

#[cfg(test)]
mod tests {
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    const START_UNIX: i64 = 1_762_600_000;

    async fn setup_with_clock(
        connections: u16,
        clock: std::sync::Arc<dyn Fn() -> time::OffsetDateTime + Send + Sync>,
    ) -> (
        database::testing::TestDatabase,
        database::Pool,
        std::sync::Arc<crate::keysets::MintKeys>,
        database::queries::keysets::ActiveKeyset,
    ) {
        let test_database = database::testing::test_database().await;
        let database = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(connections).unwrap(),
            CONNECTION_WAIT_MAX,
            clock,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let booted = crate::keysets::boot(&database, &mint_keys).await.unwrap();
        let crate::keysets::BootOutcome::CreatedInitial(keyset) = booted else {
            panic!("expected initial keyset creation: {booted:?}");
        };
        (test_database, database, mint_keys, keyset)
    }

    async fn setup(
        connections: u16,
    ) -> (
        database::testing::TestDatabase,
        database::Pool,
        std::sync::Arc<crate::keysets::MintKeys>,
        database::queries::keysets::ActiveKeyset,
    ) {
        let now = time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap();
        setup_with_clock(connections, std::sync::Arc::new(move || now)).await
    }

    fn make_output(
        keyset_id: cashu::KeysetId,
        amount: u64,
        label: &str,
    ) -> (crate::swap::BlindedMessageInput, cashu::Scalar, String) {
        let secret = format!("mint-secret-{label}");
        let mut blinding_bytes = [0_u8; 32];
        for (slot, byte) in blinding_bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
            *slot = byte.wrapping_add(17);
        }
        blinding_bytes[0] |= 1;
        let blinding = cashu::Scalar::from_bytes(&blinding_bytes).unwrap();
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        let amount = database::queries::Denomination::new(amount).unwrap();
        (crate::swap::BlindedMessageInput { amount, keyset_id, blinded_message }, blinding, secret)
    }

    fn batch(
        outputs: Vec<crate::swap::BlindedMessageInput>,
    ) -> crate::swap::SwapBatch<crate::swap::BlindedMessageInput> {
        crate::swap::SwapBatch::try_from_vec(outputs).unwrap()
    }

    fn public_key_for(
        mint_keys: &crate::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
    ) -> cashu::Point {
        let derived = mint_keys.active_keyset_for(keyset).unwrap();
        derived.secret_key(database::queries::Denomination::new(amount).unwrap()).public_key()
    }

    #[tokio::test]
    async fn quote_record_invoice_paid_and_partial_then_full_mint_with_dleq() {
        let (_test_database, database, mint_keys, keyset) = setup(2).await;

        assert_eq!(
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 0, None, None)
                .await
                .unwrap(),
            crate::mint::QuoteOutcome::AmountOutOfRange
        );
        assert_eq!(
            crate::mint::quote(
                &database,
                database::queries::keysets::MintUnit::Sat,
                crate::mint::AMOUNT_MAX + 1,
                None,
                None,
            )
            .await
            .unwrap(),
            crate::mint::QuoteOutcome::AmountOutOfRange
        );

        let description =
            database::queries::mint_quotes::QuoteDescription::new("latte".to_owned()).unwrap();
        let crate::mint::QuoteOutcome::Quoted { quote_id, quote } = crate::mint::quote(
            &database,
            database::queries::keysets::MintUnit::Sat,
            10,
            Some(description),
            None,
        )
        .await
        .unwrap() else {
            panic!("expected quoted");
        };
        assert_eq!(format!("{quote_id:?}"), "QuoteId(..)");
        assert_eq!(quote.core().amount().get(), 10);
        assert_eq!(
            quote
                .core()
                .description()
                .map(database::queries::mint_quotes::QuoteDescription::as_str),
            Some("latte")
        );
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(
                &database::queries::mint_quotes::MintQuote::from((*quote).clone())
            ),
            crate::mint::MintQuoteState::Unpaid
        );

        let (output_eight, blinding_eight, _secret_eight) =
            make_output(keyset.keyset_id().get(), 8, "eight");
        let (output_two, blinding_two, _secret_two) =
            make_output(keyset.keyset_id().get(), 2, "two");

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output_eight]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::NotPaid
        );

        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc100n1p0featuretest".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x33; 32]);
        let recorded = crate::mint::record_invoice(
            &database,
            quote_id.digest(),
            invoice.clone(),
            payment_hash,
        )
        .await
        .unwrap();
        let crate::mint::RecordInvoiceOutcome::Recorded(with_invoice) = recorded else {
            panic!("expected Recorded: {recorded:?}");
        };
        assert_eq!(with_invoice.invoice().request(), &invoice);
        assert!(
            with_invoice.core().updated_at().unix_timestamp()
                > quote.core().updated_at().unix_timestamp()
        );

        let idempotent =
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap();
        assert!(matches!(idempotent, crate::mint::RecordInvoiceOutcome::AlreadyHasInvoice(_)));

        let index_42 = database::types::PositiveBigint::try_from(42).unwrap();
        let paid = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(10),
                settle_index: index_42,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!((paid.credited, paid.unmatched, paid.cursor), (1, 0, Some(42)));
        assert_eq!(crate::mint::read_cursor(&database).await.unwrap().settle_index, 42);

        let crate::mint::FindQuoteOutcome::Found(after_paid) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&after_paid),
            crate::mint::MintQuoteState::Paid
        );
        assert!(!<crate::mint::MintQuoteWatch as crate::watch::Watch>::is_last(&after_paid));
        assert!(
            after_paid.core().updated_at().unix_timestamp()
                > with_invoice.core().updated_at().unix_timestamp()
        );

        let first_mint =
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output_eight]), None)
                .await
                .unwrap();
        let crate::mint::MintOutcome::Minted(first_signatures) = first_mint else {
            panic!("expected Minted: {first_mint:?}");
        };
        assert_eq!(first_signatures.len(), 1);
        let public_key_eight = public_key_for(&mint_keys, &keyset, 8);
        cashu::verify_dleq_blind_signature(
            cashu::BlindSignature {
                mint_public_key: &public_key_eight,
                blinded_message: &output_eight.blinded_message,
                blinded_signature: &first_signatures[0].blinded_signature,
            },
            &first_signatures[0].dleq,
        )
        .unwrap();
        assert!(
            cashu::unblind(
                &first_signatures[0].blinded_signature,
                &blinding_eight,
                &public_key_eight,
            )
            .is_ok()
        );

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output_eight]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Minted(first_signatures)
        );
        let (output_eight_fresh, _, _) = make_output(keyset.keyset_id().get(), 8, "eight-fresh");
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output_eight_fresh]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::Unbalanced
        );

        let crate::mint::FindQuoteOutcome::Found(after_partial) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(after_partial.amount_issued(), 8);
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&after_partial),
            crate::mint::MintQuoteState::Paid
        );
        assert!(!<crate::mint::MintQuoteWatch as crate::watch::Watch>::is_last(&after_partial));
        assert!(
            after_partial.core().updated_at().unix_timestamp()
                > after_paid.core().updated_at().unix_timestamp()
        );

        let second_mint =
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output_two]), None)
                .await
                .unwrap();
        let crate::mint::MintOutcome::Minted(second_signatures) = second_mint else {
            panic!("expected Minted: {second_mint:?}");
        };
        let public_key_two = public_key_for(&mint_keys, &keyset, 2);
        assert!(
            cashu::unblind(
                &second_signatures[0].blinded_signature,
                &blinding_two,
                &public_key_two,
            )
            .is_ok()
        );

        let crate::mint::FindQuoteOutcome::Found(after_full) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(after_full.amount_issued(), 10);
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&after_full),
            crate::mint::MintQuoteState::Issued
        );
        assert!(<crate::mint::MintQuoteWatch as crate::watch::Watch>::is_last(&after_full));
        assert!(
            after_full.core().updated_at().unix_timestamp()
                > after_partial.core().updated_at().unix_timestamp()
        );

        let (extra, _, _) = make_output(keyset.keyset_id().get(), 1, "extra");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![extra]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::AlreadyIssued
        );
    }

    #[tokio::test]
    async fn expired_unpaid_quote_is_refused_but_paid_quote_mints_after_expiry() {
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
        let clock_ref = std::sync::Arc::clone(&current);
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(
                clock_ref.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap()
        });
        let (_test_database, database, mint_keys, keyset) = setup_with_clock(2, clock).await;

        let crate::mint::QuoteOutcome::Quoted { quote_id: unpaid_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 4, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let crate::mint::QuoteOutcome::Quoted { quote_id: paid_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 4, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc40n1p0late".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x44; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, paid_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        let index_one = database::types::PositiveBigint::try_from(1).unwrap();
        let settled = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(4),
                settle_index: index_one,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);

        current.store(START_UNIX + 3600, std::sync::atomic::Ordering::SeqCst);

        let (output_unpaid, _, _) = make_output(keyset.keyset_id().get(), 4, "expired-unpaid");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, unpaid_id, batch(vec![output_unpaid]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Expired
        );

        let (output_paid, _, _) = make_output(keyset.keyset_id().get(), 4, "expired-but-paid");
        let minted =
            crate::mint::mint(&database, &mint_keys, paid_id, batch(vec![output_paid]), None)
                .await
                .unwrap();
        let crate::mint::MintOutcome::Minted(signatures) = minted else {
            panic!("expected Minted for expired-but-paid quote, got {minted:?}");
        };
        assert_eq!(signatures.len(), 1);
    }

    #[tokio::test]
    async fn paid_is_idempotent_caps_overpayments_and_mint_refuses_every_invalid_request() {
        let (_test_database, database, mint_keys, keyset) = setup(2).await;
        let crate::mint::QuoteOutcome::Quoted { quote_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 8, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0errs".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x66; 32]);
        let unknown_hash = database::queries::mint_quotes::PaymentHash::new([0x77; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));

        let index_five = database::types::PositiveBigint::try_from(5).unwrap();
        let index_six = database::types::PositiveBigint::try_from(6).unwrap();
        let first_paid = crate::mint::paid(
            &database,
            vec![
                crate::mint::SettledInvoice {
                    payment_hash: unknown_hash,
                    amount_paid_satoshis: non_negative(100),
                    settle_index: index_five,
                },
                crate::mint::SettledInvoice {
                    payment_hash,
                    amount_paid_satoshis: non_negative(999),
                    settle_index: index_six,
                },
            ],
            None,
        )
        .await
        .unwrap();
        assert_eq!((first_paid.credited, first_paid.unmatched, first_paid.cursor), (1, 1, Some(6)));

        let crate::mint::FindQuoteOutcome::Found(capped) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(capped.amount_paid(), 8);

        let replayed = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(8),
                settle_index: index_six,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!((replayed.credited, replayed.unmatched, replayed.cursor), (0, 0, Some(6)));

        let (duplicate, _, _) = make_output(keyset.keyset_id().get(), 4, "dup");
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![duplicate, duplicate]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::DuplicateOutputs
        );

        let unknown_quote =
            crate::mint::QuoteId::parse("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b").unwrap();
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, unknown_quote, batch(vec![duplicate]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::NotFound
        );

        let unknown_keyset_id = cashu::KeysetId::from_hex("00ffffffffffffff").unwrap();
        let (unknown_keyset_output, _, _) = make_output(unknown_keyset_id, 4, "unknown-ks");
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![unknown_keyset_output]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::UnknownKeyset
        );

        let unknown_v2_keyset_id =
            cashu::KeysetId::from_hex(&format!("01{}", "ff".repeat(32))).unwrap();
        let (unknown_v2_output, _, _) = make_output(unknown_v2_keyset_id, 4, "unknown-v2-ks");
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![unknown_v2_output]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::UnknownKeyset
        );

        let minted_half =
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![duplicate]), None)
                .await
                .unwrap();
        assert!(matches!(minted_half, crate::mint::MintOutcome::Minted(_)));

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![duplicate]), None)
                .await
                .unwrap(),
            minted_half
        );

        let mut mismatched_duplicate = duplicate;
        mismatched_duplicate.amount = database::queries::Denomination::new(2).unwrap();
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![mismatched_duplicate]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::AlreadySigned
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_double_mint_on_one_quote_succeeds_once() {
        let (_test_database, database, mint_keys, keyset) = setup(8).await;
        let crate::mint::QuoteOutcome::Quoted { quote_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 8, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0race".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x55; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        let index_one = database::types::PositiveBigint::try_from(1).unwrap();
        let settled = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(8),
                settle_index: index_one,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);

        let workers = 8;
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(workers));
        let mut tasks = tokio::task::JoinSet::new();
        for index in 0..workers {
            let database = database.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            let (output, _, _) = make_output(keyset.keyset_id().get(), 8, &format!("race-{index}"));
            tasks.spawn(async move {
                barrier.wait().await;
                crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output]), None)
                    .await
                    .unwrap()
            });
        }

        let mut minted = 0_usize;
        let mut already_issued = 0_usize;
        while let Some(result) = tasks.join_next().await {
            match result.unwrap() {
                crate::mint::MintOutcome::Minted(_) => minted += 1,
                crate::mint::MintOutcome::AlreadyIssued => already_issued += 1,
                other => panic!("unexpected concurrent mint outcome: {other:?}"),
            }
        }
        assert_eq!(minted, 1);
        assert_eq!(already_issued, workers - 1);
    }

    #[tokio::test]
    async fn mint_maps_blind_signature_unique_violation_to_already_signed() {
        let (test_database, database, mint_keys, keyset) = setup(4).await;
        let crate::mint::QuoteOutcome::Quoted { quote_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 8, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0dup".to_owned()).unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x66; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        let index_one = database::types::PositiveBigint::try_from(1).unwrap();
        assert_eq!(
            crate::mint::paid(
                &database,
                vec![crate::mint::SettledInvoice {
                    payment_hash,
                    amount_paid_satoshis: non_negative(8),
                    settle_index: index_one,
                }],
                None,
            )
            .await
            .unwrap()
            .credited,
            1
        );

        let (output, _, _) = make_output(keyset.keyset_id().get(), 8, "dup-pk-race");
        let secret_key = mint_keys.active_keyset_for(&keyset).unwrap();
        let denomination = database::queries::Denomination::new(8).unwrap();
        let signed =
            cashu::sign_with_dleq(secret_key.secret_key(denomination), &output.blinded_message)
                .unwrap();

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });
        client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        client
            .execute(
                "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                &[&output.blinded_message.to_compressed_bytes().as_slice()],
            )
            .await
            .unwrap();

        let task = tokio::spawn({
            let database = database.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let outputs = batch(vec![output]);
            async move { crate::mint::mint(&database, &mint_keys, quote_id, outputs, None).await }
        });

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
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for mint commit INSERT to block on unique-index lock"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        client
            .execute(
                "INSERT INTO blind_signatures (
                   blinded_message, keyset_id, amount, blinded_signature,
                   dleq_challenge, dleq_response, created_at
                 ) VALUES ($1::bytea, $2, 8, $3::bytea, $4::bytea, $5::bytea, now())",
                &[
                    &output.blinded_message.to_compressed_bytes().as_slice(),
                    &*keyset.id(),
                    &signed.blinded_signature.to_compressed_bytes().as_slice(),
                    &signed.dleq.e.to_bytes().as_slice(),
                    &signed.dleq.s.to_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        client.batch_execute("COMMIT").await.unwrap();
        assert_eq!(task.await.unwrap().unwrap(), crate::mint::MintOutcome::AlreadySigned);

        let (pending_output, _, _) = make_output(keyset.keyset_id().get(), 8, "dup-pending-race");
        let melt_quote_id: i64 = client
            .query_one(
                "INSERT INTO melt_quotes (
                   quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                   created_at, expires_at, state_version
                 ) VALUES ($1::bytea, 'sat', 8, 2, 'lnbc80n1p0mrace', $2::bytea,
                   now(), now() + INTERVAL '10 minutes', 0)
                 RETURNING id",
                &[&[0x91_u8; 32].as_slice(), &[0x92_u8; 32].as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        client
            .execute(
                "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                &[&pending_output.blinded_message.to_compressed_bytes().as_slice()],
            )
            .await
            .unwrap();
        let pending_task = tokio::spawn({
            let database = database.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let outputs = batch(vec![pending_output]);
            async move { crate::mint::mint(&database, &mint_keys, quote_id, outputs, None).await }
        });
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
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for mint commit INSERT to block on pending output lock"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        client
            .execute(
                "INSERT INTO melt_change_outputs (
                   melt_quote_id, slot, blinded_message, keyset_id
                 ) VALUES ($1, 1, $2::bytea, $3)",
                &[
                    &melt_quote_id,
                    &pending_output.blinded_message.to_compressed_bytes().as_slice(),
                    &*keyset.id(),
                ],
            )
            .await
            .unwrap();
        client.batch_execute("COMMIT").await.unwrap();
        drop(client);
        connection_task.await.unwrap();

        assert_eq!(pending_task.await.unwrap().unwrap(), crate::mint::MintOutcome::OutputsPending);
    }

    async fn create_unpaid_quote(
        database: &database::Pool,
        amount: u64,
        index: usize,
    ) -> (crate::mint::QuoteId, database::queries::mint_quotes::PaymentHash) {
        let crate::mint::QuoteOutcome::Quoted { quote_id, .. } = crate::mint::quote(
            database,
            database::queries::keysets::MintUnit::Sat,
            amount,
            None,
            None,
        )
        .await
        .unwrap() else {
            panic!("expected quoted");
        };
        let invoice = database::queries::mint_quotes::Bolt11Invoice::new(format!(
            "lnbc100n1p0test{}",
            "q".repeat(index + 1)
        ))
        .unwrap();
        let mut hash_bytes = [0_u8; 32];
        let index_bytes = u64::try_from(index + 1).unwrap().to_be_bytes();
        hash_bytes[..8].copy_from_slice(&index_bytes);
        let payment_hash = database::queries::mint_quotes::PaymentHash::new(hash_bytes);
        assert!(matches!(
            crate::mint::record_invoice(database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        (quote_id, payment_hash)
    }

    #[tokio::test]
    async fn paid_batch_settles_multiple_quotes_caps_amounts_and_notifies_in_order() {
        let (test_database, database, _mint_keys, _keyset) = setup(4).await;

        let (_already_paid_id, already_paid_hash) = create_unpaid_quote(&database, 10, 0).await;
        let index_one = database::types::PositiveBigint::try_from(1).unwrap();
        let initial = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash: already_paid_hash,
                amount_paid_satoshis: non_negative(10),
                settle_index: index_one,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!((initial.credited, initial.unmatched, initial.cursor), (1, 0, Some(1)));

        let (q1_id, q1_hash) = create_unpaid_quote(&database, 100, 1).await;
        let (q2_id, q2_hash) = create_unpaid_quote(&database, 50, 2).await;
        let (q3_id, q3_hash) = create_unpaid_quote(&database, 80, 3).await;
        let (q4_id, q4_hash) = create_unpaid_quote(&database, 40, 4).await;
        let unknown_hash = database::queries::mint_quotes::PaymentHash::new([0xff; 32]);

        let (client, mut connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let listener_task = tokio::spawn(async move {
            let mut stream = std::future::poll_fn(|cx| connection.poll_message(cx));
            while let Some(message) =
                std::future::poll_fn(|cx| std::pin::Pin::new(&mut stream).poll(cx)).await
            {
                if let Ok(tokio_postgres::AsyncMessage::Notification(notification)) = message
                    && tx.send(notification.payload().to_owned()).is_err()
                {
                    break;
                }
            }
        });
        client.batch_execute("LISTEN watch").await.unwrap();

        let settled = crate::mint::paid(
            &database,
            vec![
                crate::mint::SettledInvoice {
                    payment_hash: already_paid_hash,
                    amount_paid_satoshis: non_negative(10),
                    settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: unknown_hash,
                    amount_paid_satoshis: non_negative(99),
                    settle_index: database::types::PositiveBigint::try_from(3).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: q3_hash,
                    amount_paid_satoshis: non_negative(30),
                    settle_index: database::types::PositiveBigint::try_from(4).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: q3_hash,
                    amount_paid_satoshis: non_negative(60),
                    settle_index: database::types::PositiveBigint::try_from(5).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: q1_hash,
                    amount_paid_satoshis: non_negative(45),
                    settle_index: database::types::PositiveBigint::try_from(6).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: q2_hash,
                    amount_paid_satoshis: non_negative(500),
                    settle_index: database::types::PositiveBigint::try_from(7).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: q4_hash,
                    amount_paid_satoshis: non_negative(40),
                    settle_index: database::types::PositiveBigint::try_from(8).unwrap(),
                },
            ],
            None,
        )
        .await
        .unwrap();
        assert_eq!((settled.credited, settled.unmatched, settled.cursor), (4, 1, Some(8)));

        for (quote_id, expected_paid) in [(q1_id, 45), (q2_id, 50), (q3_id, 60), (q4_id, 40)] {
            let crate::mint::FindQuoteOutcome::Found(found) =
                crate::mint::find_quote(&database, quote_id).await.unwrap()
            else {
                panic!("expected quote");
            };
            assert_eq!(found.amount_paid(), expected_paid);
        }

        let mut received = Vec::new();
        for _ in 0..4 {
            let payload = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            received.push(payload);
        }
        let expected_payloads = [q1_id, q2_id, q3_id, q4_id]
            .into_iter()
            .map(|id| format!("mint-quote {}", id.digest().to_hex()))
            .collect::<Vec<_>>();
        assert_eq!(received, expected_payloads);

        let empty_unpaid = crate::mint::paid(
            &database,
            vec![
                crate::mint::SettledInvoice {
                    payment_hash: q1_hash,
                    amount_paid_satoshis: non_negative(45),
                    settle_index: database::types::PositiveBigint::try_from(12).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: unknown_hash,
                    amount_paid_satoshis: non_negative(10),
                    settle_index: database::types::PositiveBigint::try_from(15).unwrap(),
                },
            ],
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            (empty_unpaid.credited, empty_unpaid.unmatched, empty_unpaid.cursor),
            (0, 1, Some(15))
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), rx.recv()).await.is_err()
        );

        drop(client);
        listener_task.abort();
    }

    async fn paid_statements(batch_size: usize) -> u64 {
        let test_database = database::testing::test_database().await;
        let seed_pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            CONNECTION_WAIT_MAX,
        )
        .unwrap();
        let mut settled = Vec::with_capacity(batch_size);
        for index in 0..batch_size {
            let (_, payment_hash) = create_unpaid_quote(&seed_pool, 100, index).await;
            settled.push(crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(100),
                settle_index: database::types::PositiveBigint::try_from(
                    i64::try_from(index + 1).unwrap(),
                )
                .unwrap(),
            });
        }

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let measure_pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            CONNECTION_WAIT_MAX,
        )
        .unwrap();
        let outcome = crate::mint::paid(&measure_pool, settled, None).await.unwrap();
        assert_eq!(outcome.credited, batch_size);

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
        assert!(operations > 0, "measure_pool recorded no operations");
        operations
    }

    #[tokio::test]
    async fn paid_statements_do_not_grow_with_the_batch() {
        assert_eq!(paid_statements(2).await, paid_statements(crate::mint::SETTLED_BATCH_MAX).await);
    }

    #[tokio::test]
    async fn nut20_signature_enforcement_and_nut19_mint_replay() {
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
        let current_for_clock = std::sync::Arc::clone(&current);
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(
                current_for_clock.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap()
        });
        let (_test_database, database, mint_keys, keyset) = setup_with_clock(2, clock).await;
        let wallet_secret = cashu::SecretKey::from_bytes(&[0x91; 32]).unwrap();
        let wallet_pubkey = wallet_secret.public_key();
        let wrong_secret = cashu::SecretKey::from_bytes(&[0x92; 32]).unwrap();
        let crate::mint::QuoteOutcome::Quoted { quote_id, quote } = crate::mint::quote(
            &database,
            database::queries::keysets::MintUnit::Sat,
            8,
            None,
            Some(wallet_pubkey),
        )
        .await
        .unwrap() else {
            panic!("expected quoted");
        };
        assert_eq!(quote.core().pubkey(), Some(wallet_pubkey));

        let (output, _, _) = make_output(keyset.keyset_id().get(), 8, "nut20-out");
        let nut20_outputs = [cashu::MintQuoteOutput {
            amount: output.amount.get(),
            blinded_message: output.blinded_message,
        }];
        let message =
            cashu::mint_quote_signature_message(&quote_id.to_hyphenated_string(), &nut20_outputs);
        let signature = cashu::sign_schnorr_message(&wallet_secret, &message);
        let wrong_signature = cashu::sign_schnorr_message(&wrong_secret, &message);

        let missing_quote_id =
            crate::mint::QuoteId::parse("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b").unwrap();
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                missing_quote_id,
                batch(vec![output]),
                Some(wrong_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::NotFound
        );

        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0nut20".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x99; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output]),
                Some(wrong_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output]),
                Some(signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::NotPaid
        );

        let quote_life_secs = i64::try_from(crate::mint::QUOTE_LIFE.as_secs()).unwrap();
        current.store(START_UNIX + quote_life_secs, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output]),
                Some(wrong_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output]),
                Some(signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::Expired
        );
        current.store(START_UNIX, std::sync::atomic::Ordering::SeqCst);

        let index_one = database::types::PositiveBigint::try_from(1).unwrap();
        let settled = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(8),
                settle_index: index_one,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);

        let (oversized_output, _, _) = make_output(keyset.keyset_id().get(), 16, "nut20-big");
        let oversized_message = cashu::mint_quote_signature_message(
            &quote_id.to_hyphenated_string(),
            &[cashu::MintQuoteOutput {
                amount: oversized_output.amount.get(),
                blinded_message: oversized_output.blinded_message,
            }],
        );
        let oversized_signature = cashu::sign_schnorr_message(&wallet_secret, &oversized_message);
        let oversized_wrong = cashu::sign_schnorr_message(&wrong_secret, &oversized_message);
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![oversized_output]),
                Some(oversized_wrong),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![oversized_output]),
                Some(oversized_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::Unbalanced
        );

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output]),
                Some(wrong_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );

        let first = crate::mint::mint(
            &database,
            &mint_keys,
            quote_id,
            batch(vec![output]),
            Some(signature),
        )
        .await
        .unwrap();
        let crate::mint::MintOutcome::Minted(signatures) = first else {
            panic!("expected Minted: {first:?}");
        };
        assert_eq!(signatures.len(), 1);

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, batch(vec![output]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![output]),
                Some(wrong_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        let replayed = crate::mint::mint(
            &database,
            &mint_keys,
            quote_id,
            batch(vec![output]),
            Some(signature),
        )
        .await
        .unwrap();
        assert_eq!(replayed, crate::mint::MintOutcome::Minted(signatures));

        let (other_output, _, _) = make_output(keyset.keyset_id().get(), 8, "nut20-other");
        let other_message = cashu::mint_quote_signature_message(
            &quote_id.to_hyphenated_string(),
            &[cashu::MintQuoteOutput {
                amount: other_output.amount.get(),
                blinded_message: other_output.blinded_message,
            }],
        );
        let other_signature = cashu::sign_schnorr_message(&wallet_secret, &other_message);
        let other_wrong = cashu::sign_schnorr_message(&wrong_secret, &other_message);
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![other_output]),
                Some(other_wrong),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                batch(vec![other_output]),
                Some(other_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::AlreadyIssued
        );

        let unlocked_quote_id = create_paid_quote(&database, 8, 2).await;
        let (unlocked_output, _, _) = make_output(keyset.keyset_id().get(), 8, "unlocked-out");
        let unlocked = crate::mint::mint(
            &database,
            &mint_keys,
            unlocked_quote_id,
            batch(vec![unlocked_output]),
            Some(wrong_signature),
        )
        .await
        .unwrap();
        assert!(matches!(unlocked, crate::mint::MintOutcome::Minted(_)));
    }

    #[tokio::test]
    async fn purge_respects_grace_margin_and_settlement_sync_watermark() {
        const START_UNIX: i64 = 1_762_600_000;
        let test_database = database::testing::test_database().await;
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
        let current_for_clock = std::sync::Arc::clone(&current);
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(
                current_for_clock.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap()
        });
        let database = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            CONNECTION_WAIT_MAX,
            clock,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(keyset) =
            crate::keysets::boot(&database, &mint_keys).await.unwrap()
        else {
            panic!("expected initial keyset");
        };

        let quote_life_secs = i64::try_from(crate::mint::QUOTE_LIFE.as_secs()).unwrap();
        let grace_secs = i64::try_from(crate::mint::QUOTE_PURGE_GRACE.as_secs()).unwrap();
        let expires_unix = START_UNIX + quote_life_secs;
        let batch_max = std::num::NonZeroU16::new(100).unwrap();

        let (paid_id, paid_hash) = create_unpaid_quote(&database, 8, 1).await;
        let (unpaid_id, _unpaid_hash) = create_unpaid_quote(&database, 8, 2).await;

        let crate::mint::QuoteOutcome::Quoted { quote_id: awaiting_id, quote: awaiting } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 8, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let pending = crate::mint::pending_invoice(&database, awaiting_id.digest()).await.unwrap();
        assert!(matches!(
            pending,
            crate::mint::PendingInvoiceOutcome::Pending { expires_at, .. }
                if expires_at == awaiting.core().expires_at()
        ));

        current.store(expires_unix, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            crate::mint::pending_invoice(&database, awaiting_id.digest()).await.unwrap(),
            crate::mint::PendingInvoiceOutcome::Expired
        );

        current.store(expires_unix + 10, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            0
        );

        let sync_just_after_expiry =
            time::OffsetDateTime::from_unix_timestamp(expires_unix + 10).unwrap();
        let empty_sync =
            crate::mint::paid(&database, Vec::new(), Some(sync_just_after_expiry)).await.unwrap();
        assert_eq!((empty_sync.credited, empty_sync.unmatched, empty_sync.cursor), (0, 0, None));
        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            0
        );

        current.store(expires_unix + grace_secs + 600, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            0
        );

        let one_second_before_grace =
            time::OffsetDateTime::from_unix_timestamp(expires_unix + grace_secs - 1).unwrap();
        assert_eq!(
            crate::mint::record_settlement_sync(&database, one_second_before_grace).await.unwrap(),
            one_second_before_grace
        );
        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            0
        );

        let at_grace_boundary =
            time::OffsetDateTime::from_unix_timestamp(expires_unix + grace_secs).unwrap();
        let credited = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash: paid_hash,
                amount_paid_satoshis: non_negative(8),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }],
            Some(at_grace_boundary),
        )
        .await
        .unwrap();
        assert_eq!((credited.credited, credited.unmatched, credited.cursor), (1, 0, Some(1)));

        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            2
        );
        assert!(matches!(
            crate::mint::find_quote(&database, unpaid_id).await.unwrap(),
            crate::mint::FindQuoteOutcome::NotFound
        ));
        assert!(matches!(
            crate::mint::find_quote(&database, awaiting_id).await.unwrap(),
            crate::mint::FindQuoteOutcome::NotFound
        ));
        assert!(matches!(
            crate::mint::find_quote(&database, paid_id).await.unwrap(),
            crate::mint::FindQuoteOutcome::Found(quote)
                if matches!(*quote, database::queries::mint_quotes::MintQuote::Paid(_))
        ));

        let (output, _, _) = make_output(keyset.keyset_id().get(), 8, "after-purge-mint");
        assert!(matches!(
            crate::mint::mint(&database, &mint_keys, paid_id, batch(vec![output]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Minted(_)
        ));

        let (future_sync_id, _) = create_unpaid_quote(&database, 8, 3).await;
        let future_expires_unix =
            current.load(std::sync::atomic::Ordering::SeqCst) + quote_life_secs;
        let future_sync =
            time::OffsetDateTime::from_unix_timestamp(future_expires_unix + grace_secs + 120)
                .unwrap();
        assert_eq!(
            crate::mint::record_settlement_sync(&database, future_sync).await.unwrap(),
            future_sync
        );
        current.store(future_expires_unix + 60, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            0
        );
        assert!(matches!(
            crate::mint::find_quote(&database, future_sync_id).await.unwrap(),
            crate::mint::FindQuoteOutcome::Found(_)
        ));
    }

    struct CaptureErrors {
        events: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    struct MessageVisitor {
        fields: Vec<String>,
    }

    impl tracing::field::Visit for MessageVisitor {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.fields.push(format!("{}={value:?}", field.name()));
        }

        fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
            self.fields.push(format!("{}={value}", field.name()));
        }

        fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
            self.fields.push(format!("{}={value}", field.name()));
        }

        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CaptureErrors {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if *event.metadata().level() != tracing::Level::ERROR {
                return;
            }
            let mut visitor = MessageVisitor { fields: Vec::new() };
            event.record(&mut visitor);
            self.events.lock().unwrap().push(visitor.fields.join(" "));
        }
    }

    #[tokio::test]
    async fn settled_invoice_without_quote_logs_error_and_increments_metric() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let (test_database, database, _mint_keys, _keyset) = setup(2).await;
        let (_quote_id, known_hash) = create_unpaid_quote(&database, 21, 1).await;
        let unknown_one = database::queries::mint_quotes::PaymentHash::new([0xaa; 32]);
        let unknown_two = database::queries::mint_quotes::PaymentHash::new([0xbb; 32]);
        let zero_sat_unknown = database::queries::mint_quotes::PaymentHash::new([0xcc; 32]);

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry()
            .with(CaptureErrors { events: std::sync::Arc::clone(&captured) });
        let _guard = tracing::subscriber::set_default(subscriber);

        let read_metric = || {
            meters.force_flush().unwrap();
            let finished = exporter.get_finished_metrics().unwrap();
            finished
                .last()
                .into_iter()
                .flat_map(opentelemetry_sdk::metrics::data::ResourceMetrics::scope_metrics)
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
                .filter(|metric| metric.name() == crate::mint::SETTLED_WITHOUT_QUOTE_METRIC)
                .flat_map(|metric| {
                    let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                        opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                    ) = metric.data()
                    else {
                        panic!("settled_without_quote is a u64 counter sum");
                    };
                    sum.data_points()
                        .map(opentelemetry_sdk::metrics::data::SumDataPoint::value)
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<u64>>()
        };

        let matched = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash: known_hash,
                amount_paid_satoshis: non_negative(21),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!((matched.credited, matched.unmatched, matched.cursor), (1, 0, Some(1)));
        assert!(captured.lock().unwrap().is_empty());
        assert_eq!(read_metric(), Vec::<u64>::new());

        let outcome = crate::mint::paid(
            &database,
            vec![
                crate::mint::SettledInvoice {
                    payment_hash: unknown_one,
                    amount_paid_satoshis: non_negative(77),
                    settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: unknown_two,
                    amount_paid_satoshis: non_negative(55),
                    settle_index: database::types::PositiveBigint::try_from(3).unwrap(),
                },
                crate::mint::SettledInvoice {
                    payment_hash: zero_sat_unknown,
                    amount_paid_satoshis: non_negative(0),
                    settle_index: database::types::PositiveBigint::try_from(4).unwrap(),
                },
            ],
            None,
        )
        .await
        .unwrap();
        assert_eq!((outcome.credited, outcome.unmatched, outcome.cursor), (0, 2, Some(4)));

        let replay = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash: known_hash,
                amount_paid_satoshis: non_negative(21),
                settle_index: database::types::PositiveBigint::try_from(5).unwrap(),
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!((replay.credited, replay.unmatched, replay.cursor), (0, 0, Some(5)));
        assert_eq!(
            read_unmatched_rows(test_database.url()).await,
            vec![
                (unknown_one.as_bytes().to_vec(), 77, 2, true),
                (unknown_two.as_bytes().to_vec(), 55, 3, true),
            ]
        );

        let events = captured.lock().unwrap().clone();
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(events[0].contains(&unknown_one.to_hex()), "{events:?}");
        assert!(events[0].contains("amount_paid_satoshis=77"), "{events:?}");
        assert!(events[0].contains("settle_index=2"), "{events:?}");
        assert!(events[1].contains(&unknown_two.to_hex()), "{events:?}");
        assert!(events[1].contains("amount_paid_satoshis=55"), "{events:?}");
        assert!(events[1].contains("settle_index=3"), "{events:?}");

        assert_eq!(read_metric(), [2]);
        meters.shutdown().unwrap();
    }

    async fn create_paid_quote(
        database: &database::Pool,
        amount: u64,
        index: usize,
    ) -> crate::mint::QuoteId {
        let (quote_id, payment_hash) = create_unpaid_quote(database, amount, index).await;
        let settle_index =
            database::types::PositiveBigint::try_from(i64::try_from(index + 1).unwrap()).unwrap();
        let settled = crate::mint::paid(
            database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: non_negative(i64::try_from(amount).unwrap()),
                settle_index,
            }],
            None,
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);
        quote_id
    }

    async fn count_mint_statements(
        database_url: &str,
        mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
        quote_id: crate::mint::QuoteId,
        output: crate::swap::BlindedMessageInput,
    ) -> (crate::mint::MintOutcome, u64) {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let measure_pool = database::testing::pool(
            database_url,
            std::num::NonZeroU16::new(2).unwrap(),
            CONNECTION_WAIT_MAX,
        )
        .unwrap();
        let outcome =
            crate::mint::mint(&measure_pool, mint_keys, quote_id, batch(vec![output]), None)
                .await
                .unwrap();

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
        (outcome, operations)
    }

    #[tokio::test]
    async fn warm_cache_mint_runs_seven_statements_and_cold_cache_falls_back_to_lookup() {
        let (test_database, seed_pool, warm_keys, keyset) = setup(2).await;
        let quote_warm = create_paid_quote(&seed_pool, 8, 1).await;
        let quote_cold_first = create_paid_quote(&seed_pool, 8, 2).await;
        let quote_cold_second = create_paid_quote(&seed_pool, 8, 3).await;

        let (warm_out, _, _) = make_output(keyset.keyset_id().get(), 8, "warm-stmt");
        let (warm_outcome, warm_ops) =
            count_mint_statements(test_database.url(), &warm_keys, quote_warm, warm_out).await;
        assert!(matches!(warm_outcome, crate::mint::MintOutcome::Minted(_)));
        assert_eq!(warm_ops, 7);

        let cold_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let (_, missing_before) = cold_keys.cached_metadata(&[keyset.keyset_id()]);
        assert_eq!(missing_before, vec![keyset.keyset_id()]);

        let (cold_out_first, _, _) = make_output(keyset.keyset_id().get(), 8, "cold-stmt-1");
        let (cold_outcome_first, cold_ops_first) = count_mint_statements(
            test_database.url(),
            &cold_keys,
            quote_cold_first,
            cold_out_first,
        )
        .await;
        assert!(matches!(cold_outcome_first, crate::mint::MintOutcome::Minted(_)));
        assert_eq!(cold_ops_first, 8);

        let (cached_after, missing_after) = cold_keys.cached_metadata(&[keyset.keyset_id()]);
        assert_eq!(missing_after, Vec::new());
        assert!(matches!(
            cached_after.get(&keyset.keyset_id()),
            Some(crate::keysets::CachedKeyset::Active(_))
        ));

        let (cold_out_second, _, _) = make_output(keyset.keyset_id().get(), 8, "cold-stmt-2");
        let (cold_outcome_second, cold_ops_second) = count_mint_statements(
            test_database.url(),
            &cold_keys,
            quote_cold_second,
            cold_out_second,
        )
        .await;
        assert!(matches!(cold_outcome_second, crate::mint::MintOutcome::Minted(_)));
        assert_eq!(cold_ops_second, 7);
    }

    #[tokio::test]
    async fn cross_instance_keyset_deactivation_invalidates_cache_and_preserves_replay() {
        let setup = crate::admin_sessions::tests::setup().await;
        let database = setup.database.clone();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(keyset) =
            crate::keysets::boot(&database, &mint_keys).await.unwrap()
        else {
            panic!("expected initial keyset");
        };

        let quote_partial = create_paid_quote(&database, 8, 1).await;
        let quote_stale = create_paid_quote(&database, 8, 2).await;
        let quote_after_invalidation = create_paid_quote(&database, 8, 3).await;

        let (partial_out, _, _) = make_output(keyset.keyset_id().get(), 4, "rot-partial");
        let crate::mint::MintOutcome::Minted(partial_sigs) =
            crate::mint::mint(&database, &mint_keys, quote_partial, batch(vec![partial_out]), None)
                .await
                .unwrap()
        else {
            panic!("expected Minted");
        };

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator =
            crate::admin_permissions::tests::other(&setup, "op-mint-rot@example.com").await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let proof = || {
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
                &database,
                &step_up_keys,
                &first_admin.token,
                proof(),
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
        let replica_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::RotateOutcome::Rotated(_) = crate::keysets::rotate(
            &database,
            &step_up_keys,
            &replica_keys,
            &operator.token,
            proof(),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: keyset.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let (cached_before, _) = mint_keys.cached_metadata(&[keyset.keyset_id()]);
        assert!(matches!(
            cached_before.get(&keyset.keyset_id()),
            Some(crate::keysets::CachedKeyset::Active(_))
        ));

        let (stale_out, _, _) = make_output(keyset.keyset_id().get(), 8, "rot-stale");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_stale, batch(vec![stale_out]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::InactiveKeyset
        );

        let (cached_after, missing_after) = mint_keys.cached_metadata(&[keyset.keyset_id()]);
        assert_eq!(missing_after, Vec::new());
        assert!(matches!(
            cached_after.get(&keyset.keyset_id()),
            Some(crate::keysets::CachedKeyset::Inactive(_))
        ));

        let (after_out, _, _) = make_output(keyset.keyset_id().get(), 8, "rot-after-inv");
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_after_invalidation,
                batch(vec![after_out]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::InactiveKeyset
        );

        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_partial,
                batch(vec![partial_out]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::Minted(partial_sigs.clone())
        );

        let crate::mint::StageOutcome::Staged(staged_replay) =
            crate::mint::stage_mint(quote_partial, batch(vec![partial_out]), None)
        else {
            panic!("expected Staged");
        };
        let signed_replay = crate::mint::mint_sign(&mint_keys, &staged_replay, keyset).unwrap();
        let commit_replay = database
            .write(async move |connection| {
                crate::mint::mint_commit(connection, &staged_replay, &signed_replay.commit).await
            })
            .await
            .unwrap();
        assert!(matches!(
            commit_replay,
            crate::mint::CommitOutcome::ReplayedAfterRotation(signatures)
                if signatures == partial_sigs
        ));

        let (oversized_out, _, _) = make_output(keyset.keyset_id().get(), 8, "commit-unbalanced");
        let crate::mint::StageOutcome::Staged(staged_unbalanced) =
            crate::mint::stage_mint(quote_partial, batch(vec![oversized_out]), None)
        else {
            panic!("expected Staged");
        };
        let signed_unbalanced =
            crate::mint::mint_sign(&mint_keys, &staged_unbalanced, keyset).unwrap();
        let commit_unbalanced = database
            .write(async move |connection| {
                crate::mint::mint_commit(connection, &staged_unbalanced, &signed_unbalanced.commit)
                    .await
            })
            .await
            .unwrap();
        assert!(matches!(
            commit_unbalanced,
            crate::mint::CommitOutcome::Refused(crate::mint::CommitRefusal::Mintable(
                crate::mint::MintableRefusal::Unbalanced
            ))
        ));
        assert_eq!(
            crate::mint::CommitRefusal::Mintable(crate::mint::MintableRefusal::Unbalanced)
                .into_outcome(),
            crate::mint::MintOutcome::Unbalanced
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nut19_replays_concurrent_races_and_nut08_conflicts_on_unissued_quotes() {
        let (test_database, database, mint_keys, keyset) = setup(8).await;

        let quote_full_race = create_paid_quote(&database, 8, 1).await;
        let (full_race_out, _, _) = make_output(keyset.keyset_id().get(), 8, "full-race-replay");
        let workers = 4;
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(workers));
        let mut full_tasks = tokio::task::JoinSet::new();
        for _ in 0..workers {
            let database = database.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            full_tasks.spawn(async move {
                barrier.wait().await;
                crate::mint::mint(
                    &database,
                    &mint_keys,
                    quote_full_race,
                    batch(vec![full_race_out]),
                    None,
                )
                .await
                .unwrap()
            });
        }
        let mut full_results = Vec::with_capacity(workers);
        while let Some(result) = full_tasks.join_next().await {
            let crate::mint::MintOutcome::Minted(sigs) = result.unwrap() else {
                panic!("expected Minted for concurrent full-quote replay");
            };
            full_results.push(sigs);
        }
        for sigs in &full_results[1..] {
            assert_eq!(sigs, &full_results[0]);
        }
        let crate::mint::FindQuoteOutcome::Found(full_quote) =
            crate::mint::find_quote(&database, quote_full_race).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(full_quote.amount_issued(), 8);

        let quote_partial_race = create_paid_quote(&database, 10, 2).await;
        let (partial_race_out, _, _) =
            make_output(keyset.keyset_id().get(), 4, "partial-race-replay");
        let partial_barrier = std::sync::Arc::new(tokio::sync::Barrier::new(workers));
        let mut partial_tasks = tokio::task::JoinSet::new();
        for _ in 0..workers {
            let database = database.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&partial_barrier);
            partial_tasks.spawn(async move {
                barrier.wait().await;
                crate::mint::mint(
                    &database,
                    &mint_keys,
                    quote_partial_race,
                    batch(vec![partial_race_out]),
                    None,
                )
                .await
                .unwrap()
            });
        }
        let mut partial_results = Vec::with_capacity(workers);
        while let Some(result) = partial_tasks.join_next().await {
            let crate::mint::MintOutcome::Minted(sigs) = result.unwrap() else {
                panic!("expected Minted for concurrent partial-quote replay");
            };
            partial_results.push(sigs);
        }
        for sigs in &partial_results[1..] {
            assert_eq!(sigs, &partial_results[0]);
        }
        let crate::mint::FindQuoteOutcome::Found(partial_quote) =
            crate::mint::find_quote(&database, quote_partial_race).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(partial_quote.amount_issued(), 4);

        let (rest_out, _, _) = make_output(keyset.keyset_id().get(), 4, "partial-race-rest");
        let crate::mint::MintOutcome::Minted(rest_sigs) = crate::mint::mint(
            &database,
            &mint_keys,
            quote_partial_race,
            batch(vec![rest_out]),
            None,
        )
        .await
        .unwrap() else {
            panic!("expected Minted");
        };
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_partial_race,
                batch(vec![partial_race_out]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::Minted(partial_results[0].clone())
        );
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_partial_race,
                batch(vec![rest_out]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::Minted(rest_sigs)
        );

        let quote_unissued = create_paid_quote(&database, 8, 3).await;
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_unissued,
                batch(vec![full_race_out]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::AlreadySigned
        );
        let crate::mint::FindQuoteOutcome::Found(still_unissued) =
            crate::mint::find_quote(&database, quote_unissued).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(still_unissued.amount_issued(), 0);

        let (pending_change_out, _, _) =
            make_output(keyset.keyset_id().get(), 4, "unissued-pending-change");
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });
        let melt_quote_id: i64 = client
            .query_one(
                "INSERT INTO melt_quotes (
                   quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                   created_at, expires_at, state_version
                 ) VALUES ($1::bytea, 'sat', 8, 2, 'lnbc80n1p0pend', $2::bytea,
                   now(), now() + INTERVAL '10 minutes', 0)
                 RETURNING id",
                &[&[0xaa_u8; 32].as_slice(), &[0xbb_u8; 32].as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        client
            .execute(
                "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                &[&pending_change_out.blinded_message.to_compressed_bytes().as_slice()],
            )
            .await
            .unwrap();
        client
            .execute(
                "INSERT INTO melt_change_outputs (
                   melt_quote_id, slot, blinded_message, keyset_id
                 ) VALUES ($1, 1, $2::bytea, $3)",
                &[
                    &melt_quote_id,
                    &pending_change_out.blinded_message.to_compressed_bytes().as_slice(),
                    &*keyset.id(),
                ],
            )
            .await
            .unwrap();
        drop(client);
        connection_task.await.unwrap();

        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_unissued,
                batch(vec![pending_change_out]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::OutputsPending
        );

        let (signed_four, _, _) = make_output(keyset.keyset_id().get(), 4, "already-signed-4");
        let quote_seed = create_paid_quote(&database, 4, 4).await;
        assert!(matches!(
            crate::mint::mint(&database, &mint_keys, quote_seed, batch(vec![signed_four]), None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Minted(_)
        ));
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_unissued,
                batch(vec![pending_change_out, signed_four]),
                None,
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::AlreadySigned
        );
        let crate::mint::FindQuoteOutcome::Found(still_unissued_after) =
            crate::mint::find_quote(&database, quote_unissued).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(still_unissued_after.amount_issued(), 0);
    }

    #[tokio::test]
    async fn verify_lightning_node_records_matches_and_rejects_mismatch() {
        let (_test_database, database, _mint_keys, _keyset) = setup(2).await;
        let first_hex = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let other_hex = "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5";
        let first = crate::melt::NodePubkey::from_hex(first_hex).unwrap();
        let other = crate::melt::NodePubkey::from_hex(other_hex).unwrap();

        assert_eq!(
            crate::mint::verify_lightning_node(&database, first).await.unwrap(),
            crate::mint::LightningNodeBinding::Recorded
        );
        assert_eq!(
            crate::mint::verify_lightning_node(&database, first).await.unwrap(),
            crate::mint::LightningNodeBinding::Matched
        );

        let error = crate::mint::verify_lightning_node(&database, other).await.unwrap_err();
        let crate::mint::LightningNodeError::Mismatch { expected, observed } = error else {
            panic!("expected Mismatch: {error:?}");
        };
        assert_eq!(expected, first);
        assert_eq!(observed, other);
        let message = error.to_string();
        assert!(message.contains(first_hex), "{message}");
        assert!(message.contains(other_hex), "{message}");
        assert!(message.contains("docs/runbooks/disaster-recovery.md"), "{message}");
    }

    #[test]
    fn mint_request_digest_matches_golden_vector() {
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
        let outputs = crate::swap::SwapBatch::try_from_vec(vec![
            crate::swap::BlindedMessageInput {
                amount: database::queries::Denomination::new(8).unwrap(),
                keyset_id: keyset_a,
                blinded_message: point_1,
            },
            crate::swap::BlindedMessageInput {
                amount: database::queries::Denomination::new(4).unwrap(),
                keyset_id: keyset_b,
                blinded_message: point_2,
            },
        ])
        .unwrap();

        let mut reference = sha2::Sha256::new();
        reference.update(b"cashu-mint:nut19:mint:v1");
        reference.update(quote_digest.to_hex().as_bytes());
        reference.update(2_u32.to_be_bytes());
        reference.update(8_u64.to_be_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_a.as_bytes());
        reference.update(point_1.to_compressed_bytes());
        reference.update(4_u64.to_be_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_b.as_bytes());
        reference.update(point_2.to_compressed_bytes());
        let expected = database::queries::RequestDigest::new(reference.finalize().into());

        let mut keyset_first = crate::swap::Nut19DigestHasher::new(b"cashu-mint:nut19:mint:v1");
        keyset_first.update_quote_digest(quote_digest);
        keyset_first.update_keyset_amount_outputs(&outputs, |output| crate::swap::DigestOutput {
            keyset_id: output.keyset_id,
            amount: output.amount.get(),
            blinded_message: output.blinded_message,
        });

        let actual = crate::mint::mint_request_digest(quote_digest, &outputs);
        assert_eq!(actual, expected);
        assert_ne!(actual, keyset_first.finish());
        let mut actual_hex = String::with_capacity(64);
        for byte in actual.as_bytes() {
            write!(&mut actual_hex, "{byte:02x}").unwrap();
        }
        assert_eq!(actual_hex, "2f52faa4193c273f4422e7c5d07030776faf87fe14b954c62bd286e5bbb3ff5e");
    }

    #[tokio::test]
    async fn seed_cursor_if_empty_seeds_cursor_and_sync_only_without_unpaid_quotes() {
        let (_test_database, database, _mint_keys, _keyset) = setup(2).await;

        assert_eq!(
            crate::mint::inspect_cursor_bootstrap(&database).await.unwrap(),
            crate::mint::CursorBootstrapState::EmptyWithoutUnpaidQuotes
        );

        let tip = database::types::PositiveBigint::try_from(12_345).unwrap();
        let seeded = crate::mint::seed_cursor_if_empty(&database, Some(tip)).await.unwrap();
        let crate::mint::SeedCursorOutcome::Seeded { settle_index, synced_at } = seeded else {
            panic!("expected Seeded: {seeded:?}");
        };
        assert_eq!(settle_index.get(), 12_345);
        assert_eq!(crate::mint::read_cursor(&database).await.unwrap().settle_index, 12_345);
        let stored_sync = database
            .read(async |connection| {
                database::queries::lightning_cursor::read_synced_at(connection).await
            })
            .await
            .unwrap();
        assert_eq!(stored_sync, Some(synced_at));
        assert_eq!(
            crate::mint::inspect_cursor_bootstrap(&database).await.unwrap(),
            crate::mint::CursorBootstrapState::AlreadySeeded { settle_index }
        );

        let higher_tip = database::types::PositiveBigint::try_from(99_999).unwrap();
        assert_eq!(
            crate::mint::seed_cursor_if_empty(&database, Some(higher_tip)).await.unwrap(),
            crate::mint::SeedCursorOutcome::AlreadySeeded
        );
        assert_eq!(crate::mint::read_cursor(&database).await.unwrap().settle_index, 12_345);
    }

    #[tokio::test]
    async fn seed_cursor_if_empty_records_sync_for_empty_history_and_blocks_on_unpaid_quotes() {
        let (_test_database, database, _mint_keys, _keyset) = setup(2).await;

        let empty_outcome = crate::mint::seed_cursor_if_empty(&database, None).await.unwrap();
        let crate::mint::SeedCursorOutcome::SyncedEmptyHistory { synced_at } = empty_outcome else {
            panic!("expected SyncedEmptyHistory: {empty_outcome:?}");
        };
        assert_eq!(crate::mint::read_cursor(&database).await.unwrap().settle_index, 0);
        let stored_sync = database
            .read(async |connection| {
                database::queries::lightning_cursor::read_synced_at(connection).await
            })
            .await
            .unwrap();
        assert_eq!(stored_sync, Some(synced_at));

        let (_test_database_2, database_2, _mint_keys_2, _keyset_2) = setup(2).await;
        let _quote = create_unpaid_quote(&database_2, 10, 0).await;
        assert_eq!(
            crate::mint::inspect_cursor_bootstrap(&database_2).await.unwrap(),
            crate::mint::CursorBootstrapState::EmptyWithUnpaidQuotes
        );
        let tip = database::types::PositiveBigint::try_from(500).unwrap();
        assert_eq!(
            crate::mint::seed_cursor_if_empty(&database_2, Some(tip)).await.unwrap(),
            crate::mint::SeedCursorOutcome::BlockedByUnpaidQuotes
        );
        assert_eq!(crate::mint::read_cursor(&database_2).await.unwrap().settle_index, 0);
        let stored_sync_2 = database_2
            .read(async |connection| {
                database::queries::lightning_cursor::read_synced_at(connection).await
            })
            .await
            .unwrap();
        assert_eq!(stored_sync_2, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn seed_cursor_if_empty_concurrent_pods_seed_once_without_error() {
        let (_test_database, database, _mint_keys, _keyset) = setup(8).await;
        let workers = 4;
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(workers));
        let tip = database::types::PositiveBigint::try_from(7_777).unwrap();
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..workers {
            let database = database.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            tasks.spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(1),
                    crate::mint::seed_cursor_if_empty(&database, Some(tip)),
                )
                .await
            });
        }
        let mut seeded_count = 0_usize;
        let mut already_seeded_count = 0_usize;
        while let Some(joined) = tasks.join_next().await {
            match joined.unwrap().unwrap() {
                crate::mint::SeedCursorOutcome::Seeded { settle_index, .. } => {
                    assert_eq!(settle_index.get(), 7_777);
                    seeded_count += 1;
                },
                crate::mint::SeedCursorOutcome::AlreadySeeded => {
                    already_seeded_count += 1;
                },
                other => panic!("unexpected concurrent bootstrap outcome: {other:?}"),
            }
        }
        assert_eq!(seeded_count, 1);
        assert_eq!(already_seeded_count, workers - 1);
        assert_eq!(crate::mint::read_cursor(&database).await.unwrap().settle_index, 7_777);
    }

    #[tokio::test]
    async fn read_cursor_returns_synced_at_and_record_settlement_sync_now_advances_it() {
        let (_test_database, database, _mint_keys, _keyset) = setup(2).await;

        let initial = crate::mint::read_cursor(&database).await.unwrap();
        assert_eq!(initial.settle_index, 0);
        assert_eq!(initial.synced_at, None);

        let recorded = crate::mint::record_settlement_sync_now(&database).await.unwrap();
        let after = crate::mint::read_cursor(&database).await.unwrap();
        assert_eq!(after.settle_index, 0);
        assert_eq!(after.synced_at, Some(recorded));
        assert!(after.read_at >= recorded);
    }

    #[tokio::test]
    async fn quote_with_limits_records_liabilities_full_metric() {
        let (_test_database, database, _mint_keys, _keyset) = setup(2).await;

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let read_metric = || {
            meters.force_flush().unwrap();
            let finished = exporter.get_finished_metrics().unwrap();
            finished
                .last()
                .into_iter()
                .flat_map(opentelemetry_sdk::metrics::data::ResourceMetrics::scope_metrics)
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
                .filter(|metric| metric.name() == crate::mint::LIABILITIES_FULL_METRIC)
                .flat_map(|metric| {
                    let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                        opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                    ) = metric.data()
                    else {
                        panic!("liabilities_full is a u64 counter sum");
                    };
                    sum.data_points()
                        .map(opentelemetry_sdk::metrics::data::SumDataPoint::value)
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<u64>>()
        };

        let limits = crate::mint::MintLimits::new(10, 100, crate::mint::QUOTE_LIFE)
            .unwrap()
            .with_liabilities_max(std::num::NonZeroU64::new(50));

        let out_of_range = crate::mint::quote_with_limits(
            &database,
            database::queries::keysets::MintUnit::Sat,
            5,
            None,
            None,
            &limits,
        )
        .await
        .unwrap();
        assert!(matches!(out_of_range, crate::mint::QuoteOutcome::AmountOutOfRange));
        assert_eq!(read_metric(), Vec::<u64>::new());

        let quoted = crate::mint::quote_with_limits(
            &database,
            database::queries::keysets::MintUnit::Sat,
            30,
            None,
            None,
            &limits,
        )
        .await
        .unwrap();
        assert!(matches!(quoted, crate::mint::QuoteOutcome::Quoted { .. }));
        assert_eq!(read_metric(), Vec::<u64>::new());

        let refused = crate::mint::quote_with_limits(
            &database,
            database::queries::keysets::MintUnit::Sat,
            51,
            None,
            None,
            &limits,
        )
        .await
        .unwrap();
        assert!(matches!(refused, crate::mint::QuoteOutcome::LiabilitiesFull));
        assert_eq!(read_metric(), vec![1]);

        let refused_again = crate::mint::quote_with_limits(
            &database,
            database::queries::keysets::MintUnit::Sat,
            60,
            None,
            None,
            &limits,
        )
        .await
        .unwrap();
        assert!(matches!(refused_again, crate::mint::QuoteOutcome::LiabilitiesFull));
        assert_eq!(read_metric(), vec![2]);

        meters.shutdown().unwrap();
    }

    fn non_negative(amount: i64) -> database::types::NonNegativeBigint {
        database::types::NonNegativeBigint::try_from(amount).unwrap()
    }

    async fn read_unmatched_rows(url: &str) -> Vec<(Vec<u8>, i64, i64, bool)> {
        let (client, connection) =
            tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });
        let rows = client
            .query(
                "SELECT payment_hash, amount_paid, settle_index, isfinite(recorded_at)
                 FROM unmatched_settled_invoices
                 ORDER BY settle_index",
                &[],
            )
            .await
            .unwrap();
        drop(client);
        connection_task.await.unwrap();
        rows.into_iter().map(|row| (row.get(0), row.get(1), row.get(2), row.get(3))).collect()
    }

    async fn read_cursor_index(url: &str) -> Option<i64> {
        let (client, connection) =
            tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });
        let row = client.query_opt("SELECT settle_index FROM lightning_cursor", &[]).await.unwrap();
        drop(client);
        connection_task.await.unwrap();
        row.map(|row| row.get(0))
    }

    #[tokio::test]
    async fn late_settlement_after_quote_purge_persists_unmatched_invoice() {
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
        let clock_ref = std::sync::Arc::clone(&current);
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(
                clock_ref.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap()
        });
        let (test_database, database, _mint_keys, _keyset) = setup_with_clock(2, clock).await;
        let quote_life_secs = i64::try_from(crate::mint::QUOTE_LIFE.as_secs()).unwrap();
        let grace_secs = i64::try_from(crate::mint::QUOTE_PURGE_GRACE.as_secs()).unwrap();
        let batch_max = std::num::NonZeroU16::new(10).unwrap();

        let (quote_id, payment_hash) = create_unpaid_quote(&database, 12, 1).await;
        let purge_unix = START_UNIX + quote_life_secs + grace_secs + 60;
        current.store(purge_unix, std::sync::atomic::Ordering::SeqCst);
        let synced_at = time::OffsetDateTime::from_unix_timestamp(purge_unix).unwrap();
        assert_eq!(
            crate::mint::record_settlement_sync(&database, synced_at).await.unwrap(),
            synced_at
        );
        assert_eq!(
            crate::mint::delete_expired_unpaid_batch(&database, batch_max).await.unwrap(),
            1
        );
        assert!(matches!(
            crate::mint::find_quote(&database, quote_id).await.unwrap(),
            crate::mint::FindQuoteOutcome::NotFound
        ));

        let settle_index = database::types::PositiveBigint::try_from(7).unwrap();
        let settled_batch = database::queries::NonEmptyBatch::<
            crate::mint::SettledInvoice,
            { crate::mint::SETTLED_BATCH_MAX },
        >::try_from_vec(vec![crate::mint::SettledInvoice {
            payment_hash,
            amount_paid_satoshis: non_negative(12),
            settle_index,
        }])
        .unwrap();
        let outcome = crate::mint::paid_batch(&database, settled_batch, None).await.unwrap();
        assert_eq!((outcome.credited, outcome.unmatched, outcome.cursor.get()), (0, 1, 7));

        assert_eq!(read_cursor_index(test_database.url()).await, Some(7));
        assert_eq!(
            read_unmatched_rows(test_database.url()).await,
            vec![(payment_hash.as_bytes().to_vec(), 12, 7, true)]
        );
    }

    #[tokio::test]
    async fn mixed_batch_commits_quote_credit_and_unmatched_invoice_atomically() {
        let (test_database, database, _mint_keys, _keyset) = setup(2).await;
        let (quote_id, matched_hash) = create_unpaid_quote(&database, 25, 1).await;
        let unmatched_hash = database::queries::mint_quotes::PaymentHash::new([0xab; 32]);

        let settled_batch = database::queries::NonEmptyBatch::<
            crate::mint::SettledInvoice,
            { crate::mint::SETTLED_BATCH_MAX },
        >::try_from_vec(vec![
            crate::mint::SettledInvoice {
                payment_hash: matched_hash,
                amount_paid_satoshis: non_negative(25),
                settle_index: database::types::PositiveBigint::try_from(3).unwrap(),
            },
            crate::mint::SettledInvoice {
                payment_hash: unmatched_hash,
                amount_paid_satoshis: non_negative(40),
                settle_index: database::types::PositiveBigint::try_from(4).unwrap(),
            },
        ])
        .unwrap();
        let outcome = crate::mint::paid_batch(&database, settled_batch, None).await.unwrap();
        assert_eq!((outcome.credited, outcome.unmatched, outcome.cursor.get()), (1, 1, 4));

        let crate::mint::FindQuoteOutcome::Found(found) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(found.amount_paid(), 25);
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&found),
            crate::mint::MintQuoteState::Paid
        );
        assert_eq!(read_cursor_index(test_database.url()).await, Some(4));
        assert_eq!(
            read_unmatched_rows(test_database.url()).await,
            vec![(unmatched_hash.as_bytes().to_vec(), 40, 4, true)]
        );
    }

    #[tokio::test]
    async fn crash_replay_of_unmatched_invoice_is_idempotent() {
        let (test_database, database, _mint_keys, _keyset) = setup(2).await;
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0xcd; 32]);
        let invoice = crate::mint::SettledInvoice {
            payment_hash,
            amount_paid_satoshis: non_negative(55),
            settle_index: database::types::PositiveBigint::try_from(9).unwrap(),
        };

        for _ in 0..2 {
            let settled_batch = database::queries::NonEmptyBatch::<
                crate::mint::SettledInvoice,
                { crate::mint::SETTLED_BATCH_MAX },
            >::try_from_vec(vec![invoice])
            .unwrap();
            let outcome = crate::mint::paid_batch(&database, settled_batch, None).await.unwrap();
            assert_eq!((outcome.credited, outcome.unmatched, outcome.cursor.get()), (0, 1, 9));
        }

        assert_eq!(read_cursor_index(test_database.url()).await, Some(9));
        assert_eq!(
            read_unmatched_rows(test_database.url()).await,
            vec![(payment_hash.as_bytes().to_vec(), 55, 9, true)]
        );
    }

    #[tokio::test]
    async fn rollback_leaves_lightning_cursor_and_unmatched_settled_invoices_unchanged() {
        let (test_database, database, _mint_keys, _keyset) = setup(2).await;
        let first_hash = database::queries::mint_quotes::PaymentHash::new([0x11; 32]);
        let second_hash = database::queries::mint_quotes::PaymentHash::new([0x22; 32]);
        let conflict_hash = database::queries::mint_quotes::PaymentHash::new([0x33; 32]);

        let initial_batch = database::queries::NonEmptyBatch::<
            crate::mint::SettledInvoice,
            { crate::mint::SETTLED_BATCH_MAX },
        >::try_from_vec(vec![crate::mint::SettledInvoice {
            payment_hash: first_hash,
            amount_paid_satoshis: non_negative(100),
            settle_index: database::types::PositiveBigint::try_from(10).unwrap(),
        }])
        .unwrap();
        let initial = crate::mint::paid_batch(&database, initial_batch, None).await.unwrap();
        assert_eq!((initial.credited, initial.unmatched, initial.cursor.get()), (0, 1, 10));

        let (quote_id, matched_hash) = create_unpaid_quote(&database, 20, 1).await;
        let failing_batch = database::queries::NonEmptyBatch::<
            crate::mint::SettledInvoice,
            { crate::mint::SETTLED_BATCH_MAX },
        >::try_from_vec(vec![
            crate::mint::SettledInvoice {
                payment_hash: matched_hash,
                amount_paid_satoshis: non_negative(20),
                settle_index: database::types::PositiveBigint::try_from(11).unwrap(),
            },
            crate::mint::SettledInvoice {
                payment_hash: second_hash,
                amount_paid_satoshis: non_negative(50),
                settle_index: database::types::PositiveBigint::try_from(12).unwrap(),
            },
            crate::mint::SettledInvoice {
                payment_hash: conflict_hash,
                amount_paid_satoshis: non_negative(60),
                settle_index: database::types::PositiveBigint::try_from(10).unwrap(),
            },
        ])
        .unwrap();
        let result = crate::mint::paid_batch(&database, failing_batch, None).await;
        assert!(result.is_err(), "conflicting settle_index must abort the transaction");

        let crate::mint::FindQuoteOutcome::Found(found) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(found.amount_paid(), 0);
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&found),
            crate::mint::MintQuoteState::Unpaid
        );
        assert_eq!(read_cursor_index(test_database.url()).await, Some(10));
        assert_eq!(
            read_unmatched_rows(test_database.url()).await,
            vec![(first_hash.as_bytes().to_vec(), 100, 10, true)]
        );
    }
}
