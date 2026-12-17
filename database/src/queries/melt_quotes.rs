use crate::Run as _;
use diesel::BoolExpressionMethods as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;
use sha2::Digest as _;

pub const PREIMAGE_BYTES: usize = 32;

pub const BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const PAGE_ROWS: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const CHANGE_OUTPUTS_MAX: u16 = 100;

pub const ACTIVE_PAYMENT_HASH_CONSTRAINT: &str = "melt_quotes_active_payment_hash";

pub const MILLISATOSHIS_PER_SATOSHI: i64 = 1_000;

const _: () = assert!(MILLISATOSHIS_PER_SATOSHI == 1_000);
const _: () = assert!(size_of::<sha2::digest::Output<sha2::Sha256>>() == PREIMAGE_BYTES);

#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::PaymentPreimage)]
pub struct PaymentPreimage([u8; PREIMAGE_BYTES]);

impl std::fmt::Debug for PaymentPreimage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PaymentPreimage(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPaymentPreimage;

impl std::fmt::Display for InvalidPaymentPreimage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not 64 lowercase hexadecimal characters")
    }
}

impl std::error::Error for InvalidPaymentPreimage {}

impl PaymentPreimage {
    #[must_use]
    pub const fn new(bytes: [u8; PREIMAGE_BYTES]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; PREIMAGE_BYTES] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        crate::queries::mint_quotes::encode_lower_hex(&self.0)
    }

    pub fn from_hex(text: &str) -> Result<Self, InvalidPaymentPreimage> {
        crate::queries::mint_quotes::decode_lower_hex_32(text)
            .map(Self)
            .ok_or(InvalidPaymentPreimage)
    }

    #[must_use]
    pub fn payment_hash(self) -> crate::queries::mint_quotes::PaymentHash {
        crate::queries::mint_quotes::PaymentHash::new(sha2::Sha256::digest(self.0).into())
    }

    #[must_use]
    pub fn matches(self, payment_hash: crate::queries::mint_quotes::PaymentHash) -> bool {
        self.payment_hash() == payment_hash
    }
}

crate::types::sql::delegate_to_sql!(
    PaymentPreimage as crate::schema::sql_types::PaymentPreimage => Binary,
    |value| value.0.as_slice(),
);

crate::types::sql::delegate_from_sql!(
    PaymentPreimage as crate::schema::sql_types::PaymentPreimage => Binary(Vec<u8>),
    |raw| {
        let array: [u8; PREIMAGE_BYTES] = raw.try_into().map_err(|raw: Vec<u8>| {
            format!("a preimage of {} bytes, where payment_preimage is {PREIMAGE_BYTES}", raw.len())
        })?;
        Ok(Self(array))
    },
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeltQuoteState {
    Unpaid,
    Pending {
        pending_at: time::OffsetDateTime,
        pay_message_id: crate::queries::outbox::MessageId,
    },
    Paid {
        pending_at: time::OffsetDateTime,
        paid_at: time::OffsetDateTime,
        fee_paid: u64,
        preimage: PaymentPreimage,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingMeltCursor {
    pub pending_at: time::OffsetDateTime,
    pub id: crate::types::PositiveBigint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeltRequest {
    Fixed(crate::queries::mint_quotes::FixedBolt11Invoice),
    Amountless {
        invoice: crate::queries::mint_quotes::AmountlessBolt11Invoice,
        amount_milli_satoshis: crate::types::PositiveBigint,
    },
}

impl MeltRequest {
    #[must_use]
    pub const fn as_invoice(&self) -> &crate::queries::mint_quotes::Bolt11Invoice {
        match self {
            Self::Fixed(invoice) => invoice.as_invoice(),
            Self::Amountless { invoice, .. } => invoice.as_invoice(),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.as_invoice().as_str()
    }

    #[must_use]
    pub const fn amountless_amount_milli_satoshis(&self) -> Option<crate::types::PositiveBigint> {
        match self {
            Self::Fixed(_) => None,
            Self::Amountless { amount_milli_satoshis, .. } => Some(*amount_milli_satoshis),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeltQuote {
    id: crate::types::MeltQuoteId,
    quote_digest: crate::queries::mint_quotes::QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: u64,
    fee_reserve: u64,
    request: MeltRequest,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    state: MeltQuoteState,
    state_version: u32,
    request_digest: Option<crate::queries::RequestDigest>,
}

impl MeltQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MeltQuoteId {
        self.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> crate::queries::mint_quotes::QuoteDigest {
        self.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.unit
    }

    #[must_use]
    pub const fn amount(&self) -> u64 {
        self.amount
    }

    #[must_use]
    pub const fn fee_reserve(&self) -> u64 {
        self.fee_reserve
    }

    #[must_use]
    pub fn request(&self) -> &str {
        self.request.as_str()
    }

    #[must_use]
    pub const fn payment_hash(&self) -> crate::queries::mint_quotes::PaymentHash {
        self.payment_hash
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.expires_at
    }

    #[must_use]
    pub const fn pending_at(&self) -> Option<time::OffsetDateTime> {
        match self.state {
            MeltQuoteState::Unpaid => None,
            MeltQuoteState::Pending { pending_at, .. }
            | MeltQuoteState::Paid { pending_at, .. } => Some(pending_at),
        }
    }

    #[must_use]
    pub const fn pay_message_id(&self) -> Option<crate::queries::outbox::MessageId> {
        match self.state {
            MeltQuoteState::Pending { pay_message_id, .. } => Some(pay_message_id),
            MeltQuoteState::Unpaid | MeltQuoteState::Paid { .. } => None,
        }
    }

    #[must_use]
    pub const fn paid_at(&self) -> Option<time::OffsetDateTime> {
        match self.state {
            MeltQuoteState::Paid { paid_at, .. } => Some(paid_at),
            MeltQuoteState::Unpaid | MeltQuoteState::Pending { .. } => None,
        }
    }

    #[must_use]
    pub const fn fee_paid(&self) -> Option<u64> {
        match self.state {
            MeltQuoteState::Paid { fee_paid, .. } => Some(fee_paid),
            MeltQuoteState::Unpaid | MeltQuoteState::Pending { .. } => None,
        }
    }

    #[must_use]
    pub const fn preimage(&self) -> Option<PaymentPreimage> {
        match self.state {
            MeltQuoteState::Paid { preimage, .. } => Some(preimage),
            MeltQuoteState::Unpaid | MeltQuoteState::Pending { .. } => None,
        }
    }

    #[must_use]
    pub const fn state_version(&self) -> u32 {
        self.state_version
    }

    #[must_use]
    pub const fn state(&self) -> MeltQuoteState {
        self.state
    }

    #[must_use]
    pub const fn request_digest(&self) -> Option<crate::queries::RequestDigest> {
        self.request_digest
    }

    #[must_use]
    pub const fn melt_request(&self) -> &MeltRequest {
        &self.request
    }

    #[must_use]
    pub const fn amountless_amount_milli_satoshis(&self) -> Option<crate::types::PositiveBigint> {
        self.request.amountless_amount_milli_satoshis()
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::melt_quotes, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::MeltQuoteId,
    quote_sha256: crate::queries::mint_quotes::QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: crate::types::PositiveBigint,
    fee_reserve: crate::types::NonNegativeBigint,
    request: crate::queries::mint_quotes::Bolt11Invoice,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    pending_at: Option<time::OffsetDateTime>,
    pay_message_id: Option<crate::types::PositiveBigint>,
    paid_at: Option<time::OffsetDateTime>,
    fee_paid: Option<crate::types::NonNegativeBigint>,
    preimage: Option<PaymentPreimage>,
    state_version: crate::types::NonNegativeInteger,
    request_digest: Option<crate::queries::RequestDigest>,
    amountless_amount_msat: Option<crate::types::PositiveBigint>,
}

impl Row {
    fn into_melt_quote(self) -> MeltQuote {
        let Self {
            id,
            quote_sha256,
            unit,
            amount,
            fee_reserve,
            request,
            payment_hash,
            created_at,
            expires_at,
            pending_at,
            pay_message_id,
            paid_at,
            fee_paid,
            preimage,
            state_version,
            request_digest,
            amountless_amount_msat,
        } = self;
        let amount_raw = *amount;
        let amount = u64::try_from(amount_raw)
            .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let fee_reserve = u64::try_from(*fee_reserve)
            .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
        let state_version = u32::try_from(*state_version)
            .unwrap_or_else(|_| unreachable!("non_negative_integer fits in u32"));
        let request = match (request.into_kind(), amountless_amount_msat) {
            (crate::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice), None) => {
                MeltRequest::Fixed(invoice)
            },
            (
                crate::queries::mint_quotes::Bolt11InvoiceKind::Amountless(invoice),
                Some(amount_milli_satoshis),
            ) => {
                match unit {
                    crate::queries::keysets::MintUnit::Sat => {
                        assert_eq!(
                            *amount_milli_satoshis % MILLISATOSHIS_PER_SATOSHI,
                            0,
                            "SQL enforces melt_quotes_amountless_sat_unit"
                        );
                        assert_eq!(
                            *amount_milli_satoshis / MILLISATOSHIS_PER_SATOSHI,
                            amount_raw,
                            "SQL enforces melt_quotes_amountless_sat_unit"
                        );
                    },
                }
                MeltRequest::Amountless { invoice, amount_milli_satoshis }
            },
            _ => unreachable!("SQL enforces melt_quotes_amountless_invoice"),
        };
        assert!(expires_at > created_at, "SQL enforces expires_at > created_at");
        let state = match (pending_at, pay_message_id, paid_at, fee_paid, preimage) {
            (None, None, None, None, None) => MeltQuoteState::Unpaid,
            (Some(pending_at), Some(pay_message_id), None, None, None) => {
                assert!(pending_at >= created_at, "SQL enforces pending_at >= created_at");
                MeltQuoteState::Pending {
                    pending_at,
                    pay_message_id: crate::queries::outbox::MessageId::new(pay_message_id),
                }
            },
            (Some(pending_at), None, Some(paid_at), Some(fee_paid), Some(preimage)) => {
                assert!(pending_at >= created_at, "SQL enforces pending_at >= created_at");
                assert!(paid_at >= pending_at, "SQL enforces paid_at >= pending_at");
                let fee_paid = u64::try_from(*fee_paid)
                    .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
                MeltQuoteState::Paid { pending_at, paid_at, fee_paid, preimage }
            },
            _ => unreachable!("SQL enforces melt_quotes state constraints"),
        };
        MeltQuote {
            id,
            quote_digest: quote_sha256,
            unit,
            amount,
            fee_reserve,
            request,
            payment_hash,
            created_at,
            expires_at,
            state,
            state_version,
            request_digest,
        }
    }
}

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    quote_digest: crate::queries::mint_quotes::QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: crate::types::PositiveBigint,
    fee_reserve: crate::types::NonNegativeBigint,
    request: &MeltRequest,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    expires_at: time::OffsetDateTime,
) -> Result<MeltQuote, crate::Error> {
    let now = connection.now();
    assert!(expires_at > now.get(), "melt quote expiry must be after created_at");
    if let MeltRequest::Amountless { amount_milli_satoshis, .. } = request {
        match unit {
            crate::queries::keysets::MintUnit::Sat => {
                assert_eq!(
                    **amount_milli_satoshis % MILLISATOSHIS_PER_SATOSHI,
                    0,
                    "amountless_amount_msat must be a whole satoshi"
                );
                assert_eq!(
                    **amount_milli_satoshis / MILLISATOSHIS_PER_SATOSHI,
                    *amount,
                    "amountless_amount_msat must match amount"
                );
            },
        }
    }
    let zero_version =
        crate::types::NonNegativeInteger::try_from(0).unwrap_or_else(|_| unreachable!());
    let row: Row = diesel::insert_into(crate::schema::melt_quotes::table)
        .values((
            crate::schema::melt_quotes::quote_sha256.eq(quote_digest),
            crate::schema::melt_quotes::unit.eq(unit),
            crate::schema::melt_quotes::amount.eq(amount),
            crate::schema::melt_quotes::fee_reserve.eq(fee_reserve),
            crate::schema::melt_quotes::request.eq(request.as_invoice()),
            crate::schema::melt_quotes::payment_hash.eq(payment_hash),
            crate::schema::melt_quotes::created_at.eq(now),
            crate::schema::melt_quotes::expires_at.eq(expires_at),
            crate::schema::melt_quotes::pending_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::pay_message_id.eq(None::<crate::types::PositiveBigint>),
            crate::schema::melt_quotes::paid_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::fee_paid.eq(None::<crate::types::NonNegativeBigint>),
            crate::schema::melt_quotes::preimage.eq(None::<PaymentPreimage>),
            crate::schema::melt_quotes::state_version.eq(zero_version),
            crate::schema::melt_quotes::amountless_amount_msat
                .eq(request.amountless_amount_milli_satoshis()),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    Ok(row.into_melt_quote())
}

pub async fn find_by_digest(
    connection: &mut crate::ReadConnection<'_>,
    quote_digest: crate::queries::mint_quotes::QuoteDigest,
) -> Result<Option<MeltQuote>, crate::Error> {
    let row: Option<Row> = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::quote_sha256.eq(quote_digest))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

pub async fn find_by_digest_for_update(
    connection: &mut crate::WriteConnection<'_>,
    quote_digest: crate::queries::mint_quotes::QuoteDigest,
) -> Result<Option<MeltQuote>, crate::Error> {
    let row: Option<Row> = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::quote_sha256.eq(quote_digest))
        .for_update()
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

pub async fn find_by_id_for_update(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::MeltQuoteId,
) -> Result<Option<MeltQuote>, crate::Error> {
    let row: Option<Row> = crate::schema::melt_quotes::table
        .find(id)
        .for_update()
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

pub async fn find_by_digests(
    connection: &mut crate::ReadConnection<'_>,
    quote_digests: &[crate::queries::mint_quotes::QuoteDigest],
) -> Result<Vec<MeltQuote>, crate::Error> {
    assert!(
        quote_digests.len() <= usize::from(BATCH_MAX.get()),
        "quote_digests length {} exceeded BATCH_MAX",
        quote_digests.len()
    );
    if quote_digests.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::quote_sha256.eq_any(quote_digests))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_melt_quote).collect())
}

pub async fn find_active_by_payment_hash(
    connection: &mut crate::ReadConnection<'_>,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
) -> Result<Option<MeltQuote>, crate::Error> {
    let row: Option<Row> = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::payment_hash.eq(payment_hash))
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

fn stored_state_version(version: u32) -> crate::types::NonNegativeInteger {
    i32::try_from(version)
        .ok()
        .and_then(|value| crate::types::NonNegativeInteger::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("state_version fits in non_negative_integer"))
}

fn next_state_version(current: u32) -> crate::types::NonNegativeInteger {
    let next = current
        .checked_add(1)
        .unwrap_or_else(|| unreachable!("state_version fits in non_negative_integer"));
    stored_state_version(next)
}

pub async fn mark_pending(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
    pay_message_id: crate::queries::outbox::MessageId,
    request_digest: Option<crate::queries::RequestDigest>,
) -> Result<Option<MeltQuote>, crate::Error> {
    assert!(
        matches!(quote.state(), MeltQuoteState::Unpaid),
        "mark_pending requires an unpaid quote"
    );
    let now = connection.now().get();
    let pending_at = now.max(quote.created_at());
    let current_version = stored_state_version(quote.state_version());
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::pending_at.is_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .filter(crate::schema::melt_quotes::state_version.eq(current_version));
    let row: Option<Row> = diesel::update(target)
        .set((
            crate::schema::melt_quotes::pending_at.eq(Some(pending_at)),
            crate::schema::melt_quotes::pay_message_id
                .eq(Some(pay_message_id.as_positive_bigint())),
            crate::schema::melt_quotes::state_version.eq(next_version),
            crate::schema::melt_quotes::request_digest.eq(request_digest),
        ))
        .returning(Row::as_select())
        .get_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

pub async fn mark_paid(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
    fee_paid: crate::types::NonNegativeBigint,
    preimage: PaymentPreimage,
) -> Result<Option<MeltQuote>, crate::Error> {
    let MeltQuoteState::Pending { pending_at, .. } = quote.state() else {
        unreachable!("mark_paid requires a pending quote");
    };
    let now = connection.now().get();
    let paid_at = now.max(pending_at);
    let current_version = stored_state_version(quote.state_version());
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .filter(crate::schema::melt_quotes::state_version.eq(current_version));
    let row: Option<Row> = diesel::update(target)
        .set((
            crate::schema::melt_quotes::pay_message_id.eq(None::<crate::types::PositiveBigint>),
            crate::schema::melt_quotes::paid_at.eq(Some(paid_at)),
            crate::schema::melt_quotes::fee_paid.eq(Some(fee_paid)),
            crate::schema::melt_quotes::preimage.eq(Some(preimage)),
            crate::schema::melt_quotes::state_version.eq(next_version),
        ))
        .returning(Row::as_select())
        .get_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

pub async fn clear_pending(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
) -> Result<Option<MeltQuote>, crate::Error> {
    assert!(
        matches!(quote.state(), MeltQuoteState::Pending { .. }),
        "clear_pending requires a pending quote"
    );
    let current_version = stored_state_version(quote.state_version());
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .filter(crate::schema::melt_quotes::state_version.eq(current_version));
    let row: Option<Row> = diesel::update(target)
        .set((
            crate::schema::melt_quotes::pending_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::pay_message_id.eq(None::<crate::types::PositiveBigint>),
            crate::schema::melt_quotes::state_version.eq(next_version),
            crate::schema::melt_quotes::request_digest.eq(None::<crate::queries::RequestDigest>),
        ))
        .returning(Row::as_select())
        .get_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_melt_quote))
}

pub async fn list_pending_older_than(
    connection: &mut crate::ReadConnection<'_>,
    before: time::OffsetDateTime,
    limit: std::num::NonZeroU16,
) -> Result<Vec<MeltQuote>, crate::Error> {
    assert!(limit.get() <= BATCH_MAX.get(), "limit exceeds BATCH_MAX");
    let rows: Vec<Row> = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .filter(crate::schema::melt_quotes::pending_at.le(before))
        .order((crate::schema::melt_quotes::pending_at.asc(), crate::schema::melt_quotes::id.asc()))
        .limit(i64::from(limit.get()))
        .select(Row::as_select())
        .load_at_most(connection, limit.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_melt_quote).collect())
}

pub async fn list_pending_page(
    connection: &mut crate::ReadConnection<'_>,
    after: Option<PendingMeltCursor>,
) -> Result<crate::Page<MeltQuote>, crate::Error> {
    let mut query = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .order((crate::schema::melt_quotes::pending_at.asc(), crate::schema::melt_quotes::id.asc()))
        .select(Row::as_select())
        .into_boxed();
    if let Some(cursor) = after {
        query = query.filter(
            crate::schema::melt_quotes::pending_at.gt(cursor.pending_at).or(
                crate::schema::melt_quotes::pending_at
                    .eq(cursor.pending_at)
                    .and(crate::schema::melt_quotes::id.gt(*cursor.id)),
            ),
        );
    }
    let page: crate::Page<Row> = query.load_page(connection, PAGE_ROWS).await?;
    Ok(page.map(Row::into_melt_quote))
}

pub async fn delete_unpaid_expired_before(
    connection: &mut crate::WriteConnection<'_>,
    before: time::OffsetDateTime,
    batch: std::num::NonZeroU16,
) -> Result<usize, crate::Error> {
    let expired_quotes = diesel::alias!(crate::schema::melt_quotes as expired_melt_quotes);
    let expires_at = expired_quotes.field(crate::schema::melt_quotes::expires_at);
    let oldest = expired_quotes
        .select(expired_quotes.field(crate::schema::melt_quotes::id))
        .filter(expired_quotes.field(crate::schema::melt_quotes::pending_at).is_null())
        .filter(expires_at.le(before))
        .order((expires_at, expired_quotes.field(crate::schema::melt_quotes::id)))
        .limit(i64::from(batch.get()));
    let targets = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::id.eq_any(oldest))
        .filter(crate::schema::melt_quotes::pending_at.is_null())
        .filter(crate::schema::melt_quotes::expires_at.le(before));
    diesel::delete(targets).execute_at_most(connection, usize::from(batch.get())).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredChangeOutput {
    slot: u16,
    blinded_message: cashu::Point,
    keyset_row_id: crate::types::KeysetRowId,
}

impl StoredChangeOutput {
    #[must_use]
    pub const fn slot(&self) -> u16 {
        self.slot
    }

    #[must_use]
    pub const fn blinded_message(&self) -> cashu::Point {
        self.blinded_message
    }

    #[must_use]
    pub const fn keyset_row_id(&self) -> crate::types::KeysetRowId {
        self.keyset_row_id
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NewChangeOutput {
    pub slot: u16,
    pub blinded_message: cashu::Point,
    pub keyset_row_id: crate::types::KeysetRowId,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::melt_change_outputs, check_for_backend(diesel::pg::Pg))]
struct ChangeOutputRow {
    slot: crate::types::PositiveSmallint,
    blinded_message: crate::queries::cashu_types::StoredPoint,
    keyset_id: crate::types::KeysetRowId,
}

impl ChangeOutputRow {
    fn into_stored(self) -> StoredChangeOutput {
        let slot = u16::try_from(*self.slot)
            .unwrap_or_else(|_| unreachable!("positive_smallint fits in u16"));
        assert!(slot <= CHANGE_OUTPUTS_MAX, "SQL enforces slot <= 100");
        StoredChangeOutput {
            slot,
            blinded_message: self.blinded_message.0,
            keyset_row_id: self.keyset_id,
        }
    }
}

#[cfg(feature = "testing")]
pub async fn find_change_outputs_by_blinded_messages(
    connection: &mut crate::ReadConnection<'_>,
    blinded_messages: &[cashu::Point],
) -> Result<Vec<StoredChangeOutput>, crate::Error> {
    assert!(
        blinded_messages.len() <= usize::from(CHANGE_OUTPUTS_MAX),
        "blinded_messages length {} exceeded CHANGE_OUTPUTS_MAX",
        blinded_messages.len()
    );
    if blinded_messages.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<crate::queries::cashu_types::StoredPoint> =
        blinded_messages.iter().copied().map(crate::queries::cashu_types::StoredPoint).collect();
    let rows: Vec<ChangeOutputRow> = crate::schema::melt_change_outputs::table
        .filter(crate::schema::melt_change_outputs::blinded_message.eq_any(stored))
        .select(ChangeOutputRow::as_select())
        .load_at_most(connection, CHANGE_OUTPUTS_MAX)
        .await?;
    Ok(rows.into_iter().map(ChangeOutputRow::into_stored).collect())
}

pub async fn find_change_outputs_by_melt_quote(
    connection: &mut crate::ReadConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
) -> Result<Vec<StoredChangeOutput>, crate::Error> {
    let rows: Vec<ChangeOutputRow> = crate::schema::melt_change_outputs::table
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq(melt_quote_id))
        .order(crate::schema::melt_change_outputs::slot.asc())
        .select(ChangeOutputRow::as_select())
        .load_at_most(connection, CHANGE_OUTPUTS_MAX)
        .await?;
    Ok(rows.into_iter().map(ChangeOutputRow::into_stored).collect())
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::melt_change_outputs, check_for_backend(diesel::pg::Pg))]
struct DeletedChangeBlindedMessage {
    blinded_message: crate::queries::cashu_types::StoredPoint,
}

pub async fn insert_change_outputs(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
    outputs: &[NewChangeOutput],
) -> Result<(), crate::Error> {
    assert!(!outputs.is_empty(), "insert_change_outputs requires at least one output");
    assert!(
        outputs.len() <= usize::from(CHANGE_OUTPUTS_MAX),
        "outputs length {} exceeded CHANGE_OUTPUTS_MAX",
        outputs.len()
    );
    let expected = outputs.len();
    let mut reserved: Vec<cashu::Point> =
        outputs.iter().map(|output| output.blinded_message).collect();
    reserved.sort_unstable_by_key(cashu::Point::to_compressed_bytes);
    let reserved_rows: Vec<_> = reserved
        .into_iter()
        .map(|blinded_message| {
            crate::schema::blinded_messages::blinded_message
                .eq(crate::queries::cashu_types::StoredPoint(blinded_message))
        })
        .collect();
    diesel::insert_into(crate::schema::blinded_messages::table)
        .values(reserved_rows)
        .execute_exact(connection, expected)
        .await?;
    let rows: Vec<_> = outputs
        .iter()
        .map(|output| {
            assert!(output.slot >= 1 && output.slot <= CHANGE_OUTPUTS_MAX);
            let slot = crate::types::PositiveSmallint::try_from(
                i16::try_from(output.slot).unwrap_or_else(|_| unreachable!("slot <= 100")),
            )
            .unwrap_or_else(|_| unreachable!("slot >= 1"));
            (
                crate::schema::melt_change_outputs::melt_quote_id.eq(melt_quote_id),
                crate::schema::melt_change_outputs::slot.eq(slot),
                crate::schema::melt_change_outputs::blinded_message
                    .eq(crate::queries::cashu_types::StoredPoint(output.blinded_message)),
                crate::schema::melt_change_outputs::keyset_id.eq(output.keyset_row_id),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::melt_change_outputs::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}

pub async fn delete_change_outputs(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
) -> Result<usize, crate::Error> {
    let target = crate::schema::melt_change_outputs::table
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq(melt_quote_id));
    let removed: Vec<DeletedChangeBlindedMessage> = diesel::delete(target)
        .returning(DeletedChangeBlindedMessage::as_select())
        .get_at_most(connection, CHANGE_OUTPUTS_MAX)
        .await?;
    let removed_count = removed.len();
    if !removed.is_empty() {
        let messages: Vec<crate::queries::cashu_types::StoredPoint> =
            removed.into_iter().map(|row| row.blinded_message).collect();
        let reserved = crate::schema::blinded_messages::table
            .filter(crate::schema::blinded_messages::blinded_message.eq_any(messages));
        diesel::delete(reserved).execute_exact(connection, removed_count).await?;
    }
    Ok(removed_count)
}

pub async fn delete_change_outputs_after_slot(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
    keep_slots: u16,
) -> Result<usize, crate::Error> {
    assert!(keep_slots <= CHANGE_OUTPUTS_MAX, "keep_slots {keep_slots} exceeds CHANGE_OUTPUTS_MAX");
    if keep_slots == 0 {
        return delete_change_outputs(connection, melt_quote_id).await;
    }
    let keep = crate::types::PositiveSmallint::try_from(
        i16::try_from(keep_slots).unwrap_or_else(|_| unreachable!("keep_slots <= 100")),
    )
    .unwrap_or_else(|_| unreachable!("keep_slots >= 1"));
    let target = crate::schema::melt_change_outputs::table
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq(melt_quote_id))
        .filter(crate::schema::melt_change_outputs::slot.gt(keep));
    let removed: Vec<DeletedChangeBlindedMessage> = diesel::delete(target)
        .returning(DeletedChangeBlindedMessage::as_select())
        .get_at_most(connection, CHANGE_OUTPUTS_MAX)
        .await?;
    let removed_count = removed.len();
    if !removed.is_empty() {
        let messages: Vec<crate::queries::cashu_types::StoredPoint> =
            removed.into_iter().map(|row| row.blinded_message).collect();
        let reserved = crate::schema::blinded_messages::table
            .filter(crate::schema::blinded_messages::blinded_message.eq_any(messages));
        diesel::delete(reserved).execute_exact(connection, removed_count).await?;
    }
    Ok(removed_count)
}

mod solvency_sql {
    #[diesel::expression::functions::declare_sql_function]
    extern "SQL" {
        fn pending_melt_amount_satoshis() -> diesel::sql_types::BigInt;

        fn pending_melt_fee_reserve_satoshis() -> diesel::sql_types::BigInt;
    }
}

pub async fn pending_melt_amount_satoshis(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<u64, crate::Error> {
    let total: i64 =
        diesel::select(solvency_sql::pending_melt_amount_satoshis()).load_one(connection).await?;
    Ok(u64::try_from(total)
        .unwrap_or_else(|_| unreachable!("SUM of positive_bigint is non-negative")))
}

pub async fn pending_melt_fee_reserve_satoshis(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<u64, crate::Error> {
    let total: i64 = diesel::select(solvency_sql::pending_melt_fee_reserve_satoshis())
        .load_one(connection)
        .await?;
    Ok(u64::try_from(total)
        .unwrap_or_else(|_| unreachable!("SUM of non_negative_bigint is non-negative")))
}
