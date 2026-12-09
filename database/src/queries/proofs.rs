use crate::Run as _;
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

impl TryFrom<String> for ProofSecret {
    type Error = TextBoundsError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > SECRET_BYTES_MAX {
            return Err(TextBoundsError::TooLong {
                length_bytes: value.len(),
                length_bytes_max: SECRET_BYTES_MAX,
            });
        }
        crate::types::NonEmptyText::try_from(value).map(Self).map_err(TextBoundsError::Text)
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuProofSecret, diesel::pg::Pg>
    for ProofSecret
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Text, diesel::pg::Pg>::to_sql(
            self.as_str(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::CashuProofSecret, diesel::pg::Pg>
    for ProofSecret
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let text: String =
            diesel::deserialize::FromSql::<diesel::sql_types::Text, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        Self::try_from(text)
            .map_err(|error| format!("a cashu_proof_secret that is invalid: {error}").into())
    }
}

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
        if value.len() > WITNESS_BYTES_MAX {
            return Err(TextBoundsError::TooLong {
                length_bytes: value.len(),
                length_bytes_max: WITNESS_BYTES_MAX,
            });
        }
        crate::types::NonEmptyText::try_from(value).map(Self).map_err(TextBoundsError::Text)
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::CashuProofWitness, diesel::pg::Pg>
    for ProofWitness
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Text, diesel::pg::Pg>::to_sql(
            self.as_str(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::CashuProofWitness, diesel::pg::Pg>
    for ProofWitness
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let text: String =
            diesel::deserialize::FromSql::<diesel::sql_types::Text, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        Self::try_from(text)
            .map_err(|error| format!("a cashu_proof_witness that is invalid: {error}").into())
    }
}

#[derive(Clone, PartialEq)]
pub struct HashedProofSecret {
    secret: ProofSecret,
    hashed_secret: cashu::Point,
}

impl std::fmt::Debug for HashedProofSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HashedProofSecret")
            .field("secret", &self.secret)
            .field("hashed_secret", &self.hashed_secret)
            .finish()
    }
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
    seen_at: time::OffsetDateTime,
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
    pub const fn state(&self) -> &ProofState {
        &self.state
    }

    #[must_use]
    pub const fn seen_at(&self) -> time::OffsetDateTime {
        self.seen_at
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proofs, check_for_backend(diesel::pg::Pg))]
struct Row {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    keyset_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    witness: Option<ProofWitness>,
    seen_at: time::OffsetDateTime,
    spent_at: Option<time::OffsetDateTime>,
}

impl Row {
    fn into_stored(self) -> StoredProof {
        let Self { hashed_secret, keyset_id, amount, witness, seen_at, spent_at } = self;
        let hashed_secret = hashed_secret.get();
        assert_eq!(
            hashed_secret.to_compressed_bytes()[0],
            0x02,
            "SQL enforces proofs_hashed_secret_even_y"
        );
        let state = match spent_at {
            Some(at) => {
                assert!(at >= seen_at, "SQL enforces spent_at >= seen_at");
                ProofState::Spent { at, witness }
            },
            None => ProofState::Pending,
        };
        StoredProof { hashed_secret, keyset_row_id: keyset_id, amount, seen_at, state }
    }
}

#[cfg(feature = "testing")]
#[derive(Debug, Clone, PartialEq)]
pub struct AuditProof {
    hashed_secret: cashu::Point,
    keyset_row_id: crate::types::KeysetRowId,
    amount: crate::queries::Denomination,
    secret: ProofSecret,
    signature: cashu::Point,
    seen_at: time::OffsetDateTime,
    state: ProofState,
}

#[cfg(feature = "testing")]
impl AuditProof {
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
    pub const fn secret(&self) -> &ProofSecret {
        &self.secret
    }

    #[must_use]
    pub const fn signature(&self) -> cashu::Point {
        self.signature
    }

    #[must_use]
    pub const fn seen_at(&self) -> time::OffsetDateTime {
        self.seen_at
    }

    #[must_use]
    pub const fn state(&self) -> &ProofState {
        &self.state
    }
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
        } = self;
        let hashed_secret = hashed_secret.get();
        assert_eq!(
            hashed_secret.to_compressed_bytes()[0],
            0x02,
            "SQL enforces proofs_hashed_secret_even_y"
        );
        let state = match spent_at {
            Some(at) => {
                assert!(at >= seen_at, "SQL enforces spent_at >= seen_at");
                ProofState::Spent { at, witness }
            },
            None => ProofState::Pending,
        };
        AuditProof {
            hashed_secret,
            keyset_row_id: keyset_id,
            amount,
            secret,
            signature: signature.get(),
            seen_at,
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

pub async fn find_by_hashed_secrets(
    connection: &mut crate::ReadConnection<'_>,
    hashed_secrets: &crate::queries::BoundedBatch<cashu::Point, BATCH_MAX_USIZE>,
) -> Result<Vec<StoredProof>, crate::Error> {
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
                .gt(crate::queries::cashu_types::StoredPoint::new(after)),
        );
    }
    let page: crate::Page<AuditRow> = query.load_page(connection, size).await?;
    Ok(page.map(AuditRow::into_audit))
}

pub async fn insert_spent(
    connection: &mut crate::WriteConnection<'_>,
    proofs: &crate::queries::NonEmptyBatch<NewSpentProof, BATCH_MAX_USIZE>,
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
                    .eq(crate::queries::cashu_types::StoredPoint::new(hashed_secret)),
                crate::schema::proofs::keyset_id.eq(proof.keyset_row_id),
                crate::schema::proofs::amount.eq(proof.amount),
                crate::schema::proofs::secret.eq(proof.secret.secret()),
                crate::schema::proofs::signature
                    .eq(crate::queries::cashu_types::StoredPoint::new(proof.signature)),
                crate::schema::proofs::witness.eq(proof.witness.as_ref()),
                crate::schema::proofs::seen_at.eq(now),
                crate::schema::proofs::spent_at.eq(Some(now)),
            )
        })
        .collect();
    assert_eq!(rows.len(), expected);
    diesel::insert_into(crate::schema::proofs::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}
