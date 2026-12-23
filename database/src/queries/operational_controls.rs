use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const MOTD_BYTES_MAX: usize = 1024;

const _: () = assert!(MOTD_BYTES_MAX > 0);

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::operational_controls::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::operational_controls::table>
    for crate::schema::admin_users::table
{
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotdError {
    Empty,
    TooLong { bytes: usize },
    Control,
}

impl std::fmt::Display for MotdError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("empty"),
            Self::TooLong { bytes } => {
                write!(formatter, "{bytes} bytes, and at most {MOTD_BYTES_MAX} are shown")
            },
            Self::Control => formatter.write_str("a control character, which a wallet can't show"),
        }
    }
}

impl std::error::Error for MotdError {}

#[derive(Debug, Clone, PartialEq)]
pub struct Motd(crate::types::NonEmptyText);

impl Eq for Motd {}

impl Motd {
    pub fn new(raw: String) -> Result<Self, MotdError> {
        if raw.is_empty() {
            return Err(MotdError::Empty);
        }
        if raw.len() > MOTD_BYTES_MAX {
            return Err(MotdError::TooLong { bytes: raw.len() });
        }
        if !raw.chars().all(|character| !character.is_control() || character == '\n') {
            return Err(MotdError::Control);
        }
        let text = crate::types::NonEmptyText::try_from(raw).unwrap_or_else(|error| {
            unreachable!("validated motd is non-empty without NUL: {error}")
        });
        assert!(!text.is_empty());
        assert!(text.len() <= MOTD_BYTES_MAX);
        Ok(Self(text))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        assert!(!self.0.is_empty());
        assert!(self.0.len() <= MOTD_BYTES_MAX);
        &self.0
    }
}

impl TryFrom<String> for Motd {
    type Error = MotdError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::new(raw)
    }
}

impl std::str::FromStr for Motd {
    type Err = MotdError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::new(raw.to_owned())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub mint_disabled: bool,
    pub melt_disabled: bool,
    pub motd: Option<Motd>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionedState {
    pub state_version: u64,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub state_version: u64,
    pub state: State,
    pub at: time::OffsetDateTime,
    pub by_public_id: crate::types::Uuidv7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Controls {
    NeverChanged,
    Changed(Change),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MotdPatch {
    Keep,
    Clear,
    Set(Motd),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub mint_disabled: Option<bool>,
    pub melt_disabled: Option<bool>,
    pub motd: MotdPatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum WriteOutcome {
    Changed(VersionedState),
    Unchanged(VersionedState),
}

impl WriteOutcome {
    #[must_use]
    pub const fn is_changed(&self) -> bool {
        matches!(self, Self::Changed(_))
    }

    #[must_use]
    pub fn into_versioned(self) -> VersionedState {
        match self {
            Self::Changed(versioned) | Self::Unchanged(versioned) => versioned,
        }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::operational_controls, check_for_backend(diesel::pg::Pg))]
struct StateRow {
    mint_disabled: bool,
    melt_disabled: bool,
    motd: Option<crate::types::NonEmptyText>,
    state_version: crate::types::PositiveBigint,
}

fn parse_stored_motd(motd: Option<crate::types::NonEmptyText>) -> Option<Motd> {
    motd.map(|text| {
        Motd::new(text.into_string()).unwrap_or_else(|error| {
            unreachable!("SQL enforces operational_controls_motd_bounds: {error}")
        })
    })
}

fn state_version_u64(version: crate::types::PositiveBigint) -> u64 {
    let parsed =
        u64::try_from(*version).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
    assert!(parsed >= 1);
    parsed
}

impl From<StateRow> for VersionedState {
    fn from(row: StateRow) -> Self {
        Self {
            state_version: state_version_u64(row.state_version),
            state: State {
                mint_disabled: row.mint_disabled,
                melt_disabled: row.melt_disabled,
                motd: parse_stored_motd(row.motd),
            },
        }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::operational_controls, check_for_backend(diesel::pg::Pg))]
struct JoinedRow {
    mint_disabled: bool,
    melt_disabled: bool,
    motd: Option<crate::types::NonEmptyText>,
    state_version: crate::types::PositiveBigint,
    changed_at: time::OffsetDateTime,
    #[diesel(select_expression = crate::schema::admin_users::public_id)]
    changed_by_public_id: crate::types::Uuidv7,
}

pub async fn current(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<VersionedState, crate::Error> {
    let found: Option<StateRow> = crate::schema::operational_controls::table
        .find(crate::types::Tautology)
        .select(StateRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(found.map_or_else(VersionedState::default, VersionedState::from))
}

pub async fn get(connection: &mut crate::ReadConnection<'_>) -> Result<Controls, crate::Error> {
    let found: Option<JoinedRow> = crate::schema::operational_controls::table
        .inner_join(crate::schema::admin_users::table)
        .filter(crate::schema::operational_controls::id.eq(crate::types::Tautology))
        .select(JoinedRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(match found {
        None => Controls::NeverChanged,
        Some(row) => Controls::Changed(Change {
            state_version: state_version_u64(row.state_version),
            state: State {
                mint_disabled: row.mint_disabled,
                melt_disabled: row.melt_disabled,
                motd: parse_stored_motd(row.motd),
            },
            at: row.changed_at,
            by_public_id: row.changed_by_public_id,
        }),
    })
}

fn positive_version(version: u64) -> crate::types::PositiveBigint {
    let signed = i64::try_from(version)
        .unwrap_or_else(|_| unreachable!("operational_controls state_version fits in i64"));
    crate::types::PositiveBigint::try_from(signed)
        .unwrap_or_else(|_| unreachable!("operational_controls state_version is positive"))
}

pub async fn update(
    connection: &mut crate::WriteConnection<'_>,
    patch: &Patch,
    by: crate::types::AdminUserId,
) -> Result<WriteOutcome, crate::Error> {
    let now = connection.now();
    let found: Option<StateRow> = crate::schema::operational_controls::table
        .find(crate::types::Tautology)
        .select(StateRow::as_select())
        .load_at_most_one(connection)
        .await?;
    let existing = found.map(VersionedState::from);
    let current = existing.as_ref().map_or_else(State::default, |row| row.state.clone());
    let next_motd = match &patch.motd {
        MotdPatch::Keep => current.motd.clone(),
        MotdPatch::Clear => None,
        MotdPatch::Set(motd) => Some(motd.clone()),
    };
    let next = State {
        mint_disabled: patch.mint_disabled.unwrap_or(current.mint_disabled),
        melt_disabled: patch.melt_disabled.unwrap_or(current.melt_disabled),
        motd: next_motd,
    };
    if next == current {
        let state_version = existing.map_or(0, |row| row.state_version);
        return Ok(WriteOutcome::Unchanged(VersionedState { state_version, state: current }));
    }
    let next_version = match &existing {
        None => 1,
        Some(row) => row
            .state_version
            .checked_add(1)
            .unwrap_or_else(|| unreachable!("operational_controls state_version fits in u64")),
    };
    let stored_next = positive_version(next_version);
    let changed = (
        crate::schema::operational_controls::mint_disabled.eq(next.mint_disabled),
        crate::schema::operational_controls::melt_disabled.eq(next.melt_disabled),
        crate::schema::operational_controls::motd.eq(next.motd.as_ref().map(|motd| &motd.0)),
        crate::schema::operational_controls::state_version.eq(stored_next),
        crate::schema::operational_controls::changed_at.eq(now),
        crate::schema::operational_controls::changed_by_admin_user_id.eq(by),
    );
    match existing {
        None => {
            assert_eq!(next_version, 1);
            diesel::insert_into(crate::schema::operational_controls::table)
                .values((
                    crate::schema::operational_controls::id.eq(crate::types::Tautology),
                    changed,
                ))
                .execute_one(connection)
                .await?;
        },
        Some(row) => {
            assert_eq!(next_version, row.state_version + 1);
            let stored_expected = positive_version(row.state_version);
            diesel::update(
                crate::schema::operational_controls::table
                    .find(crate::types::Tautology)
                    .filter(crate::schema::operational_controls::state_version.eq(stored_expected)),
            )
            .set(changed)
            .execute_one(connection)
            .await?;
        },
    }
    Ok(WriteOutcome::Changed(VersionedState { state_version: next_version, state: next }))
}

#[cfg(feature = "testing")]
pub async fn set(
    connection: &mut crate::WriteConnection<'_>,
    state: &State,
    by: crate::types::AdminUserId,
) -> Result<WriteOutcome, crate::Error> {
    let motd = match &state.motd {
        None => MotdPatch::Clear,
        Some(motd) => MotdPatch::Set(motd.clone()),
    };
    let patch = Patch {
        mint_disabled: Some(state.mint_disabled),
        melt_disabled: Some(state.melt_disabled),
        motd,
    };
    update(connection, &patch, by).await
}
