use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const PRIMARY_KEY_CONSTRAINT: &str = "proofs_pkey";

pub const SECRET_BYTES_MAX: usize = 4096;

pub const WITNESS_BYTES_MAX: usize = 16384;

#[derive(Debug, PartialEq)]
pub enum TextBoundsError {
    Text(crate::types::NonEmptyTextError),
    TooLong { length: usize, max: usize },
}

impl std::fmt::Display for TextBoundsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(error) => std::fmt::Display::fmt(error, formatter),
            Self::TooLong { length, max } => {
                write!(formatter, "{length} bytes exceeds maximum {max}")
            },
        }
    }
}

impl std::error::Error for TextBoundsError {}

#[derive(Clone, PartialEq)]
pub struct ProofSecret(crate::types::NonEmptyText);

impl std::fmt::Debug for ProofSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ProofSecret(..)")
    }
}

impl ProofSecret {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProofSecret {
    type Error = TextBoundsError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > SECRET_BYTES_MAX {
            return Err(TextBoundsError::TooLong { length: value.len(), max: SECRET_BYTES_MAX });
        }
        crate::types::NonEmptyText::try_from(value).map(Self).map_err(TextBoundsError::Text)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProofWitness(crate::types::NonEmptyText);

impl ProofWitness {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProofWitness {
    type Error = TextBoundsError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > WITNESS_BYTES_MAX {
            return Err(TextBoundsError::TooLong { length: value.len(), max: WITNESS_BYTES_MAX });
        }
        crate::types::NonEmptyText::try_from(value).map(Self).map_err(TextBoundsError::Text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofState {
    Pending,
    Spent { at: time::OffsetDateTime },
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredProof {
    hashed_secret: cashu::Point,
    keyset_row_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    signature: cashu::Point,
    witness: Option<ProofWitness>,
    seen_at: time::OffsetDateTime,
    melt_quote_id: Option<crate::types::MeltQuoteId>,
    request_digest: Option<crate::queries::RequestDigest>,
    state: ProofState,
}

impl StoredProof {
    #[must_use]
    pub const fn hashed_secret(&self) -> cashu::Point {
        self.hashed_secret
    }

    #[must_use]
    pub const fn keyset_row_id(&self) -> crate::types::KeysetRowId {
        self.keyset_row_id
    }

    #[must_use]
    pub fn amount(&self) -> u64 {
        self.amount.get()
    }

    #[must_use]
    pub const fn signature(&self) -> cashu::Point {
        self.signature
    }

    #[must_use]
    pub const fn state(&self) -> ProofState {
        self.state
    }

    #[must_use]
    pub fn witness(&self) -> Option<&str> {
        self.witness.as_ref().map(ProofWitness::as_str)
    }

    #[must_use]
    pub const fn seen_at(&self) -> time::OffsetDateTime {
        self.seen_at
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

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proofs, check_for_backend(diesel::pg::Pg))]
struct Row {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    keyset_id: crate::types::KeysetRowId,
    amount: crate::types::PositiveBigint,
    signature: crate::queries::cashu_types::StoredPoint,
    witness: Option<crate::types::NonEmptyText>,
    seen_at: time::OffsetDateTime,
    spent_at: Option<time::OffsetDateTime>,
    melt_quote_id: Option<crate::types::MeltQuoteId>,
    request_digest: Option<crate::queries::RequestDigest>,
}

impl Row {
    fn into_stored(self) -> StoredProof {
        let Self {
            hashed_secret,
            keyset_id,
            amount,
            signature,
            witness,
            seen_at,
            spent_at,
            melt_quote_id,
            request_digest,
        } = self;
        let amount_u64 =
            u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let amount = crate::queries::Denomination::new(amount_u64)
            .unwrap_or_else(|error| unreachable!("SQL enforces power-of-two amount: {error}"));
        let state = if let Some(at) = spent_at {
            assert!(at >= seen_at, "SQL enforces spent_at >= seen_at");
            ProofState::Spent { at }
        } else {
            assert!(melt_quote_id.is_some(), "SQL enforces pending proof has melt_quote_id");
            ProofState::Pending
        };
        let witness = witness.map(|text| {
            ProofWitness::try_from(text.into_string())
                .unwrap_or_else(|error| unreachable!("SQL enforces witness length max: {error}"))
        });
        StoredProof {
            hashed_secret: hashed_secret.get(),
            keyset_row_id: keyset_id,
            amount,
            signature: signature.get(),
            witness,
            seen_at,
            melt_quote_id,
            request_digest,
            state,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewSpentProof {
    pub hashed_secret: cashu::Point,
    pub keyset_row_id: crate::types::KeysetRowId,
    pub amount: crate::queries::Denomination,
    pub secret: ProofSecret,
    pub signature: cashu::Point,
    pub witness: Option<ProofWitness>,
}

pub async fn find_by_hashed_secrets(
    connection: &mut crate::ReadConnection<'_>,
    hashed_secrets: &[cashu::Point],
) -> Result<Vec<StoredProof>, crate::Error> {
    assert!(
        hashed_secrets.len() <= usize::from(BATCH_MAX.get()),
        "hashed_secrets length {} exceeded BATCH_MAX",
        hashed_secrets.len()
    );
    if hashed_secrets.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<crate::queries::cashu_types::StoredPoint> =
        hashed_secrets.iter().copied().map(crate::queries::cashu_types::StoredPoint::new).collect();
    let rows: Vec<Row> = crate::schema::proofs::table
        .filter(crate::schema::proofs::hashed_secret.eq_any(stored))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_stored).collect())
}

pub async fn insert_spent(
    connection: &mut crate::WriteConnection<'_>,
    proofs: &[NewSpentProof],
    request_digest: Option<crate::queries::RequestDigest>,
) -> Result<(), crate::Error> {
    assert!(!proofs.is_empty(), "insert_spent requires at least one proof");
    assert!(
        proofs.len() <= usize::from(BATCH_MAX.get()),
        "proofs length {} exceeded BATCH_MAX",
        proofs.len()
    );
    let expected = proofs.len();
    let now = connection.now();
    let rows: Vec<_> = proofs
        .iter()
        .map(|proof| {
            (
                crate::schema::proofs::hashed_secret
                    .eq(crate::queries::cashu_types::StoredPoint::new(proof.hashed_secret)),
                crate::schema::proofs::keyset_id.eq(proof.keyset_row_id),
                crate::schema::proofs::amount.eq(proof.amount.as_positive_bigint()),
                crate::schema::proofs::secret.eq(&proof.secret.0),
                crate::schema::proofs::signature
                    .eq(crate::queries::cashu_types::StoredPoint::new(proof.signature)),
                crate::schema::proofs::witness.eq(proof.witness.as_ref().map(|witness| &witness.0)),
                crate::schema::proofs::seen_at.eq(now),
                crate::schema::proofs::spent_at.eq(Some(now)),
                crate::schema::proofs::request_digest.eq(request_digest),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::proofs::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}

pub async fn insert_pending(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
    proofs: &[NewSpentProof],
) -> Result<(), crate::Error> {
    assert!(!proofs.is_empty(), "insert_pending requires at least one proof");
    assert!(
        proofs.len() <= usize::from(BATCH_MAX.get()),
        "proofs length {} exceeded BATCH_MAX",
        proofs.len()
    );
    let expected = proofs.len();
    let now = connection.now();
    let rows: Vec<_> = proofs
        .iter()
        .map(|proof| {
            (
                crate::schema::proofs::hashed_secret
                    .eq(crate::queries::cashu_types::StoredPoint::new(proof.hashed_secret)),
                crate::schema::proofs::keyset_id.eq(proof.keyset_row_id),
                crate::schema::proofs::amount.eq(proof.amount.as_positive_bigint()),
                crate::schema::proofs::secret.eq(&proof.secret.0),
                crate::schema::proofs::signature
                    .eq(crate::queries::cashu_types::StoredPoint::new(proof.signature)),
                crate::schema::proofs::witness.eq(proof.witness.as_ref().map(|witness| &witness.0)),
                crate::schema::proofs::seen_at.eq(now),
                crate::schema::proofs::spent_at.eq(None::<crate::TransactionAt>),
                crate::schema::proofs::melt_quote_id.eq(Some(melt_quote_id)),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::proofs::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}

pub async fn find_by_melt_quote(
    connection: &mut crate::ReadConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
) -> Result<Vec<StoredProof>, crate::Error> {
    let rows: Vec<Row> = crate::schema::proofs::table
        .filter(crate::schema::proofs::melt_quote_id.eq(Some(melt_quote_id)))
        .order(crate::schema::proofs::hashed_secret)
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    Ok(rows.into_iter().map(Row::into_stored).collect())
}

pub async fn mark_spent_by_melt_quote(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
    spent_at: time::OffsetDateTime,
    expected_count: usize,
) -> Result<(), crate::Error> {
    assert!(expected_count > 0, "mark_spent_by_melt_quote requires at least one proof");
    assert!(expected_count <= usize::from(BATCH_MAX.get()), "expected_count exceeds BATCH_MAX");
    let target = crate::schema::proofs::table
        .filter(crate::schema::proofs::melt_quote_id.eq(Some(melt_quote_id)))
        .filter(crate::schema::proofs::spent_at.is_null());
    diesel::update(target)
        .set(crate::schema::proofs::spent_at.eq(Some(spent_at)))
        .execute_exact(connection, expected_count)
        .await
}

pub async fn delete_pending_by_melt_quote(
    connection: &mut crate::WriteConnection<'_>,
    melt_quote_id: crate::types::MeltQuoteId,
) -> Result<usize, crate::Error> {
    let target = crate::schema::proofs::table
        .filter(crate::schema::proofs::melt_quote_id.eq(Some(melt_quote_id)))
        .filter(crate::schema::proofs::spent_at.is_null());
    diesel::delete(target).execute_at_most(connection, usize::from(BATCH_MAX.get())).await
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proof_state_versions, check_for_backend(diesel::pg::Pg))]
struct StateVersionRow {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    state_version: crate::types::PositiveBigint,
}

pub async fn find_state_versions(
    connection: &mut crate::ReadConnection<'_>,
    hashed_secrets: &[cashu::Point],
) -> Result<Vec<(cashu::Point, u64)>, crate::Error> {
    assert!(
        hashed_secrets.len() <= usize::from(BATCH_MAX.get()),
        "hashed_secrets length {} exceeded BATCH_MAX",
        hashed_secrets.len()
    );
    if hashed_secrets.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<crate::queries::cashu_types::StoredPoint> =
        hashed_secrets.iter().copied().map(crate::queries::cashu_types::StoredPoint::new).collect();
    let rows: Vec<StateVersionRow> = crate::schema::proof_state_versions::table
        .filter(crate::schema::proof_state_versions::hashed_secret.eq_any(stored))
        .select(StateVersionRow::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let version = u64::try_from(*row.state_version)
                .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
            (row.hashed_secret.get(), version)
        })
        .collect())
}

pub async fn bump_state_versions(
    connection: &mut crate::WriteConnection<'_>,
    hashed_secrets: &[cashu::Point],
) -> Result<(), crate::Error> {
    assert!(!hashed_secrets.is_empty(), "bump_state_versions requires at least one hashed_secret");
    assert!(
        hashed_secrets.len() <= usize::from(BATCH_MAX.get()),
        "hashed_secrets length {} exceeded BATCH_MAX",
        hashed_secrets.len()
    );
    let mut unique: Vec<cashu::Point> = hashed_secrets.to_vec();
    unique.sort_unstable_by_key(cashu::Point::to_compressed_bytes);
    unique.dedup();
    let existing = find_state_versions(connection, &unique).await?;
    let existing_by_secret: std::collections::HashMap<cashu::Point, u64> =
        existing.into_iter().collect();
    let expected = unique.len();
    let rows: Vec<_> = unique
        .into_iter()
        .map(|hashed_secret| {
            let current = existing_by_secret.get(&hashed_secret).copied().unwrap_or(0);
            let next_i64 = current
                .checked_add(1)
                .and_then(|value| i64::try_from(value).ok())
                .unwrap_or_else(|| unreachable!("proof state version fits in positive_bigint"));
            let next_version = crate::types::PositiveBigint::try_from(next_i64)
                .unwrap_or_else(|_| unreachable!("proof state version is positive"));
            (
                crate::schema::proof_state_versions::hashed_secret
                    .eq(crate::queries::cashu_types::StoredPoint::new(hashed_secret)),
                crate::schema::proof_state_versions::state_version.eq(next_version),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::proof_state_versions::table)
        .values(rows)
        .on_conflict(crate::schema::proof_state_versions::hashed_secret)
        .do_update()
        .set(
            crate::schema::proof_state_versions::state_version
                .eq(diesel::upsert::excluded(crate::schema::proof_state_versions::state_version)),
        )
        .execute_exact(connection, expected)
        .await
}
