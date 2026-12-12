use crate::Run as _;
use diesel::NullableExpressionMethods as _;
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

pub const BATCH_MAX_USIZE: usize = 100;

pub const PRIMARY_KEY_CONSTRAINT: &str = "blind_signatures_pkey";

pub const BLINDED_MESSAGES_PRIMARY_KEY_CONSTRAINT: &str = "blinded_messages_pkey";

const _: () = assert!(BATCH_MAX_USIZE == 100);
const _: () = assert!(BATCH_MAX.get() == 100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredBlindSignature {
    blinded_message: cashu::Point,
    keyset_id: crate::queries::keysets::KeysetIdV2,
    amount: crate::queries::Denomination,
    blinded_signature: cashu::Point,
    dleq: cashu::DleqProof,
}

impl StoredBlindSignature {
    #[must_use]
    pub const fn blinded_message(&self) -> cashu::Point {
        self.blinded_message
    }

    #[must_use]
    pub const fn keyset_id(&self) -> crate::queries::keysets::KeysetIdV2 {
        self.keyset_id
    }

    #[must_use]
    pub const fn amount(&self) -> crate::queries::Denomination {
        self.amount
    }

    #[must_use]
    pub const fn blinded_signature(&self) -> cashu::Point {
        self.blinded_signature
    }

    #[must_use]
    pub const fn dleq(&self) -> cashu::DleqProof {
        self.dleq
    }
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::blind_signatures, check_for_backend(diesel::pg::Pg))]
struct Row {
    blinded_message: crate::queries::cashu_types::StoredPoint,
    #[diesel(select_expression = crate::schema::keysets::keyset_id)]
    keyset_id: crate::queries::keysets::KeysetIdV2,
    amount: crate::queries::Denomination,
    blinded_signature: crate::queries::cashu_types::StoredPoint,
    dleq_challenge: crate::queries::cashu_types::StoredScalar,
    dleq_response: crate::queries::cashu_types::StoredScalar,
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
        } = self;
        StoredBlindSignature {
            blinded_message: blinded_message.0,
            keyset_id,
            amount,
            blinded_signature: blinded_signature.0,
            dleq: cashu::DleqProof { e: dleq_challenge.0, s: dleq_response.0 },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NewBlindSignature {
    blinded_message: cashu::Point,
    keyset_row_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    blinded_signature: cashu::Point,
    dleq: cashu::DleqProof,
}

impl NewBlindSignature {
    #[must_use]
    pub const fn new(
        keyset: &crate::queries::keysets::ActiveKeyset,
        blinded_message: cashu::Point,
        amount: crate::queries::Denomination,
        signed: cashu::SignedBlindedMessage,
    ) -> Self {
        Self {
            blinded_message,
            keyset_row_id: keyset.id(),
            amount,
            blinded_signature: signed.blinded_signature,
            dleq: signed.dleq,
        }
    }

    #[must_use]
    pub const fn for_melt_change(
        keyset: &crate::queries::keysets::Keyset,
        blinded_message: cashu::Point,
        amount: crate::queries::Denomination,
        signed: cashu::SignedBlindedMessage,
    ) -> Self {
        Self {
            blinded_message,
            keyset_row_id: keyset.id(),
            amount,
            blinded_signature: signed.blinded_signature,
            dleq: signed.dleq,
        }
    }

    #[must_use]
    pub const fn blinded_message(&self) -> cashu::Point {
        self.blinded_message
    }

    #[must_use]
    pub const fn amount(&self) -> crate::queries::Denomination {
        self.amount
    }
}

pub async fn find_by_blinded_messages(
    connection: &mut crate::ReadConnection<'_>,
    blinded_messages: &crate::queries::BoundedBatch<cashu::Point, BATCH_MAX_USIZE>,
) -> Result<Vec<StoredBlindSignature>, crate::Error> {
    if blinded_messages.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<crate::queries::cashu_types::StoredPoint> =
        blinded_messages.iter().copied().map(crate::queries::cashu_types::StoredPoint).collect();
    let rows: Vec<Row> = crate::schema::blind_signatures::table
        .inner_join(crate::schema::keysets::table)
        .filter(crate::schema::blind_signatures::blinded_message.eq_any(stored))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    assert!(
        rows.len() <= blinded_messages.len(),
        "blind_signatures primary key guarantees at most one row per queried blinded_message"
    );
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
    keyset_id: crate::queries::keysets::KeysetIdV2,
    amount: crate::queries::Denomination,
    blinded_signature: crate::queries::cashu_types::StoredPoint,
    dleq_challenge: crate::queries::cashu_types::StoredScalar,
    dleq_response: crate::queries::cashu_types::StoredScalar,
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
        };
        (self.melt_quote_id, row.into_stored())
    }
}

const MELT_QUOTES_CHANGE_ROWS_MAX: u16 =
    BATCH_MAX.get().checked_mul(crate::queries::melt_quotes::CHANGE_OUTPUTS_MAX).unwrap();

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
    let rows: Vec<MeltChangeRow> = crate::schema::blind_signatures::table
        .inner_join(crate::schema::keysets::table)
        .inner_join(
            crate::schema::melt_change_outputs::table
                .on(crate::schema::melt_change_outputs::blinded_message
                    .eq(crate::schema::blind_signatures::blinded_message)),
        )
        .filter(crate::schema::melt_change_outputs::melt_quote_id.eq_any(melt_quote_ids))
        .filter(
            crate::schema::blind_signatures::melt_quote_id
                .eq(crate::schema::melt_change_outputs::melt_quote_id.nullable()),
        )
        .order((
            crate::schema::melt_change_outputs::melt_quote_id.asc(),
            crate::schema::melt_change_outputs::slot.asc(),
        ))
        .select(MeltChangeRow::as_select())
        .load_at_most(connection, MELT_QUOTES_CHANGE_ROWS_MAX)
        .await?;
    Ok(rows.into_iter().map(MeltChangeRow::into_pair).collect())
}

pub async fn insert_batch(
    connection: &mut crate::WriteConnection<'_>,
    signatures: &crate::queries::NonEmptyBatch<NewBlindSignature, BATCH_MAX_USIZE>,
    quote: SignatureQuote,
) -> Result<(), crate::Error> {
    let expected = signatures.len();
    assert!(expected >= 1);
    assert!(expected <= BATCH_MAX_USIZE);
    let now = connection.now();
    let (mint_quote_id, melt_quote_id) = match quote {
        SignatureQuote::Swap => (None, None),
        SignatureQuote::Mint(id) => (Some(id), None),
        SignatureQuote::Melt(id) => (None, Some(id)),
    };
    if !matches!(quote, SignatureQuote::Melt(_)) {
        let mut reserved: Vec<cashu::Point> =
            signatures.iter().map(|signature| signature.blinded_message).collect();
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
    }
    let rows: Vec<_> = signatures
        .iter()
        .map(|signature| {
            (
                crate::schema::blind_signatures::blinded_message
                    .eq(crate::queries::cashu_types::StoredPoint(signature.blinded_message)),
                crate::schema::blind_signatures::keyset_id.eq(signature.keyset_row_id),
                crate::schema::blind_signatures::amount.eq(signature.amount),
                crate::schema::blind_signatures::blinded_signature
                    .eq(crate::queries::cashu_types::StoredPoint(signature.blinded_signature)),
                crate::schema::blind_signatures::dleq_challenge
                    .eq(crate::queries::cashu_types::StoredScalar(signature.dleq.e)),
                crate::schema::blind_signatures::dleq_response
                    .eq(crate::queries::cashu_types::StoredScalar(signature.dleq.s)),
                crate::schema::blind_signatures::created_at.eq(now),
                crate::schema::blind_signatures::mint_quote_id.eq(mint_quote_id),
                crate::schema::blind_signatures::melt_quote_id.eq(melt_quote_id),
            )
        })
        .collect();
    assert_eq!(rows.len(), expected);
    diesel::insert_into(crate::schema::blind_signatures::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}
