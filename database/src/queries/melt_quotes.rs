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

pub const CHANGE_OUTPUTS_BLINDED_MESSAGE_CONSTRAINT: &str =
    "melt_change_outputs_blinded_message_unique";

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

impl diesel::serialize::ToSql<crate::schema::sql_types::PaymentPreimage, diesel::pg::Pg>
    for PaymentPreimage
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_slice(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::PaymentPreimage, diesel::pg::Pg>
    for PaymentPreimage
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let array: [u8; PREIMAGE_BYTES] = raw.try_into().map_err(|raw: Vec<u8>| {
            format!("a preimage of {} bytes, where payment_preimage is {PREIMAGE_BYTES}", raw.len())
        })?;
        Ok(Self(array))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeltQuoteState {
    Unpaid,
    Pending,
    Paid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingMeltCursor {
    pub pending_at: time::OffsetDateTime,
    pub id: crate::types::PositiveBigint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeltQuote {
    id: crate::types::MeltQuoteId,
    quote_digest: crate::queries::mint_quotes::QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: u64,
    fee_reserve: u64,
    request: crate::queries::mint_quotes::Bolt11Invoice,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    pending_at: Option<time::OffsetDateTime>,
    paid_at: Option<time::OffsetDateTime>,
    fee_paid: Option<u64>,
    preimage: Option<PaymentPreimage>,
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
        self.pending_at
    }

    #[must_use]
    pub const fn paid_at(&self) -> Option<time::OffsetDateTime> {
        self.paid_at
    }

    #[must_use]
    pub const fn fee_paid(&self) -> Option<u64> {
        self.fee_paid
    }

    #[must_use]
    pub const fn preimage(&self) -> Option<PaymentPreimage> {
        self.preimage
    }

    #[must_use]
    pub const fn state_version(&self) -> u32 {
        self.state_version
    }

    #[must_use]
    pub const fn state(&self) -> MeltQuoteState {
        if self.paid_at.is_some() {
            MeltQuoteState::Paid
        } else if self.pending_at.is_some() {
            MeltQuoteState::Pending
        } else {
            MeltQuoteState::Unpaid
        }
    }

    #[must_use]
    pub const fn request_digest(&self) -> Option<crate::queries::RequestDigest> {
        self.request_digest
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
    paid_at: Option<time::OffsetDateTime>,
    fee_paid: Option<crate::types::NonNegativeBigint>,
    preimage: Option<PaymentPreimage>,
    state_version: crate::types::NonNegativeInteger,
    request_digest: Option<crate::queries::RequestDigest>,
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
            paid_at,
            fee_paid,
            preimage,
            state_version,
            request_digest,
        } = self;
        let amount =
            u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let fee_reserve = u64::try_from(*fee_reserve)
            .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
        let fee_paid = fee_paid.map(|fee| {
            u64::try_from(*fee).unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"))
        });
        let state_version = u32::try_from(*state_version)
            .unwrap_or_else(|_| unreachable!("non_negative_integer fits in u32"));
        assert!(expires_at > created_at, "SQL enforces expires_at > created_at");
        assert!(
            pending_at.is_none_or(|pending| pending >= created_at),
            "SQL enforces pending_at >= created_at"
        );
        assert_eq!(paid_at.is_some(), fee_paid.is_some(), "SQL enforces paid_at paired with fee");
        assert_eq!(
            paid_at.is_some(),
            preimage.is_some(),
            "SQL enforces paid_at paired with preimage"
        );
        if let Some(paid) = paid_at {
            let pending =
                pending_at.unwrap_or_else(|| unreachable!("SQL enforces paid requires pending"));
            assert!(paid >= pending, "SQL enforces paid_at >= pending_at");
        }
        if let Some(fee) = fee_paid {
            assert!(fee <= fee_reserve, "SQL enforces fee_paid <= fee_reserve");
        }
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
            pending_at,
            paid_at,
            fee_paid,
            preimage,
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
    request: &crate::queries::mint_quotes::Bolt11Invoice,
    payment_hash: crate::queries::mint_quotes::PaymentHash,
    expires_at: time::OffsetDateTime,
) -> Result<MeltQuote, crate::Error> {
    let now = connection.now();
    assert!(expires_at > now.get(), "melt quote expiry must be after created_at");
    let zero_version =
        crate::types::NonNegativeInteger::try_from(0).unwrap_or_else(|_| unreachable!());
    let row: Row = diesel::insert_into(crate::schema::melt_quotes::table)
        .values((
            crate::schema::melt_quotes::quote_sha256.eq(quote_digest),
            crate::schema::melt_quotes::unit.eq(unit),
            crate::schema::melt_quotes::amount.eq(amount),
            crate::schema::melt_quotes::fee_reserve.eq(fee_reserve),
            crate::schema::melt_quotes::request.eq(request),
            crate::schema::melt_quotes::payment_hash.eq(payment_hash),
            crate::schema::melt_quotes::created_at.eq(now),
            crate::schema::melt_quotes::expires_at.eq(expires_at),
            crate::schema::melt_quotes::pending_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::paid_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::fee_paid.eq(None::<crate::types::NonNegativeBigint>),
            crate::schema::melt_quotes::preimage.eq(None::<PaymentPreimage>),
            crate::schema::melt_quotes::state_version.eq(zero_version),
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

fn next_state_version(current: u32) -> crate::types::NonNegativeInteger {
    current
        .checked_add(1)
        .and_then(|value| i32::try_from(value).ok())
        .and_then(|value| crate::types::NonNegativeInteger::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("state_version fits in non_negative_integer"))
}

pub async fn mark_pending(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
    request_digest: Option<crate::queries::RequestDigest>,
) -> Result<MeltQuote, crate::Error> {
    assert!(quote.pending_at().is_none(), "mark_pending requires an unpaid quote");
    assert!(quote.paid_at().is_none(), "mark_pending requires an unpaid quote");
    let now = connection.now().get();
    let pending_at = if now >= quote.created_at() { now } else { quote.created_at() };
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::pending_at.is_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null());
    let row: Row = diesel::update(target)
        .set((
            crate::schema::melt_quotes::pending_at.eq(Some(pending_at)),
            crate::schema::melt_quotes::state_version.eq(next_version),
            crate::schema::melt_quotes::request_digest.eq(request_digest),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    Ok(row.into_melt_quote())
}

pub async fn mark_paid(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
    fee_paid: crate::types::NonNegativeBigint,
    preimage: PaymentPreimage,
) -> Result<MeltQuote, crate::Error> {
    let pending_at = quote.pending_at().unwrap_or_else(|| {
        unreachable!("mark_paid requires a pending quote");
    });
    assert!(quote.paid_at().is_none(), "mark_paid requires an unsettled pending quote");
    let fee_u64 =
        u64::try_from(*fee_paid).unwrap_or_else(|_| unreachable!("non_negative_bigint fits u64"));
    assert!(fee_u64 <= quote.fee_reserve(), "fee_paid must not exceed fee_reserve");
    let now = connection.now().get();
    let paid_at = if now >= pending_at { now } else { pending_at };
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null());
    let row: Row = diesel::update(target)
        .set((
            crate::schema::melt_quotes::paid_at.eq(Some(paid_at)),
            crate::schema::melt_quotes::fee_paid.eq(Some(fee_paid)),
            crate::schema::melt_quotes::preimage.eq(Some(preimage)),
            crate::schema::melt_quotes::state_version.eq(next_version),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    Ok(row.into_melt_quote())
}

pub async fn clear_pending(
    connection: &mut crate::WriteConnection<'_>,
    quote: &MeltQuote,
) -> Result<MeltQuote, crate::Error> {
    assert!(quote.pending_at().is_some(), "clear_pending requires a pending quote");
    assert!(quote.paid_at().is_none(), "clear_pending requires an unpaid quote");
    let next_version = next_state_version(quote.state_version());
    let target = crate::schema::melt_quotes::table
        .find(quote.id())
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null());
    let row: Row = diesel::update(target)
        .set((
            crate::schema::melt_quotes::pending_at.eq(None::<time::OffsetDateTime>),
            crate::schema::melt_quotes::state_version.eq(next_version),
            crate::schema::melt_quotes::request_digest.eq(None::<crate::queries::RequestDigest>),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    Ok(row.into_melt_quote())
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
    let targets =
        crate::schema::melt_quotes::table.filter(crate::schema::melt_quotes::id.eq_any(oldest));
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
            blinded_message: self.blinded_message.get(),
            keyset_row_id: self.keyset_id,
        }
    }
}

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
    let stored: Vec<crate::queries::cashu_types::StoredPoint> = blinded_messages
        .iter()
        .copied()
        .map(crate::queries::cashu_types::StoredPoint::new)
        .collect();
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
                    .eq(crate::queries::cashu_types::StoredPoint::new(output.blinded_message)),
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
    diesel::delete(target).execute_at_most(connection, usize::from(CHANGE_OUTPUTS_MAX)).await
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
    diesel::delete(target).execute_at_most(connection, usize::from(CHANGE_OUTPUTS_MAX)).await
}
