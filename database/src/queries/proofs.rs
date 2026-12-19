use crate::Run as _;
use diesel::IntoSql as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const BATCH_MAX_USIZE: usize = 100;

pub const PRIMARY_KEY_CONSTRAINT: &str = "proofs_pkey";

pub const SECRET_BYTES_MAX: usize = 4096;

pub const WITNESS_BYTES_MAX: usize = 16384;

const _: () = assert!(BATCH_MAX_USIZE == 100);
const _: () = assert!(BATCH_MAX.get() == 100);
const _: () = assert!(SECRET_BYTES_MAX > 0);
const _: () = assert!(WITNESS_BYTES_MAX > 0);

#[derive(Debug, PartialEq)]
pub enum TextBoundsError {
    Text(crate::types::NonEmptyTextError),
    TooLong { length_bytes: usize, length_bytes_max: usize },
}

impl std::fmt::Display for TextBoundsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(error) => std::fmt::Display::fmt(error, formatter),
            Self::TooLong { length_bytes, length_bytes_max } => {
                write!(formatter, "{length_bytes} bytes exceeds maximum {length_bytes_max}")
            },
        }
    }
}

impl std::error::Error for TextBoundsError {}

#[derive(Clone, PartialEq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow)]
#[diesel(sql_type = crate::schema::sql_types::CashuProofSecret)]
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

fn bounded_text<const MAX: usize>(
    value: String,
) -> Result<crate::types::NonEmptyText, TextBoundsError> {
    if value.len() > MAX {
        return Err(TextBoundsError::TooLong { length_bytes: value.len(), length_bytes_max: MAX });
    }
    crate::types::NonEmptyText::try_from(value).map_err(TextBoundsError::Text)
}

impl TryFrom<String> for ProofSecret {
    type Error = TextBoundsError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        bounded_text::<SECRET_BYTES_MAX>(value).map(Self)
    }
}

crate::types::sql::delegate_to_sql!(
    ProofSecret as crate::schema::sql_types::CashuProofSecret => Text,
    |value| value.as_str(),
);

crate::types::sql::delegate_from_sql!(
    ProofSecret as crate::schema::sql_types::CashuProofSecret => Text(String),
    try_from "a cashu_proof_secret that is invalid:",
);

#[derive(
    Debug, Clone, PartialEq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::CashuProofWitness)]
pub struct ProofWitness(crate::types::NonEmptyText);

impl ProofWitness {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0.into_string()
    }
}

impl TryFrom<String> for ProofWitness {
    type Error = TextBoundsError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        bounded_text::<WITNESS_BYTES_MAX>(value).map(Self)
    }
}

crate::types::sql::delegate_to_sql!(
    ProofWitness as crate::schema::sql_types::CashuProofWitness => Text,
    |value| &*value.0,
);

crate::types::sql::delegate_from_sql!(
    ProofWitness as crate::schema::sql_types::CashuProofWitness => Text(String),
    try_from "a cashu_proof_witness that is invalid:",
);

#[derive(Debug, Clone, PartialEq)]
pub struct HashedProofSecret {
    secret: ProofSecret,
    hashed_secret: cashu::Point,
}

impl HashedProofSecret {
    pub fn new(secret: ProofSecret) -> Result<Self, cashu::HashToCurveError> {
        let hashed_secret = cashu::hash_to_curve(secret.as_str().as_bytes())?;
        assert_eq!(hashed_secret.to_compressed_bytes()[0], 0x02);
        Ok(Self { secret, hashed_secret })
    }

    #[must_use]
    pub const fn secret(&self) -> &ProofSecret {
        &self.secret
    }

    #[must_use]
    pub const fn hashed_secret(&self) -> cashu::Point {
        self.hashed_secret
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProofState {
    Pending,
    Spent { at: time::OffsetDateTime, witness: Option<ProofWitness> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredProof {
    hashed_secret: cashu::Point,
    keyset_row_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    signature: cashu::Point,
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
    pub const fn amount(&self) -> crate::queries::Denomination {
        self.amount
    }

    #[must_use]
    pub const fn signature(&self) -> cashu::Point {
        self.signature
    }

    #[must_use]
    pub const fn melt_quote_id(&self) -> Option<crate::types::MeltQuoteId> {
        self.melt_quote_id
    }

    #[must_use]
    pub const fn seen_at(&self) -> time::OffsetDateTime {
        self.seen_at
    }

    #[must_use]
    pub const fn state(&self) -> &ProofState {
        &self.state
    }

    #[must_use]
    pub const fn request_digest(&self) -> Option<crate::queries::RequestDigest> {
        self.request_digest
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredProofState {
    hashed_secret: cashu::Point,
    state: ProofState,
}

impl StoredProofState {
    #[must_use]
    pub const fn hashed_secret(&self) -> cashu::Point {
        self.hashed_secret
    }

    #[must_use]
    pub const fn state(&self) -> &ProofState {
        &self.state
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proofs, check_for_backend(diesel::pg::Pg))]
struct StateRow {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    witness: Option<ProofWitness>,
    spent_at: Option<time::OffsetDateTime>,
}

impl StateRow {
    fn into_stored(self) -> StoredProofState {
        let Self { hashed_secret, witness, spent_at } = self;
        let hashed_secret = hashed_secret.0;
        assert_eq!(
            hashed_secret.to_compressed_bytes()[0],
            0x02,
            "SQL enforces proofs_hashed_secret_even_y"
        );
        let state = match spent_at {
            Some(at) => ProofState::Spent { at, witness },
            None => ProofState::Pending,
        };
        StoredProofState { hashed_secret, state }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proofs, check_for_backend(diesel::pg::Pg))]
struct Row {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    keyset_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    signature: crate::queries::cashu_types::StoredPoint,
    witness: Option<ProofWitness>,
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
        let hashed_secret = hashed_secret.0;
        assert_eq!(
            hashed_secret.to_compressed_bytes()[0],
            0x02,
            "SQL enforces proofs_hashed_secret_even_y"
        );
        let state = if let Some(at) = spent_at {
            assert!(at >= seen_at, "SQL enforces spent_at >= seen_at");
            ProofState::Spent { at, witness }
        } else {
            assert!(melt_quote_id.is_some(), "SQL enforces pending proof has melt_quote_id");
            ProofState::Pending
        };
        StoredProof {
            hashed_secret,
            keyset_row_id: keyset_id,
            amount,
            signature: signature.0,
            seen_at,
            melt_quote_id,
            request_digest,
            state,
        }
    }
}

#[cfg(feature = "testing")]
#[derive(Debug, Clone, PartialEq)]
pub struct AuditProof {
    pub hashed_secret: cashu::Point,
    pub keyset_row_id: crate::types::KeysetRowId,
    pub amount: crate::queries::Denomination,
    pub secret: ProofSecret,
    pub signature: cashu::Point,
    pub seen_at: time::OffsetDateTime,
    pub melt_quote_id: Option<crate::types::MeltQuoteId>,
    pub state: ProofState,
}

#[cfg(feature = "testing")]
#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proofs, check_for_backend(diesel::pg::Pg))]
struct AuditRow {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    keyset_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    secret: ProofSecret,
    signature: crate::queries::cashu_types::StoredPoint,
    witness: Option<ProofWitness>,
    seen_at: time::OffsetDateTime,
    spent_at: Option<time::OffsetDateTime>,
    melt_quote_id: Option<crate::types::MeltQuoteId>,
}

#[cfg(feature = "testing")]
impl AuditRow {
    fn into_audit(self) -> AuditProof {
        let Self {
            hashed_secret,
            keyset_id,
            amount,
            secret,
            signature,
            witness,
            seen_at,
            spent_at,
            melt_quote_id,
        } = self;
        let hashed_secret = hashed_secret.0;
        assert_eq!(
            hashed_secret.to_compressed_bytes()[0],
            0x02,
            "SQL enforces proofs_hashed_secret_even_y"
        );
        let state = if let Some(at) = spent_at {
            assert!(at >= seen_at, "SQL enforces spent_at >= seen_at");
            ProofState::Spent { at, witness }
        } else {
            assert!(melt_quote_id.is_some(), "SQL enforces pending proof has melt_quote_id");
            ProofState::Pending
        };
        AuditProof {
            hashed_secret,
            keyset_row_id: keyset_id,
            amount,
            secret,
            signature: signature.0,
            seen_at,
            melt_quote_id,
            state,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewSpentProof {
    pub secret: HashedProofSecret,
    pub keyset_row_id: crate::types::KeysetRowId,
    pub amount: crate::queries::Denomination,
    pub signature: cashu::Point,
    pub witness: Option<ProofWitness>,
}

type ProofsByHashedSecrets = diesel::dsl::Filter<
    crate::schema::proofs::table,
    diesel::dsl::EqAny<
        crate::schema::proofs::hashed_secret,
        Vec<crate::queries::cashu_types::StoredPoint>,
    >,
>;

fn states_by_hashed_secrets_query(
    stored: Vec<crate::queries::cashu_types::StoredPoint>,
) -> diesel::dsl::Select<ProofsByHashedSecrets, diesel::dsl::AsSelect<StateRow, diesel::pg::Pg>> {
    crate::schema::proofs::table
        .filter(crate::schema::proofs::hashed_secret.eq_any(stored))
        .select(StateRow::as_select())
}

pub async fn find_states_by_hashed_secrets(
    connection: &mut crate::ReadConnection<'_>,
    hashed_secrets: &crate::queries::BoundedBatch<cashu::Point, BATCH_MAX_USIZE>,
) -> Result<Vec<StoredProofState>, crate::Error> {
    if hashed_secrets.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<crate::queries::cashu_types::StoredPoint> =
        hashed_secrets.iter().copied().map(crate::queries::cashu_types::StoredPoint).collect();
    let rows: Vec<StateRow> =
        states_by_hashed_secrets_query(stored).load_at_most(connection, BATCH_MAX.get()).await?;
    assert!(
        rows.len() <= hashed_secrets.len(),
        "proofs primary key guarantees at most one row per queried hashed_secret"
    );
    Ok(rows.into_iter().map(StateRow::into_stored).collect())
}

pub async fn find_by_hashed_secrets(
    connection: &mut crate::ReadConnection<'_>,
    hashed_secrets: &crate::queries::BoundedBatch<cashu::Point, BATCH_MAX_USIZE>,
) -> Result<Vec<StoredProof>, crate::Error> {
    if hashed_secrets.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<crate::queries::cashu_types::StoredPoint> =
        hashed_secrets.iter().copied().map(crate::queries::cashu_types::StoredPoint).collect();
    let rows: Vec<Row> = crate::schema::proofs::table
        .filter(crate::schema::proofs::hashed_secret.eq_any(stored))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    assert!(
        rows.len() <= hashed_secrets.len(),
        "proofs primary key guarantees at most one row per queried hashed_secret"
    );
    Ok(rows.into_iter().map(Row::into_stored).collect())
}

#[cfg(feature = "testing")]
pub async fn list_for_audit(
    connection: &mut crate::ReadConnection<'_>,
    after: Option<cashu::Point>,
    size: std::num::NonZeroU16,
) -> Result<crate::Page<AuditProof>, crate::Error> {
    assert!(size <= BATCH_MAX, "audit page size {size} exceeds BATCH_MAX {BATCH_MAX}");
    let mut query = crate::schema::proofs::table
        .select(AuditRow::as_select())
        .order(crate::schema::proofs::hashed_secret.asc())
        .into_boxed();
    if let Some(after) = after {
        query = query.filter(
            crate::schema::proofs::hashed_secret
                .gt(crate::queries::cashu_types::StoredPoint(after)),
        );
    }
    let page: crate::Page<AuditRow> = query.load_page(connection, size).await?;
    Ok(page.map(AuditRow::into_audit))
}

#[cfg(feature = "testing")]
pub async fn any_spent(
    connection: &mut crate::ReadConnection<'_>,
    hashed_secrets: &crate::queries::NonEmptyBatch<cashu::Point, BATCH_MAX_USIZE>,
) -> Result<bool, crate::Error> {
    assert!(!hashed_secrets.is_empty());
    assert!(hashed_secrets.len() <= BATCH_MAX_USIZE);
    let stored: Vec<crate::queries::cashu_types::StoredPoint> = hashed_secrets
        .iter()
        .copied()
        .map(|hashed_secret| {
            assert_eq!(hashed_secret.to_compressed_bytes()[0], 0x02, "proofs_hashed_secret_even_y");
            crate::queries::cashu_types::StoredPoint(hashed_secret)
        })
        .collect();
    let spent = crate::schema::proofs::table
        .filter(crate::schema::proofs::hashed_secret.eq_any(stored))
        .filter(crate::schema::proofs::spent_at.is_not_null());
    diesel::select(diesel::dsl::exists(spent)).load_one(connection).await
}

pub async fn insert_spent(
    connection: &mut crate::WriteConnection<'_>,
    proofs: &crate::queries::NonEmptyBatch<NewSpentProof, BATCH_MAX_USIZE>,
    request_digest: Option<crate::queries::RequestDigest>,
) -> Result<(), crate::Error> {
    let expected = proofs.len();
    assert!(expected >= 1);
    assert!(expected <= BATCH_MAX_USIZE);
    let now = connection.now();
    let rows: Vec<_> = proofs
        .iter()
        .map(|proof| {
            let hashed_secret = proof.secret.hashed_secret();
            assert_eq!(hashed_secret.to_compressed_bytes()[0], 0x02);
            (
                crate::schema::proofs::hashed_secret
                    .eq(crate::queries::cashu_types::StoredPoint(hashed_secret)),
                crate::schema::proofs::keyset_id.eq(proof.keyset_row_id),
                crate::schema::proofs::amount.eq(proof.amount),
                crate::schema::proofs::secret.eq(proof.secret.secret()),
                crate::schema::proofs::signature
                    .eq(crate::queries::cashu_types::StoredPoint(proof.signature)),
                crate::schema::proofs::witness.eq(proof.witness.as_ref()),
                crate::schema::proofs::seen_at.eq(now),
                crate::schema::proofs::spent_at.eq(Some(now)),
                crate::schema::proofs::request_digest.eq(request_digest),
            )
        })
        .collect();
    assert_eq!(rows.len(), expected);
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
            let hashed_secret = proof.secret.hashed_secret();
            assert_eq!(hashed_secret.to_compressed_bytes()[0], 0x02);
            (
                crate::schema::proofs::hashed_secret
                    .eq(crate::queries::cashu_types::StoredPoint(hashed_secret)),
                crate::schema::proofs::keyset_id.eq(proof.keyset_row_id),
                crate::schema::proofs::amount.eq(proof.amount),
                crate::schema::proofs::secret.eq(proof.secret.secret()),
                crate::schema::proofs::signature
                    .eq(crate::queries::cashu_types::StoredPoint(proof.signature)),
                crate::schema::proofs::witness.eq(proof.witness.as_ref()),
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
        hashed_secrets.iter().copied().map(crate::queries::cashu_types::StoredPoint).collect();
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
            (row.hashed_secret.0, version)
        })
        .collect())
}

diesel::infix_operator!(
    PlusPositiveBigint,
    " + ",
    crate::schema::sql_types::PositiveBigint,
    backend: diesel::pg::Pg
);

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
    let one = crate::types::PositiveBigint::try_from(1)
        .unwrap_or_else(|_| unreachable!("1 is a positive bigint"));
    let expected = unique.len();
    let rows: Vec<_> = unique
        .into_iter()
        .map(|hashed_secret| {
            assert_eq!(
                hashed_secret.to_compressed_bytes()[0],
                0x02,
                "proof_state_versions hashed_secret must have even Y"
            );
            (
                crate::schema::proof_state_versions::hashed_secret
                    .eq(crate::queries::cashu_types::StoredPoint(hashed_secret)),
                crate::schema::proof_state_versions::state_version.eq(one),
            )
        })
        .collect();
    diesel::insert_into(crate::schema::proof_state_versions::table)
        .values(rows)
        .on_conflict(crate::schema::proof_state_versions::hashed_secret)
        .do_update()
        .set(crate::schema::proof_state_versions::state_version.eq(PlusPositiveBigint::new(
            crate::schema::proof_state_versions::state_version,
            one.into_sql::<crate::schema::sql_types::PositiveBigint>(),
        )))
        .execute_exact(connection, expected)
        .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn find_states_by_hashed_secrets_projects_only_state_columns() {
        let point = cashu::hash_to_curve(b"projection-regression-secret").unwrap();
        let query =
            super::states_by_hashed_secrets_query(vec![crate::queries::cashu_types::StoredPoint(
                point,
            )]);
        let sql = diesel::debug_query::<diesel::pg::Pg, _>(&query).to_string();
        assert!(sql.contains("\"proofs\".\"hashed_secret\""), "{sql}");
        assert!(sql.contains("\"proofs\".\"witness\""), "{sql}");
        assert!(sql.contains("\"proofs\".\"spent_at\""), "{sql}");
        for excluded in [
            "\"signature\"",
            "\"secret\"",
            "\"keyset_id\"",
            "\"amount\"",
            "\"seen_at\"",
            "\"melt_quote_id\"",
            "\"request_digest\"",
        ] {
            assert!(!sql.contains(excluded), "unexpected column {excluded} in SQL: {sql}");
        }
    }
}
