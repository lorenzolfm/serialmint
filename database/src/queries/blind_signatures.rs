use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::JoinOnDsl as _;
use diesel::query_dsl::QueryDsl as _;

impl diesel::query_source::TableNotEqual<crate::schema::keysets::table>
    for crate::schema::blind_signatures::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::blind_signatures::table>
    for crate::schema::keysets::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::melt_change_outputs::table>
    for crate::schema::blind_signatures::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::blind_signatures::table>
    for crate::schema::melt_change_outputs::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::melt_change_outputs::table>
    for crate::schema::keysets::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::keysets::table>
    for crate::schema::melt_change_outputs::table
{
}

pub const BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const PRIMARY_KEY_CONSTRAINT: &str = "blind_signatures_pkey";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredBlindSignature {
    blinded_message: cashu::Point,
    keyset_id: cashu::KeysetId,
    amount: crate::queries::Denomination,
    blinded_signature: cashu::Point,
    dleq: cashu::DleqProof,
    created_at: time::OffsetDateTime,
}

impl StoredBlindSignature {
    #[must_use]
    pub const fn blinded_message(&self) -> cashu::Point {
        self.blinded_message
    }

    #[must_use]
    pub const fn keyset_id(&self) -> cashu::KeysetId {
        self.keyset_id
    }

    #[must_use]
    pub fn amount(&self) -> u64 {
        self.amount.get()
    }

    #[must_use]
    pub const fn blinded_signature(&self) -> cashu::Point {
        self.blinded_signature
    }

    #[must_use]
    pub const fn dleq(&self) -> cashu::DleqProof {
        self.dleq
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.created_at
    }
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::blind_signatures, check_for_backend(diesel::pg::Pg))]
struct Row {
    blinded_message: crate::queries::cashu_types::StoredPoint,
    #[diesel(select_expression = crate::schema::keysets::keyset_id)]
    keyset_id: crate::queries::cashu_types::StoredKeysetId,
    amount: crate::types::PositiveBigint,
    blinded_signature: crate::queries::cashu_types::StoredPoint,
    dleq_challenge: crate::queries::cashu_types::StoredScalar,
    dleq_response: crate::queries::cashu_types::StoredScalar,
    created_at: time::OffsetDateTime,
}

impl Row {
    fn into_stored(self) -> StoredBlindSignature {
        let Self {
            blinded_message,
            keyset_id,
            amount,
            blinded_signature,
            dleq_challenge,
            dleq_response,
            created_at,
        } = self;
        let amount_u64 =
            u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let amount = crate::queries::Denomination::new(amount_u64)
            .unwrap_or_else(|error| unreachable!("SQL enforces power-of-two amount: {error}"));
        StoredBlindSignature {
            blinded_message: blinded_message.get(),
            keyset_id: keyset_id.get(),
            amount,
            blinded_signature: blinded_signature.get(),
            dleq: cashu::DleqProof { e: dleq_challenge.get(), s: dleq_response.get() },
            created_at,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NewBlindSignature {
    pub blinded_message: cashu::Point,
    pub keyset_row_id: crate::types::KeysetRowId,
    pub amount: crate::queries::Denomination,
    pub blinded_signature: cashu::Point,
    pub dleq: cashu::DleqProof,
}

pub async fn find_by_blinded_messages(
    connection: &mut crate::ReadConnection<'_>,
    blinded_messages: &[cashu::Point],
) -> Result<Vec<StoredBlindSignature>, crate::Error> {
    assert!(
        blinded_messages.len() <= usize::from(BATCH_MAX.get()),
        "blinded_messages length {} exceeded BATCH_MAX",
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
    let rows: Vec<Row> = crate::schema::blind_signatures::table
        .inner_join(crate::schema::keysets::table)
        .filter(crate::schema::blind_signatures::blinded_message.eq_any(stored))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_stored).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureQuote {
    Swap,
    Mint(crate::types::MintQuoteId),
    Melt(crate::types::MeltQuoteId),
}

pub async fn find_by_melt_quote_ordered(
    connection: &mut crate::ReadConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
) -> Result<Vec<StoredBlindSignature>, crate::Error> {
    let rows: Vec<Row> = crate::schema::blind_signatures::table
        .inner_join(crate::schema::keysets::table)
        .inner_join(
            crate::schema::melt_change_outputs::table
                .on(crate::schema::melt_change_outputs::blinded_message
                    .eq(crate::schema::blind_signatures::blinded_message)),
        )
        .filter(crate::schema::blind_signatures::melt_quote_id.eq(Some(melt_quote_id)))
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq(melt_quote_id))
        .order(crate::schema::melt_change_outputs::slot.asc())
        .select(Row::as_select())
        .load_at_most(connection, crate::queries::melt_quotes::CHANGE_OUTPUTS_MAX)
        .await?;
    Ok(rows.into_iter().map(Row::into_stored).collect())
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::blind_signatures, check_for_backend(diesel::pg::Pg))]
struct MeltChangeRow {
    #[diesel(select_expression = crate::schema::melt_change_outputs::melt_quote_id)]
    melt_quote_id: crate::types::MeltQuoteId,
    blinded_message: crate::queries::cashu_types::StoredPoint,
    #[diesel(select_expression = crate::schema::keysets::keyset_id)]
    keyset_id: crate::queries::cashu_types::StoredKeysetId,
    amount: crate::types::PositiveBigint,
    blinded_signature: crate::queries::cashu_types::StoredPoint,
    dleq_challenge: crate::queries::cashu_types::StoredScalar,
    dleq_response: crate::queries::cashu_types::StoredScalar,
    created_at: time::OffsetDateTime,
}

impl MeltChangeRow {
    fn into_pair(self) -> (crate::types::MeltQuoteId, StoredBlindSignature) {
        let row = Row {
            blinded_message: self.blinded_message,
            keyset_id: self.keyset_id,
            amount: self.amount,
            blinded_signature: self.blinded_signature,
            dleq_challenge: self.dleq_challenge,
            dleq_response: self.dleq_response,
            created_at: self.created_at,
        };
        (self.melt_quote_id, row.into_stored())
    }
}

pub async fn find_by_melt_quotes_ordered(
    connection: &mut crate::ReadConnection<'_>,
    melt_quote_ids: &[crate::types::MeltQuoteId],
) -> Result<Vec<(crate::types::MeltQuoteId, StoredBlindSignature)>, crate::Error> {
    assert!(
        melt_quote_ids.len() <= usize::from(BATCH_MAX.get()),
        "melt_quote_ids length {} exceeded BATCH_MAX",
        melt_quote_ids.len()
    );
    if melt_quote_ids.is_empty() {
        return Ok(Vec::new());
    }
    let max_rows = BATCH_MAX.get() * crate::queries::melt_quotes::CHANGE_OUTPUTS_MAX;
    let rows: Vec<MeltChangeRow> = crate::schema::blind_signatures::table
        .inner_join(crate::schema::keysets::table)
        .inner_join(
            crate::schema::melt_change_outputs::table
                .on(crate::schema::melt_change_outputs::blinded_message
                    .eq(crate::schema::blind_signatures::blinded_message)),
        )
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq_any(melt_quote_ids))
        .order((
            crate::schema::melt_change_outputs::melt_quote_id.asc(),
            crate::schema::melt_change_outputs::slot.asc(),
        ))
        .select(MeltChangeRow::as_select())
        .load_at_most(connection, max_rows)
        .await?;
    Ok(rows.into_iter().map(MeltChangeRow::into_pair).collect())
}

pub async fn insert_batch(
    connection: &mut crate::WriteConnection<'_>,
    signatures: &[NewBlindSignature],
    quote: SignatureQuote,
) -> Result<(), crate::Error> {
    assert!(!signatures.is_empty(), "insert_batch requires at least one signature");
    assert!(
        signatures.len() <= usize::from(BATCH_MAX.get()),
        "signatures length {} exceeded BATCH_MAX",
        signatures.len()
    );
    let expected = signatures.len();
    let now = connection.now();
    let (mint_quote_id, melt_quote_id) = match quote {
        SignatureQuote::Swap => (None, None),
        SignatureQuote::Mint(id) => (Some(id), None),
        SignatureQuote::Melt(id) => (None, Some(id)),
    };
    let rows: Vec<_> = signatures
        .iter()
        .map(|signature| {
            (
                crate::schema::blind_signatures::blinded_message
                    .eq(crate::queries::cashu_types::StoredPoint::new(signature.blinded_message)),
                crate::schema::blind_signatures::keyset_id.eq(signature.keyset_row_id),
                crate::schema::blind_signatures::amount.eq(signature.amount.as_positive_bigint()),
                crate::schema::blind_signatures::blinded_signature
                    .eq(crate::queries::cashu_types::StoredPoint::new(signature.blinded_signature)),
                crate::schema::blind_signatures::dleq_challenge
                    .eq(crate::queries::cashu_types::StoredScalar::new(signature.dleq.e)),
                crate::schema::blind_signatures::dleq_response
                    .eq(crate::queries::cashu_types::StoredScalar::new(signature.dleq.s)),
                crate::schema::blind_signatures::created_at.eq(now),
                crate::schema::blind_signatures::mint_quote_id.eq(mint_quote_id),
                crate::schema::blind_signatures::melt_quote_id.eq(melt_quote_id),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::blind_signatures::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}
