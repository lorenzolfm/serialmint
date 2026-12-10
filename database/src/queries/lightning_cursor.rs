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
    if let Some(row) = inserted {
        assert_eq!(*row.settle_index, *settle_index);
        return Ok(row.into_cursor());
    }
    let existing = crate::schema::lightning_cursor::table
        .find(crate::types::Tautology)
        .select(Row::as_select())
        .load_one(connection)
        .await?;
    if *settle_index <= *existing.settle_index {
        return Ok(existing.into_cursor());
    }
    let target = crate::schema::lightning_cursor::table
        .find(crate::types::Tautology)
        .filter(crate::schema::lightning_cursor::settle_index.eq(existing.settle_index));
    let row: Row = diesel::update(target)
        .set((
            crate::schema::lightning_cursor::settle_index.eq(settle_index),
            crate::schema::lightning_cursor::moved_at.eq(now),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    assert!(*row.settle_index >= *settle_index);
    assert!(*row.settle_index > *existing.settle_index);
    Ok(row.into_cursor())
}
