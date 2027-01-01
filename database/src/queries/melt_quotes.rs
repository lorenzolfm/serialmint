use crate::Run as _;
use diesel::BoolExpressionMethods as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::expression_methods::NullableExpressionMethods as _;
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

crate::types::sql::sql_digest_32!(
    PaymentPreimage as crate::schema::sql_types::PaymentPreimage,
    label: "preimage",
    sql_name: "payment_preimage",
    debug: redacted,
    accessors: bytes,
    hex: InvalidPaymentPreimage,
);

impl PaymentPreimage {
    #[must_use]
    pub fn payment_hash(self) -> crate::queries::mint_quotes::PaymentHash {
        crate::queries::mint_quotes::PaymentHash::new(sha2::Sha256::digest(self.0).into())
    }

    #[must_use]
    pub fn matches(self, payment_hash: crate::queries::mint_quotes::PaymentHash) -> bool {
        self.payment_hash() == payment_hash
    }
}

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
    Mpp {
        invoice: crate::queries::mint_quotes::FixedBolt11Invoice,
        amount_milli_satoshis: crate::types::PositiveBigint,
    },
    Amountless {
        invoice: crate::queries::mint_quotes::AmountlessBolt11Invoice,
        amount_milli_satoshis: crate::types::PositiveBigint,
    },
}

impl MeltRequest {
    #[must_use]
    pub const fn as_invoice(&self) -> &crate::queries::mint_quotes::Bolt11Invoice {
        match self {
            Self::Fixed(invoice) | Self::Mpp { invoice, .. } => invoice.as_invoice(),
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
            Self::Fixed(_) | Self::Mpp { .. } => None,
            Self::Amountless { amount_milli_satoshis, .. } => Some(*amount_milli_satoshis),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MeltQuoteCore {
    id: crate::types::MeltQuoteId,
    quote_digest: crate::queries::mint_quotes::QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: std::num::NonZeroU64,
    fee_reserve: u64,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    state_version: u32,
}

impl MeltQuoteCore {
    fn decode_pending(
        &self,
        pending_at: time::OffsetDateTime,
        pay_message_id: crate::types::PositiveBigint,
    ) -> (time::OffsetDateTime, crate::queries::outbox::MessageId) {
        assert!(pending_at >= self.created_at, "SQL enforces pending_at >= created_at");
        (pending_at, crate::queries::outbox::MessageId::new(pay_message_id))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeltQuote {
    core: MeltQuoteCore,
    request: MeltRequest,
    invoice_expires_at: Option<time::OffsetDateTime>,
    state: MeltQuoteState,
    payment_unavailable: bool,
    request_digest: Option<crate::queries::RequestDigest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpaidCause {
    Failed,
    PaymentUnavailable,
}

impl MeltQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MeltQuoteId {
        self.core.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> crate::queries::mint_quotes::QuoteDigest {
        self.core.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core.unit
    }

    #[must_use]
    pub const fn amount(&self) -> u64 {
        self.core.amount.get()
    }

    #[must_use]
    pub const fn fee_reserve(&self) -> u64 {
        self.core.fee_reserve
    }

    #[must_use]
    pub fn request(&self) -> &str {
        self.request.as_str()
    }

    #[must_use]
    pub const fn payment_hash(&self) -> crate::queries::mint_quotes::PaymentHash {
        self.core.payment_hash
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core.expires_at
    }

    #[must_use]
    pub const fn invoice_expires_at(&self) -> Option<time::OffsetDateTime> {
        self.invoice_expires_at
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
        self.core.state_version
    }

    #[must_use]
    pub const fn state(&self) -> MeltQuoteState {
        self.state
    }

    #[must_use]
    pub const fn payment_unavailable(&self) -> bool {
        self.payment_unavailable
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
struct CoreRow {
    id: crate::types::MeltQuoteId,
    quote_sha256: crate::queries::mint_quotes::QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: crate::types::PositiveBigint,
    fee_reserve: crate::types::NonNegativeBigint,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    state_version: crate::types::NonNegativeInteger,
}

impl CoreRow {
    fn into_core(self) -> MeltQuoteCore {
        let Self {
            id,
            quote_sha256,
            unit,
            amount,
            fee_reserve,
            payment_hash,
            created_at,
            expires_at,
            state_version,
        } = self;
        assert!(*id > 0, "SQL identity id is positive");
        let amount_raw =
            u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let amount = std::num::NonZeroU64::new(amount_raw)
            .unwrap_or_else(|| unreachable!("positive_bigint is positive"));
        let fee_reserve = u64::try_from(*fee_reserve)
            .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
        let state_version = u32::try_from(*state_version)
            .unwrap_or_else(|_| unreachable!("non_negative_integer fits in u32"));
        assert!(created_at >= time::OffsetDateTime::UNIX_EPOCH, "SQL enforces created_at >= epoch");
        assert!(expires_at > created_at, "SQL enforces expires_at > created_at");
        MeltQuoteCore {
            id,
            quote_digest: quote_sha256,
            unit,
            amount,
            fee_reserve,
            payment_hash,
            created_at,
            expires_at,
            state_version,
        }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::melt_quotes, check_for_backend(diesel::pg::Pg))]
struct Row {
    #[diesel(embed)]
    core: CoreRow,
    request: Option<crate::queries::mint_quotes::Bolt11Invoice>,
    mpp_request: Option<crate::queries::mint_quotes::Bolt11Invoice>,
    pending_at: Option<time::OffsetDateTime>,
    pay_message_id: Option<crate::types::PositiveBigint>,
    paid_at: Option<time::OffsetDateTime>,
    fee_paid: Option<crate::types::NonNegativeBigint>,
    preimage: Option<PaymentPreimage>,
    request_digest: Option<crate::queries::RequestDigest>,
    mpp_amount_msat: Option<crate::types::PositiveBigint>,
    amountless_amount_msat: Option<crate::types::PositiveBigint>,
    invoice_expires_at: Option<time::OffsetDateTime>,
    payment_unavailable_version: Option<crate::types::NonNegativeInteger>,
}

impl Row {
    fn into_melt_quote(self) -> MeltQuote {
        let Self {
            core,
            request,
            mpp_request,
            pending_at,
            pay_message_id,
            paid_at,
            fee_paid,
            preimage,
            request_digest,
            mpp_amount_msat,
            amountless_amount_msat,
            invoice_expires_at,
            payment_unavailable_version,
        } = self;
        let core = core.into_core();
        let request = request
            .or(mpp_request)
            .unwrap_or_else(|| unreachable!("SQL enforces melt_quotes_mpp_amount"));
        let request = match (request.into_kind(), amountless_amount_msat, mpp_amount_msat) {
            (
                crate::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice),
                None,
                Some(amount_milli_satoshis),
            ) => {
                let share = amount_milli_satoshis.unsigned_abs();
                assert_eq!(
                    share.div_ceil(MILLISATOSHIS_PER_SATOSHI.unsigned_abs()),
                    core.amount.get()
                );
                MeltRequest::Mpp { invoice, amount_milli_satoshis }
            },
            (crate::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice), None, None) => {
                MeltRequest::Fixed(invoice)
            },
            (
                crate::queries::mint_quotes::Bolt11InvoiceKind::Amountless(invoice),
                Some(amount_milli_satoshis),
                None,
            ) => {
                match core.unit {
                    crate::queries::keysets::MintUnit::Sat => {
                        assert_eq!(
                            *amount_milli_satoshis % MILLISATOSHIS_PER_SATOSHI,
                            0,
                            "SQL enforces melt_quotes_amountless_sat_unit"
                        );
                        let satoshis =
                            u64::try_from(*amount_milli_satoshis / MILLISATOSHIS_PER_SATOSHI)
                                .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
                        assert_eq!(
                            satoshis,
                            core.amount.get(),
                            "SQL enforces melt_quotes_amountless_sat_unit"
                        );
                    },
                }
                MeltRequest::Amountless { invoice, amount_milli_satoshis }
            },
            _ => unreachable!("SQL enforces melt_quotes_amountless_invoice"),
        };
        if let Some(invoice_expires_at) = invoice_expires_at {
            assert!(
                invoice_expires_at >= core.expires_at,
                "SQL enforces invoice_expires_at >= expires_at"
            );
        }
        let state = match (pending_at, pay_message_id, paid_at, fee_paid, preimage) {
            (None, None, None, None, None) => MeltQuoteState::Unpaid,
            (Some(pending_at), Some(pay_message_id), None, None, None) => {
                let (pending_at, pay_message_id) = core.decode_pending(pending_at, pay_message_id);
                MeltQuoteState::Pending { pending_at, pay_message_id }
            },
            (Some(pending_at), None, Some(paid_at), Some(fee_paid), Some(preimage)) => {
                assert!(pending_at >= core.created_at, "SQL enforces pending_at >= created_at");
                assert!(paid_at >= pending_at, "SQL enforces paid_at >= pending_at");
                let fee_paid = u64::try_from(*fee_paid)
                    .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
                MeltQuoteState::Paid { pending_at, paid_at, fee_paid, preimage }
            },
            _ => unreachable!("SQL enforces melt_quotes state constraints"),
        };
        let payment_unavailable = payment_unavailable_version.is_some_and(|version| {
            let version = u32::try_from(*version)
                .unwrap_or_else(|_| unreachable!("non_negative_integer fits in u32"));
            assert!(version > 0, "SQL enforces payment_unavailable_version > 0");
            assert!(
                version <= core.state_version,
                "SQL enforces payment_unavailable_version <= state_version"
            );
            version == core.state_version
        });
        MeltQuote { core, request, invoice_expires_at, state, payment_unavailable, request_digest }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingMeltQuote {
    core: MeltQuoteCore,
    pending_at: time::OffsetDateTime,
    pay_message_id: crate::queries::outbox::MessageId,
}

impl PendingMeltQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MeltQuoteId {
        self.core.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> crate::queries::mint_quotes::QuoteDigest {
        self.core.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core.unit
    }

    #[must_use]
    pub const fn amount(&self) -> u64 {
        self.core.amount.get()
    }

    #[must_use]
    pub const fn fee_reserve(&self) -> u64 {
        self.core.fee_reserve
    }

    #[must_use]
    pub const fn payment_hash(&self) -> crate::queries::mint_quotes::PaymentHash {
        self.core.payment_hash
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core.expires_at
    }

    #[must_use]
    pub const fn pending_at(&self) -> time::OffsetDateTime {
        self.pending_at
    }

    #[must_use]
    pub const fn pay_message_id(&self) -> crate::queries::outbox::MessageId {
        self.pay_message_id
    }

    #[must_use]
    pub const fn state_version(&self) -> u32 {
        self.core.state_version
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::melt_quotes, check_for_backend(diesel::pg::Pg))]
struct PendingRow {
    #[diesel(embed)]
    core: CoreRow,
    #[diesel(
        select_expression = crate::schema::melt_quotes::pending_at.assume_not_null(),
        select_expression_type =
            diesel::dsl::AssumeNotNull<crate::schema::melt_quotes::pending_at>,
    )]
    pending_at: time::OffsetDateTime,
    #[diesel(
        select_expression = crate::schema::melt_quotes::pay_message_id.assume_not_null(),
        select_expression_type =
            diesel::dsl::AssumeNotNull<crate::schema::melt_quotes::pay_message_id>,
    )]
    pay_message_id: crate::types::PositiveBigint,
}

impl PendingRow {
    fn into_pending_melt_quote(self) -> PendingMeltQuote {
        let Self { core, pending_at, pay_message_id } = self;
        let core = core.into_core();
        let (pending_at, pay_message_id) = core.decode_pending(pending_at, pay_message_id);
        PendingMeltQuote { core, pending_at, pay_message_id }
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
    invoice_expires_at: time::OffsetDateTime,
) -> Result<MeltQuote, crate::Error> {
    let now = connection.now();
    assert!(expires_at > now.get(), "melt quote expiry must be after created_at");
    assert!(
        invoice_expires_at >= expires_at,
        "melt invoice expiry must not precede melt quote expiry"
    );
    let (regular, mpp, mpp_amount_msat) = match request {
        MeltRequest::Mpp { amount_milli_satoshis, .. } => {
            let share = amount_milli_satoshis.unsigned_abs();
            assert_eq!(
                share.div_ceil(MILLISATOSHIS_PER_SATOSHI.unsigned_abs()),
                amount.unsigned_abs()
            );
            (None, Some(request.as_invoice()), Some(*amount_milli_satoshis))
        },
        MeltRequest::Fixed(_) | MeltRequest::Amountless { .. } => {
            (Some(request.as_invoice()), None, None)
        },
    };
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
            crate::schema::melt_quotes::request.eq(regular),
            crate::schema::melt_quotes::mpp_request.eq(mpp),
            crate::schema::melt_quotes::payment_hash.eq(payment_hash),
            crate::schema::melt_quotes::created_at.eq(now),
            crate::schema::melt_quotes::expires_at.eq(expires_at),
            crate::schema::melt_quotes::pending_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::pay_message_id.eq(None::<crate::types::PositiveBigint>),
            crate::schema::melt_quotes::paid_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::fee_paid.eq(None::<crate::types::NonNegativeBigint>),
            crate::schema::melt_quotes::preimage.eq(None::<PaymentPreimage>),
            crate::schema::melt_quotes::state_version.eq(zero_version),
            crate::schema::melt_quotes::mpp_amount_msat.eq(mpp_amount_msat),
            crate::schema::melt_quotes::amountless_amount_msat
                .eq(request.amountless_amount_milli_satoshis()),
            crate::schema::melt_quotes::invoice_expires_at.eq(Some(invoice_expires_at)),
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

enum Transition {
    Pending {
        pending_at: time::OffsetDateTime,
        pay_message_id: crate::queries::outbox::MessageId,
        request_digest: Option<crate::queries::RequestDigest>,
    },
    Paid {
        paid_at: time::OffsetDateTime,
        fee_paid: crate::types::NonNegativeBigint,
        preimage: PaymentPreimage,
    },
    Unpaid {
        cause: UnpaidCause,
    },
}

async fn transition_quote(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
    transition: Transition,
) -> Result<Option<MeltQuote>, crate::Error> {
    let current_version = stored_state_version(quote.state_version());
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .filter(crate::schema::melt_quotes::state_version.eq(current_version));
    let row: Option<Row> = match transition {
        Transition::Pending { pending_at, pay_message_id, request_digest } => {
            diesel::update(target.filter(crate::schema::melt_quotes::pending_at.is_null()))
                .set((
                    crate::schema::melt_quotes::pending_at.eq(Some(pending_at)),
                    crate::schema::melt_quotes::pay_message_id
                        .eq(Some(pay_message_id.as_positive_bigint())),
                    crate::schema::melt_quotes::state_version.eq(next_version),
                    crate::schema::melt_quotes::request_digest.eq(request_digest),
                ))
                .returning(Row::as_select())
                .get_at_most_one(connection)
                .await?
        },
        Transition::Paid { paid_at, fee_paid, preimage } => {
            diesel::update(target.filter(crate::schema::melt_quotes::pending_at.is_not_null()))
                .set((
                    crate::schema::melt_quotes::pay_message_id
                        .eq(None::<crate::types::PositiveBigint>),
                    crate::schema::melt_quotes::paid_at.eq(Some(paid_at)),
                    crate::schema::melt_quotes::fee_paid.eq(Some(fee_paid)),
                    crate::schema::melt_quotes::preimage.eq(Some(preimage)),
                    crate::schema::melt_quotes::state_version.eq(next_version),
                ))
                .returning(Row::as_select())
                .get_at_most_one(connection)
                .await?
        },
        Transition::Unpaid { cause } => {
            diesel::update(target.filter(crate::schema::melt_quotes::pending_at.is_not_null()))
                .set((
                    crate::schema::melt_quotes::pending_at.eq(None::<time::OffsetDateTime>),
                    crate::schema::melt_quotes::pay_message_id
                        .eq(None::<crate::types::PositiveBigint>),
                    crate::schema::melt_quotes::state_version.eq(next_version),
                    crate::schema::melt_quotes::request_digest
                        .eq(None::<crate::queries::RequestDigest>),
                    crate::schema::melt_quotes::payment_unavailable_version.eq(match cause {
                        UnpaidCause::Failed => None,
                        UnpaidCause::PaymentUnavailable => Some(next_version),
                    }),
                ))
                .returning(Row::as_select())
                .get_at_most_one(connection)
                .await?
        },
    };
    Ok(row.map(Row::into_melt_quote))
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
    let transition = Transition::Pending { pending_at, pay_message_id, request_digest };
    transition_quote(connection, quote, transition).await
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
    transition_quote(connection, quote, Transition::Paid { paid_at, fee_paid, preimage }).await
}

pub async fn clear_pending(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
    cause: UnpaidCause,
) -> Result<Option<MeltQuote>, crate::Error> {
    assert!(
        matches!(quote.state(), MeltQuoteState::Pending { .. }),
        "clear_pending requires a pending quote"
    );
    transition_quote(connection, quote, Transition::Unpaid { cause }).await
}

type PendingQuery = crate::schema::melt_quotes::BoxedQuery<
    'static,
    diesel::pg::Pg,
    diesel::dsl::SqlTypeOf<diesel::dsl::AsSelect<PendingRow, diesel::pg::Pg>>,
>;

fn pending_query(after: Option<PendingMeltCursor>) -> PendingQuery {
    let query = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .order((crate::schema::melt_quotes::pending_at.asc(), crate::schema::melt_quotes::id.asc()))
        .select(PendingRow::as_select())
        .into_boxed();
    let Some(cursor) = after else {
        return query;
    };
    query.filter(
        crate::schema::melt_quotes::pending_at.gt(cursor.pending_at).or(
            crate::schema::melt_quotes::pending_at
                .eq(cursor.pending_at)
                .and(crate::schema::melt_quotes::id.gt(*cursor.id)),
        ),
    )
}

fn pending_older_than_query(
    before: time::OffsetDateTime,
    after: Option<PendingMeltCursor>,
) -> PendingQuery {
    pending_query(after).filter(crate::schema::melt_quotes::pending_at.le(before))
}

pub async fn list_pending_older_than(
    connection: &mut crate::ReadConnection<'_>,
    before: time::OffsetDateTime,
    after: Option<PendingMeltCursor>,
    limit: std::num::NonZeroU16,
) -> Result<crate::Page<PendingMeltQuote>, crate::Error> {
    assert!(limit.get() <= BATCH_MAX.get(), "limit exceeds BATCH_MAX");
    let query = pending_older_than_query(before, after);
    let page: crate::Page<PendingRow> = query.load_page(connection, limit).await?;
    Ok(page.map(PendingRow::into_pending_melt_quote))
}

pub async fn list_pending_page(
    connection: &mut crate::ReadConnection<'_>,
    after: Option<PendingMeltCursor>,
) -> Result<crate::Page<PendingMeltQuote>, crate::Error> {
    let query = pending_query(after);
    let page: crate::Page<PendingRow> = query.load_page(connection, PAGE_ROWS).await?;
    Ok(page.map(PendingRow::into_pending_melt_quote))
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

pub async fn has_pending_by_pay_message_id(
    connection: &mut crate::ReadConnection<'_>,
    pay_message_id: crate::queries::outbox::MessageId,
) -> Result<bool, crate::Error> {
    let found: Option<crate::types::MeltQuoteId> = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::pay_message_id.eq(pay_message_id.as_positive_bigint()))
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .select(crate::schema::melt_quotes::id)
        .load_at_most_one(connection)
        .await?;
    Ok(found.is_some())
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
    crate::queries::blind_signatures::reserve_blinded_messages(
        connection,
        outputs.iter().map(|output| output.blinded_message),
    )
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
    delete_change_outputs_after_slot(connection, melt_quote_id, 0).await
}

pub async fn delete_change_outputs_after_slot(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
    keep_slots: u16,
) -> Result<usize, crate::Error> {
    assert!(keep_slots <= CHANGE_OUTPUTS_MAX, "keep_slots {keep_slots} exceeds CHANGE_OUTPUTS_MAX");
    let first_unused = crate::types::PositiveSmallint::try_from(
        i16::try_from(keep_slots + 1).unwrap_or_else(|_| unreachable!("keep_slots <= 100")),
    )
    .unwrap_or_else(|_| unreachable!("the first unused slot is positive"));
    let target = crate::schema::melt_change_outputs::table
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq(melt_quote_id))
        .filter(crate::schema::melt_change_outputs::slot.ge(first_unused));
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

#[cfg(test)]
mod tests {
    #[test]
    fn pending_listings_select_only_the_columns_their_callers_read() {
        let pending_at = time::OffsetDateTime::UNIX_EPOCH;
        let id = crate::types::PositiveBigint::try_from(1).unwrap();
        let after = Some(super::PendingMeltCursor { pending_at, id });
        let expected = [
            "id",
            "quote_sha256",
            "unit",
            "amount",
            "fee_reserve",
            "payment_hash",
            "created_at",
            "expires_at",
            "state_version",
            "pending_at",
            "pay_message_id",
        ]
        .map(|column| format!("\"melt_quotes\".\"{column}\""))
        .join(", ");
        for query in [
            super::pending_query(None),
            super::pending_query(after),
            super::pending_older_than_query(pending_at, None),
            super::pending_older_than_query(pending_at, after),
        ] {
            let sql = diesel::debug_query::<diesel::pg::Pg, _>(&query).to_string();
            let (selected, _) = sql.strip_prefix("SELECT ").unwrap().split_once(" FROM ").unwrap();
            assert_eq!(selected, expected, "{sql}");
        }
    }
}
