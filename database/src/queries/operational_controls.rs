use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::operational_controls::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::operational_controls::table>
    for crate::schema::admin_users::table
{
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub mint_disabled: bool,
    pub melt_disabled: bool,
    pub motd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub state: State,
    pub at: time::OffsetDateTime,
    pub by_public_id: crate::types::Uuidv7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Controls {
    NeverChanged,
    Changed(Change),
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::operational_controls, check_for_backend(diesel::pg::Pg))]
struct StateRow {
    mint_disabled: bool,
    melt_disabled: bool,
    motd: Option<String>,
}

impl From<StateRow> for State {
    fn from(row: StateRow) -> Self {
        Self { mint_disabled: row.mint_disabled, melt_disabled: row.melt_disabled, motd: row.motd }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::operational_controls, check_for_backend(diesel::pg::Pg))]
struct JoinedRow {
    mint_disabled: bool,
    melt_disabled: bool,
    motd: Option<String>,
    changed_at: time::OffsetDateTime,
    #[diesel(select_expression = crate::schema::admin_users::public_id)]
    changed_by_public_id: crate::types::Uuidv7,
}

pub async fn current(connection: &mut crate::ReadConnection<'_>) -> Result<State, crate::Error> {
    let found: Option<StateRow> = crate::schema::operational_controls::table
        .find(crate::types::Tautology)
        .select(StateRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(found.map_or_else(State::default, State::from))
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
            state: State {
                mint_disabled: row.mint_disabled,
                melt_disabled: row.melt_disabled,
                motd: row.motd,
            },
            at: row.changed_at,
            by_public_id: row.changed_by_public_id,
        }),
    })
}

pub async fn set(
    connection: &mut crate::WriteConnection<'_>,
    state: &State,
    by: crate::types::AdminUserId,
) -> Result<bool, crate::Error> {
    let now = connection.now();
    let found: Option<StateRow> = crate::schema::operational_controls::table
        .find(crate::types::Tautology)
        .select(StateRow::as_select())
        .load_at_most_one(connection)
        .await?;
    let existing = found.as_ref().map(|row| State {
        mint_disabled: row.mint_disabled,
        melt_disabled: row.melt_disabled,
        motd: row.motd.clone(),
    });
    if existing.as_ref().map_or_else(|| *state == State::default(), |current| current == state) {
        return Ok(false);
    }
    let changed = (
        crate::schema::operational_controls::mint_disabled.eq(state.mint_disabled),
        crate::schema::operational_controls::melt_disabled.eq(state.melt_disabled),
        crate::schema::operational_controls::motd.eq(state.motd.as_deref()),
        crate::schema::operational_controls::changed_at.eq(now),
        crate::schema::operational_controls::changed_by_admin_user_id.eq(by),
    );
    match found {
        None => {
            diesel::insert_into(crate::schema::operational_controls::table)
                .values((
                    crate::schema::operational_controls::id.eq(crate::types::Tautology),
                    changed,
                ))
                .execute_one(connection)
                .await?;
        },
        Some(_) => {
            diesel::update(
                crate::schema::operational_controls::table.find(crate::types::Tautology),
            )
            .set(changed)
            .execute_one(connection)
            .await?;
        },
    }
    Ok(true)
}
