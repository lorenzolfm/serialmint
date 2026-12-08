use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const PRIMARY_KEY_CONSTRAINT: &str = "proofs_pkey";

pub const SECRET_BYTES_MAX: usize = 4096;

pub const WITNESS_BYTES_MAX: usize = 16384;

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
            return Err(TextBoundsError::TooLong {
                length_bytes: value.len(),
                length_bytes_max: SECRET_BYTES_MAX,
            });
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
            return Err(TextBoundsError::TooLong {
                length_bytes: value.len(),
                length_bytes_max: WITNESS_BYTES_MAX,
            });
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
    witness: Option<ProofWitness>,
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
    pub fn amount(&self) -> u64 {
        self.amount.get()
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
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::proofs, check_for_backend(diesel::pg::Pg))]
struct Row {
    hashed_secret: crate::queries::cashu_types::StoredPoint,
    keyset_id: crate::types::KeysetRowId,
    amount: crate::types::PositiveBigint,
    witness: Option<crate::types::NonEmptyText>,
    seen_at: time::OffsetDateTime,
    spent_at: Option<time::OffsetDateTime>,
}

impl Row {
    fn into_stored(self) -> StoredProof {
        let Self { hashed_secret, keyset_id, amount, witness, seen_at, spent_at } = self;
        let amount_u64 =
            u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let amount = crate::queries::Denomination::new(amount_u64)
            .unwrap_or_else(|error| unreachable!("SQL enforces power-of-two amount: {error}"));
        let state = match spent_at {
            Some(at) => {
                assert!(at >= seen_at, "SQL enforces spent_at >= seen_at");
                ProofState::Spent { at }
            },
            None => ProofState::Pending,
        };
        let witness = witness.map(|text| {
            ProofWitness::try_from(text.into_string())
                .unwrap_or_else(|error| unreachable!("SQL enforces witness length max: {error}"))
        });
        StoredProof {
            hashed_secret: hashed_secret.get(),
            keyset_row_id: keyset_id,
            amount,
            witness,
            seen_at,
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
    assert!(
        rows.len() <= hashed_secrets.len(),
        "proofs primary key guarantees at most one row per queried hashed_secret"
    );
    Ok(rows.into_iter().map(Row::into_stored).collect())
}

pub async fn insert_spent(
    connection: &mut crate::WriteConnection<'_>,
    proofs: &[NewSpentProof],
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
            )
        })
        .collect();
    diesel::insert_into(crate::schema::proofs::table)
        .values(rows)
        .execute_exact(connection, expected)
        .await
}
