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
    mint_quote_id: Option<crate::types::MintQuoteId>,
    melt_quote_id: Option<crate::types::MeltQuoteId>,
    request_digest: Option<crate::queries::RequestDigest>,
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

    #[must_use]
    pub const fn mint_quote_id(&self) -> Option<crate::types::MintQuoteId> {
        self.mint_quote_id
    }

    #[must_use]
    pub const fn melt_quote_id(&self) -> Option<crate::types::MeltQuoteId> {
        self.melt_quote_id
    }

    #[must_use]
    pub const fn request_digest(&self) -> Option<crate::queries::RequestDigest> {
        self.request_digest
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
    mint_quote_id: Option<crate::types::MintQuoteId>,
    melt_quote_id: Option<crate::types::MeltQuoteId>,
    request_digest: Option<crate::queries::RequestDigest>,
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
            mint_quote_id,
            melt_quote_id,
            request_digest,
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
            mint_quote_id,
            melt_quote_id,
            request_digest,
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
            mint_quote_id: None,
            melt_quote_id: Some(self.melt_quote_id),
            request_digest: None,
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
    request_digest: Option<crate::queries::RequestDigest>,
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
                crate::schema::blind_signatures::request_digest.eq(request_digest),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::blind_signatures::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutstandingBalance {
    Solvent(u64),
    SpentExceedsIssued { excess_satoshis: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeysetBalance {
    keyset_id: cashu::KeysetId,
    unit: crate::queries::keysets::MintUnit,
    issued_satoshis: u64,
    spent_satoshis: u64,
}

impl KeysetBalance {
    #[must_use]
    pub const fn keyset_id(&self) -> cashu::KeysetId {
        self.keyset_id
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.unit
    }

    #[must_use]
    pub const fn issued_satoshis(&self) -> u64 {
        self.issued_satoshis
    }

    #[must_use]
    pub const fn spent_satoshis(&self) -> u64 {
        self.spent_satoshis
    }

    #[must_use]
    pub const fn outstanding(&self) -> OutstandingBalance {
        match self.issued_satoshis.checked_sub(self.spent_satoshis) {
            Some(amount) => OutstandingBalance::Solvent(amount),
            None => OutstandingBalance::SpentExceedsIssued {
                excess_satoshis: self.spent_satoshis - self.issued_satoshis,
            },
        }
    }
}

mod solvency_sql {
    #[diesel::expression::functions::declare_sql_function]
    extern "SQL" {
        fn keyset_issued_satoshis(
            target_keyset_id: diesel::sql_types::Integer,
        ) -> diesel::sql_types::BigInt;

        fn keyset_spent_satoshis(
            target_keyset_id: diesel::sql_types::Integer,
        ) -> diesel::sql_types::BigInt;
    }
}

type KeysetIssued = solvency_sql::keyset_issued_satoshis<crate::schema::keysets::id>;

type KeysetSpent = solvency_sql::keyset_spent_satoshis<crate::schema::keysets::id>;

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::keysets, check_for_backend(diesel::pg::Pg))]
struct KeysetBalanceRow {
    keyset_id: crate::queries::cashu_types::StoredKeysetId,
    unit: crate::queries::keysets::MintUnit,
    #[diesel(select_expression = solvency_sql::keyset_issued_satoshis(crate::schema::keysets::id))]
    #[diesel(select_expression_type = KeysetIssued)]
    issued: i64,
    #[diesel(select_expression = solvency_sql::keyset_spent_satoshis(crate::schema::keysets::id))]
    #[diesel(select_expression_type = KeysetSpent)]
    spent: i64,
}

pub async fn outstanding_by_keyset(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Vec<KeysetBalance>, crate::Error> {
    let rows: Vec<KeysetBalanceRow> = crate::schema::keysets::table
        .order(crate::schema::keysets::id.asc())
        .select(KeysetBalanceRow::as_select())
        .load_at_most(connection, crate::queries::keysets::KEYSETS_MAX.get())
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let issued_satoshis = u64::try_from(row.issued)
                .unwrap_or_else(|_| unreachable!("SUM of positive_bigint is non-negative"));
            let spent_satoshis = u64::try_from(row.spent)
                .unwrap_or_else(|_| unreachable!("SUM of positive_bigint is non-negative"));
            KeysetBalance {
                keyset_id: row.keyset_id.get(),
                unit: row.unit,
                issued_satoshis,
                spent_satoshis,
            }
        })
        .collect())
}
