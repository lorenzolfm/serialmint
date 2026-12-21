use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightningCursor {
    settle_index: std::num::NonZeroU64,
    moved_at: time::OffsetDateTime,
}

impl LightningCursor {
    #[must_use]
    pub const fn settle_index(&self) -> std::num::NonZeroU64 {
        self.settle_index
    }

    #[must_use]
    pub const fn moved_at(&self) -> time::OffsetDateTime {
        self.moved_at
    }
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::lightning_cursor, check_for_backend(diesel::pg::Pg))]
struct Row {
    settle_index: crate::types::PositiveBigint,
    moved_at: time::OffsetDateTime,
}

impl Row {
    fn into_cursor(self) -> LightningCursor {
        let raw = u64::try_from(*self.settle_index)
            .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let settle_index = std::num::NonZeroU64::new(raw)
            .unwrap_or_else(|| unreachable!("positive_bigint is positive"));
        LightningCursor { settle_index, moved_at: self.moved_at }
    }
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(
    table_name = crate::schema::lightning_settlement_sync,
    check_for_backend(diesel::pg::Pg)
)]
struct SyncRow {
    synced_at: time::OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum NodeBinding {
    Recorded,
    Matched,
    Mismatch { expected: cashu::Point },
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(
    table_name = crate::schema::lightning_node,
    check_for_backend(diesel::pg::Pg)
)]
struct NodeRow {
    identity_pubkey: crate::queries::cashu_types::StoredPoint,
}

pub async fn read_node(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Option<cashu::Point>, crate::Error> {
    let existing = crate::schema::lightning_node::table
        .find(crate::types::Tautology)
        .select(NodeRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(existing.map(|row| row.identity_pubkey.0))
}

pub async fn bind_node(
    connection: &mut crate::WriteConnection<'_>,
    identity_pubkey: cashu::Point,
) -> Result<NodeBinding, crate::Error> {
    if let Some(expected) = read_node(connection).await? {
        return Ok(if expected == identity_pubkey {
            NodeBinding::Matched
        } else {
            NodeBinding::Mismatch { expected }
        });
    }
    let stored = crate::queries::cashu_types::StoredPoint(identity_pubkey);
    let now = connection.now();
    diesel::insert_into(crate::schema::lightning_node::table)
        .values((
            crate::schema::lightning_node::id.eq(crate::types::Tautology),
            crate::schema::lightning_node::identity_pubkey.eq(stored),
            crate::schema::lightning_node::bound_at.eq(now),
        ))
        .execute_one(connection)
        .await?;
    Ok(NodeBinding::Recorded)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum CursorBootstrapState {
    AlreadySeeded(LightningCursor),
    EmptyWithoutUnpaidQuotes,
    EmptyWithUnpaidQuotes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum SeedCursorOutcome {
    Seeded { cursor: LightningCursor, synced_at: time::OffsetDateTime },
    SyncedEmptyHistory { synced_at: time::OffsetDateTime },
    AlreadySeeded,
    BlockedByUnpaidQuotes,
}

async fn has_unpaid_mint_quotes(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<bool, crate::Error> {
    let found: Option<crate::types::MintQuoteId> = crate::schema::mint_quotes::table
        .filter(crate::schema::mint_quotes::paid_at.is_null())
        .select(crate::schema::mint_quotes::id)
        .limit(1)
        .load_at_most_one(connection)
        .await?;
    Ok(found.is_some())
}

pub async fn inspect_bootstrap(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<CursorBootstrapState, crate::Error> {
    if let Some(cursor) = read(connection).await? {
        return Ok(CursorBootstrapState::AlreadySeeded(cursor));
    }
    if has_unpaid_mint_quotes(connection).await? {
        return Ok(CursorBootstrapState::EmptyWithUnpaidQuotes);
    }
    Ok(CursorBootstrapState::EmptyWithoutUnpaidQuotes)
}

pub async fn seed_if_empty(
    connection: &mut crate::WriteConnection<'_>,
    tip: Option<crate::types::PositiveBigint>,
) -> Result<SeedCursorOutcome, crate::Error> {
    if read(connection).await?.is_some() {
        return Ok(SeedCursorOutcome::AlreadySeeded);
    }
    if has_unpaid_mint_quotes(connection).await? {
        return Ok(SeedCursorOutcome::BlockedByUnpaidQuotes);
    }
    let now = connection.now();
    let Some(settle_index) = tip else {
        let synced_at = record_synced_at(connection, now.get()).await?;
        assert!(synced_at >= now.get());
        return Ok(SeedCursorOutcome::SyncedEmptyHistory { synced_at });
    };
    let inserted: Option<Row> = diesel::insert_into(crate::schema::lightning_cursor::table)
        .values((
            crate::schema::lightning_cursor::id.eq(crate::types::Tautology),
            crate::schema::lightning_cursor::settle_index.eq(settle_index),
            crate::schema::lightning_cursor::moved_at.eq(now),
        ))
        .on_conflict_do_nothing()
        .returning(Row::as_select())
        .get_at_most_one(connection)
        .await?;
    let Some(row) = inserted else {
        return Ok(SeedCursorOutcome::AlreadySeeded);
    };
    assert_eq!(*row.settle_index, *settle_index);
    assert_eq!(row.moved_at, now.get());
    let synced_at = record_synced_at(connection, now.get()).await?;
    assert!(synced_at >= now.get());
    Ok(SeedCursorOutcome::Seeded { cursor: row.into_cursor(), synced_at })
}

pub async fn read(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Option<LightningCursor>, crate::Error> {
    let row = crate::schema::lightning_cursor::table
        .find(crate::types::Tautology)
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(Row::into_cursor))
}

pub async fn advance(
    connection: &mut crate::WriteConnection<'_>,
    settle_index: crate::types::PositiveBigint,
) -> Result<LightningCursor, crate::Error> {
    let now = connection.now();
    let existing = crate::schema::lightning_cursor::table
        .find(crate::types::Tautology)
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    let Some(existing) = existing else {
        let row: Row = diesel::insert_into(crate::schema::lightning_cursor::table)
            .values((
                crate::schema::lightning_cursor::id.eq(crate::types::Tautology),
                crate::schema::lightning_cursor::settle_index.eq(settle_index),
                crate::schema::lightning_cursor::moved_at.eq(now),
            ))
            .on_conflict(crate::schema::lightning_cursor::id)
            .do_update()
            .set((
                crate::schema::lightning_cursor::settle_index.eq(greatest_positive_bigint(
                    crate::schema::lightning_cursor::settle_index,
                    diesel::upsert::excluded(crate::schema::lightning_cursor::settle_index),
                )),
                crate::schema::lightning_cursor::moved_at.eq(now),
            ))
            .returning(Row::as_select())
            .get_one(connection)
            .await?;
        assert!(*row.settle_index >= *settle_index);
        return Ok(row.into_cursor());
    };
    if *settle_index <= *existing.settle_index {
        return Ok(existing.into_cursor());
    }
    let target = crate::schema::lightning_cursor::table
        .find(crate::types::Tautology)
        .filter(crate::schema::lightning_cursor::settle_index.eq(existing.settle_index))
        .filter(crate::schema::lightning_cursor::settle_index.lt(settle_index));
    let row: Row = diesel::update(target)
        .set((
            crate::schema::lightning_cursor::settle_index.eq(settle_index),
            crate::schema::lightning_cursor::moved_at.eq(now),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    assert_eq!(*row.settle_index, *settle_index);
    assert!(*row.settle_index > *existing.settle_index);
    Ok(row.into_cursor())
}

pub async fn read_synced_at(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Option<time::OffsetDateTime>, crate::Error> {
    let row = crate::schema::lightning_settlement_sync::table
        .find(crate::types::Tautology)
        .select(SyncRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(|row| row.synced_at))
}

pub async fn record_synced_at(
    connection: &mut crate::WriteConnection<'_>,
    synced_at: time::OffsetDateTime,
) -> Result<time::OffsetDateTime, crate::Error> {
    let row: SyncRow = diesel::insert_into(crate::schema::lightning_settlement_sync::table)
        .values((
            crate::schema::lightning_settlement_sync::id.eq(crate::types::Tautology),
            crate::schema::lightning_settlement_sync::synced_at.eq(synced_at),
        ))
        .on_conflict(crate::schema::lightning_settlement_sync::id)
        .do_update()
        .set(crate::schema::lightning_settlement_sync::synced_at.eq(greatest_timestamptz(
            crate::schema::lightning_settlement_sync::synced_at,
            diesel::upsert::excluded(crate::schema::lightning_settlement_sync::synced_at),
        )))
        .returning(SyncRow::as_select())
        .get_one(connection)
        .await?;
    assert!(row.synced_at >= synced_at);
    Ok(row.synced_at)
}

#[diesel::declare_sql_function]
extern "SQL" {
    #[sql_name = "GREATEST"]
    fn greatest_positive_bigint(
        left: crate::schema::sql_types::PositiveBigint,
        right: crate::schema::sql_types::PositiveBigint,
    ) -> crate::schema::sql_types::PositiveBigint;

    #[sql_name = "GREATEST"]
    fn greatest_timestamptz(
        left: diesel::sql_types::Timestamptz,
        right: diesel::sql_types::Timestamptz,
    ) -> diesel::sql_types::Timestamptz;
}
