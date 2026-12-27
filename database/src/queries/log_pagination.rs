use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const PAGE_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const PAGE_ROWS_DEFAULT: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

const NANOSECONDS_PER_MICROSECOND: u32 = 1_000;

const _: () = assert!(PAGE_ROWS_DEFAULT.get() <= PAGE_ROWS_MAX.get());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSizeOutOfRange;

impl std::fmt::Display for PageSizeOutOfRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "must be between 1 and {PAGE_ROWS_MAX}")
    }
}

impl std::error::Error for PageSizeOutOfRange {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PageSize(std::num::NonZeroU16);

impl PageSize {
    pub const DEFAULT: Self = Self(PAGE_ROWS_DEFAULT);

    pub const MAX: Self = Self(PAGE_ROWS_MAX);

    pub fn new(value: u32) -> Result<Self, PageSizeOutOfRange> {
        let Ok(narrow) = u16::try_from(value) else {
            return Err(PageSizeOutOfRange);
        };
        let Some(non_zero) = std::num::NonZeroU16::new(narrow) else {
            return Err(PageSizeOutOfRange);
        };
        if non_zero > PAGE_ROWS_MAX {
            return Err(PageSizeOutOfRange);
        }
        Ok(Self(non_zero))
    }

    #[must_use]
    pub const fn get(self) -> std::num::NonZeroU16 {
        assert!(self.0.get() <= PAGE_ROWS_MAX.get());
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order<Id> {
    Asc { after: Option<Id> },
    Desc { before: Option<Id> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimeRange {
    from: Option<time::OffsetDateTime>,
    to: Option<time::OffsetDateTime>,
}

impl TimeRange {
    #[must_use]
    pub fn new(
        from: Option<time::OffsetDateTime>,
        to: Option<time::OffsetDateTime>,
    ) -> Option<Self> {
        if let (Some(start), Some(end)) = (from, to)
            && start > end
        {
            return None;
        }
        Some(Self { from, to })
    }

    #[must_use]
    pub const fn from(self) -> Option<time::OffsetDateTime> {
        self.from
    }

    #[must_use]
    pub const fn to(self) -> Option<time::OffsetDateTime> {
        self.to
    }
}

fn microsecond_floor(at: time::OffsetDateTime) -> time::OffsetDateTime {
    let remainder = at.nanosecond() % NANOSECONDS_PER_MICROSECOND;
    let floored = at - time::Duration::nanoseconds(i64::from(remainder));
    assert_eq!(floored.nanosecond() % NANOSECONDS_PER_MICROSECOND, 0);
    assert!(floored <= at);
    assert!(at - floored < time::Duration::MICROSECOND);
    floored
}

#[derive(Debug, Clone, Copy, diesel::expression::ValidGrouping)]
struct PlannedForItsValues;

impl diesel::expression::Expression for PlannedForItsValues {
    type SqlType = diesel::sql_types::Bool;
}

impl<Source> diesel::expression::AppearsOnTable<Source> for PlannedForItsValues {}

impl<Source> diesel::expression::SelectableExpression<Source> for PlannedForItsValues {}

impl diesel::query_builder::QueryId for PlannedForItsValues {
    type QueryId = ();

    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::QueryFragment<diesel::pg::Pg> for PlannedForItsValues {
    fn walk_ast<'query>(
        &'query self,
        mut out: diesel::query_builder::AstPass<'_, 'query, diesel::pg::Pg>,
    ) -> diesel::result::QueryResult<()> {
        out.unsafe_to_cache_prepared();
        out.push_sql("TRUE");
        Ok(())
    }
}

type NeverAggregate = diesel::expression::is_aggregate::Never;

pub(crate) trait PaginationKey:
    diesel::expression::Expression<SqlType = diesel::sql_types::BigInt> + Copy + Send
{
    type Id: diesel::expression::AsExpression<diesel::sql_types::BigInt> + Copy + Ord;
}

impl PaginationKey for crate::schema::admin_logs::id {
    type Id = crate::types::AdminLogId;
}

impl PaginationKey for crate::schema::mcp_calls::id {
    type Id = crate::types::McpCallId;
}

pub(crate) trait PaginationTimestamp:
    diesel::expression::Expression<SqlType = diesel::sql_types::Timestamptz> + Copy + Send
{
}

impl PaginationTimestamp for crate::schema::admin_logs::at {}

impl PaginationTimestamp for crate::schema::mcp_calls::at {}

pub(crate) fn apply_order<'a, SqlType, From, IdColumn>(
    query: diesel::query_builder::BoxedSelectStatement<
        'a,
        SqlType,
        diesel::query_builder::FromClause<From>,
        diesel::pg::Pg,
    >,
    id_column: IdColumn,
    order: Order<IdColumn::Id>,
) -> diesel::query_builder::BoxedSelectStatement<
    'a,
    SqlType,
    diesel::query_builder::FromClause<From>,
    diesel::pg::Pg,
>
where
    From: diesel::query_source::QuerySource,
    IdColumn: PaginationKey
        + diesel::expression::AppearsOnTable<From>
        + diesel::expression::ValidGrouping<(), IsAggregate = diesel::expression::is_aggregate::No>
        + diesel::query_builder::QueryFragment<diesel::pg::Pg>
        + diesel::query_builder::QueryId
        + 'a,
    IdColumn::Id: 'a,
    <IdColumn::Id as diesel::expression::AsExpression<diesel::sql_types::BigInt>>::Expression:
        diesel::expression::AppearsOnTable<From>
            + diesel::expression::ValidGrouping<(), IsAggregate = NeverAggregate>
            + diesel::query_builder::QueryFragment<diesel::pg::Pg>
            + diesel::query_builder::QueryId
            + Send
            + 'a,
{
    let mut query = query.filter(PlannedForItsValues);
    match order {
        Order::Asc { after } => {
            query = query.order(id_column.asc());
            if let Some(id) = after {
                query = query.filter(id_column.gt(id));
            }
        },
        Order::Desc { before } => {
            query = query.order(id_column.desc());
            if let Some(id) = before {
                query = query.filter(id_column.lt(id));
            }
        },
    }
    query
}

pub(crate) fn apply_time_range<'a, SqlType, From, AtColumn>(
    mut query: diesel::query_builder::BoxedSelectStatement<
        'a,
        SqlType,
        diesel::query_builder::FromClause<From>,
        diesel::pg::Pg,
    >,
    at_column: AtColumn,
    time_range: TimeRange,
) -> diesel::query_builder::BoxedSelectStatement<
    'a,
    SqlType,
    diesel::query_builder::FromClause<From>,
    diesel::pg::Pg,
>
where
    From: diesel::query_source::QuerySource,
    AtColumn: PaginationTimestamp
        + diesel::expression::AppearsOnTable<From>
        + diesel::expression::ValidGrouping<(), IsAggregate = diesel::expression::is_aggregate::No>
        + diesel::query_builder::QueryFragment<diesel::pg::Pg>
        + diesel::query_builder::QueryId
        + 'a,
{
    assert!(time_range.from.zip(time_range.to).is_none_or(|(from, to)| from <= to));
    if let Some(from) = time_range.from {
        let floor = microsecond_floor(from);
        query = if from == floor {
            query.filter(at_column.ge(from))
        } else {
            query.filter(at_column.gt(floor))
        };
    }
    if let Some(to) = time_range.to {
        query = query.filter(at_column.le(microsecond_floor(to)));
    }
    query
}

pub(crate) fn check_page_invariants<Row, Id, F>(
    rows: &[Row],
    has_more: bool,
    order: Order<Id>,
    page_size: PageSize,
    time_range: TimeRange,
    id_and_at: F,
) where
    Id: Copy + Ord,
    F: Fn(&Row) -> (Id, time::OffsetDateTime),
{
    let page_rows_max = usize::from(page_size.get().get());
    assert!(page_rows_max <= usize::from(PAGE_ROWS_MAX.get()));
    assert!(rows.len() <= page_rows_max);
    if has_more {
        assert_eq!(rows.len(), page_rows_max);
    }
    assert!(time_range.from.zip(time_range.to).is_none_or(|(from, to)| from <= to));
    let mut previous = match order {
        Order::Asc { after } => after,
        Order::Desc { before } => before,
    };
    for row in rows {
        let (row_id, at) = id_and_at(row);
        if let Some(id) = previous {
            match order {
                Order::Asc { .. } => assert!(row_id > id),
                Order::Desc { .. } => assert!(row_id < id),
            }
        }
        assert!(time_range.from.is_none_or(|from| at >= from));
        assert!(time_range.to.is_none_or(|to| at <= to));
        previous = Some(row_id);
    }
}

#[cfg(test)]
mod tests {
    use diesel::query_dsl::QueryDsl as _;

    fn timestamp(unix_seconds: i64) -> time::OffsetDateTime {
        time::OffsetDateTime::from_unix_timestamp(unix_seconds).unwrap()
    }

    fn page_row(id: i64, unix_seconds: i64) -> (i64, time::OffsetDateTime) {
        (id, timestamp(unix_seconds))
    }

    #[test]
    fn page_size_accepts_only_values_within_bounds() {
        assert_eq!(super::PageSize::new(0), Err(super::PageSizeOutOfRange));
        assert_eq!(super::PageSize::new(1).unwrap().get().get(), 1);
        assert_eq!(super::PageSize::new(50).unwrap(), super::PageSize::DEFAULT);
        assert_eq!(super::PageSize::new(100).unwrap(), super::PageSize::MAX);
        assert_eq!(super::PageSize::new(101), Err(super::PageSizeOutOfRange));
        assert_eq!(super::PageSize::new(u32::from(u16::MAX) + 1), Err(super::PageSizeOutOfRange),);
        assert_eq!(super::PageSizeOutOfRange.to_string(), "must be between 1 and 100");
    }

    #[test]
    fn time_range_and_microsecond_floor_enforce_bounds() {
        let t1 = timestamp(1_700_000_010);
        let t2 = timestamp(1_700_000_020);
        assert_eq!(super::TimeRange::new(Some(t2), Some(t1)), None);
        let equal = super::TimeRange::new(Some(t1), Some(t1)).unwrap();
        assert_eq!(equal.from(), Some(t1));
        assert_eq!(equal.to(), Some(t1));
        let ordered = super::TimeRange::new(Some(t1), Some(t2)).unwrap();
        assert_eq!(ordered.from(), Some(t1));
        assert_eq!(ordered.to(), Some(t2));
        let sub_us = t1 + time::Duration::nanoseconds(1_456);
        assert_eq!(super::microsecond_floor(sub_us), t1 + time::Duration::microseconds(1));
        assert_eq!(super::microsecond_floor(t1), t1);
        let pre_epoch = timestamp(-1) + time::Duration::nanoseconds(456);
        assert_eq!(super::microsecond_floor(pre_epoch), timestamp(-1));
    }

    #[test]
    fn apply_order_and_time_range_emit_expected_sql() {
        let base =
            crate::schema::admin_logs::table.select(crate::schema::admin_logs::id).into_boxed();
        let ordered = super::apply_order(
            base,
            crate::schema::admin_logs::id,
            super::Order::Asc { after: Some(crate::types::AdminLogId::from_positive(7).unwrap()) },
        );
        let from = timestamp(1_700_000_010) + time::Duration::nanoseconds(500);
        let to = timestamp(1_700_000_020) + time::Duration::nanoseconds(750);
        let filtered = super::apply_time_range(
            ordered,
            crate::schema::admin_logs::at,
            super::TimeRange::new(Some(from), Some(to)).unwrap(),
        );
        assert_eq!(
            diesel::query_builder::QueryFragment::<diesel::pg::Pg>::is_safe_to_cache_prepared(
                &filtered,
                &diesel::pg::Pg,
            ),
            Ok(false),
        );
        let sql = diesel::debug_query::<diesel::pg::Pg, _>(&filtered).to_string();
        assert!(sql.contains("TRUE"), "{sql}");
        assert!(sql.contains("ORDER BY \"admin_logs\".\"id\" ASC"), "{sql}");
        assert!(sql.contains("\"admin_logs\".\"id\" > $"), "{sql}");
        assert!(sql.contains("\"admin_logs\".\"at\" > $"), "{sql}");
        assert!(sql.contains("\"admin_logs\".\"at\" <= $"), "{sql}");
        assert!(
            sql.contains(&format!("{:?}", timestamp(1_700_000_010))),
            "expected floored from bind in SQL: {sql}",
        );
        assert!(
            sql.contains(&format!("{:?}", timestamp(1_700_000_020))),
            "expected floored to bind in SQL: {sql}",
        );

        let exact_base =
            crate::schema::admin_logs::table.select(crate::schema::admin_logs::id).into_boxed();
        let desc = super::apply_order(
            exact_base,
            crate::schema::admin_logs::id,
            super::Order::Desc {
                before: Some(crate::types::AdminLogId::from_positive(9).unwrap()),
            },
        );
        let exact = super::apply_time_range(
            desc,
            crate::schema::admin_logs::at,
            super::TimeRange::new(Some(timestamp(1_700_000_010)), None).unwrap(),
        );
        let exact_sql = diesel::debug_query::<diesel::pg::Pg, _>(&exact).to_string();
        assert!(exact_sql.contains("ORDER BY \"admin_logs\".\"id\" DESC"), "{exact_sql}");
        assert!(exact_sql.contains("\"admin_logs\".\"id\" < $"), "{exact_sql}");
        assert!(exact_sql.contains("\"admin_logs\".\"at\" >= $"), "{exact_sql}");

        let unbounded_asc = super::apply_order(
            crate::schema::admin_logs::table.select(crate::schema::admin_logs::id).into_boxed(),
            crate::schema::admin_logs::id,
            super::Order::Asc { after: None },
        );
        let unbounded_asc_sql =
            diesel::debug_query::<diesel::pg::Pg, _>(&unbounded_asc).to_string();
        assert!(
            unbounded_asc_sql.contains("ORDER BY \"admin_logs\".\"id\" ASC"),
            "{unbounded_asc_sql}",
        );
        assert!(!unbounded_asc_sql.contains("\"admin_logs\".\"id\" >"), "{unbounded_asc_sql}");

        let unbounded_desc = super::apply_order(
            crate::schema::admin_logs::table.select(crate::schema::admin_logs::id).into_boxed(),
            crate::schema::admin_logs::id,
            super::Order::Desc { before: None },
        );
        let unbounded_desc_sql =
            diesel::debug_query::<diesel::pg::Pg, _>(&unbounded_desc).to_string();
        assert!(
            unbounded_desc_sql.contains("ORDER BY \"admin_logs\".\"id\" DESC"),
            "{unbounded_desc_sql}",
        );
        assert!(!unbounded_desc_sql.contains("\"admin_logs\".\"id\" <"), "{unbounded_desc_sql}");
    }

    #[test]
    #[should_panic(expected = "from <= to")]
    fn apply_time_range_rejects_inverted_range() {
        let query =
            crate::schema::admin_logs::table.select(crate::schema::admin_logs::id).into_boxed();
        let inverted = super::TimeRange {
            from: Some(timestamp(1_700_000_020)),
            to: Some(timestamp(1_700_000_010)),
        };
        let _ = super::apply_time_range(query, crate::schema::admin_logs::at, inverted);
    }

    #[test]
    fn check_page_invariants_accepts_valid_asc_and_desc_pages() {
        let asc_rows = [page_row(2, 1_700_000_010), page_row(3, 1_700_000_020)];
        let range =
            super::TimeRange::new(Some(timestamp(1_700_000_010)), Some(timestamp(1_700_000_020)))
                .unwrap();
        super::check_page_invariants(
            &asc_rows,
            true,
            super::Order::Asc { after: Some(1) },
            super::PageSize::new(2).unwrap(),
            range,
            |row| *row,
        );

        let desc_rows = [page_row(3, 1_700_000_020), page_row(2, 1_700_000_010)];
        super::check_page_invariants(
            &desc_rows,
            false,
            super::Order::Desc { before: Some(4) },
            super::PageSize::new(2).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "rows.len() <= page_rows_max")]
    fn check_page_invariants_rejects_rows_exceeding_page_size() {
        let rows = [page_row(1, 1_700_000_010), page_row(2, 1_700_000_020)];
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Asc { after: None },
            super::PageSize::new(1).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "assertion `left == right` failed")]
    fn check_page_invariants_rejects_more_after_on_short_page() {
        let rows = [page_row(1, 1_700_000_010)];
        super::check_page_invariants(
            &rows,
            true,
            super::Order::Asc { after: None },
            super::PageSize::new(2).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "from <= to")]
    fn check_page_invariants_rejects_inverted_time_range() {
        let rows = [page_row(1, 1_700_000_015)];
        let inverted = super::TimeRange {
            from: Some(timestamp(1_700_000_020)),
            to: Some(timestamp(1_700_000_010)),
        };
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Asc { after: None },
            super::PageSize::new(1).unwrap(),
            inverted,
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "row_id > id")]
    fn check_page_invariants_rejects_non_ascending_ids() {
        let rows = [page_row(2, 1_700_000_010), page_row(2, 1_700_000_020)];
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Asc { after: None },
            super::PageSize::new(2).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "row_id < id")]
    fn check_page_invariants_rejects_non_descending_ids() {
        let rows = [page_row(2, 1_700_000_010), page_row(3, 1_700_000_020)];
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Desc { before: None },
            super::PageSize::new(2).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "row_id > id")]
    fn check_page_invariants_rejects_row_not_after_asc_cursor() {
        let rows = [page_row(5, 1_700_000_010)];
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Asc { after: Some(5) },
            super::PageSize::new(1).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "row_id < id")]
    fn check_page_invariants_rejects_row_not_before_desc_cursor() {
        let rows = [page_row(5, 1_700_000_010)];
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Desc { before: Some(5) },
            super::PageSize::new(1).unwrap(),
            super::TimeRange::default(),
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "at >= from")]
    fn check_page_invariants_rejects_timestamp_before_from() {
        let rows = [page_row(1, 1_700_000_009)];
        let range = super::TimeRange::new(Some(timestamp(1_700_000_010)), None).unwrap();
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Asc { after: None },
            super::PageSize::new(1).unwrap(),
            range,
            |row| *row,
        );
    }

    #[test]
    #[should_panic(expected = "at <= to")]
    fn check_page_invariants_rejects_timestamp_after_to() {
        let rows = [page_row(1, 1_700_000_021)];
        let range = super::TimeRange::new(None, Some(timestamp(1_700_000_020))).unwrap();
        super::check_page_invariants(
            &rows,
            false,
            super::Order::Asc { after: None },
            super::PageSize::new(1).unwrap(),
            range,
            |row| *row,
        );
    }
}
