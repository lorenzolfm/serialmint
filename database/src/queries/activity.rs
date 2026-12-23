use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const DAYS: std::num::NonZeroU8 = std::num::NonZeroU8::new(30).unwrap();

pub const ERRORS_WITHIN: time::Duration = time::Duration::hours(24);

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn mints_by_day(
        first_day: diesel::sql_types::Timestamptz,
        days: diesel::sql_types::Integer,
    ) -> diesel::sql_types::Array<diesel::sql_types::BigInt>;

    fn minted_satoshis_by_day(
        first_day: diesel::sql_types::Timestamptz,
        days: diesel::sql_types::Integer,
    ) -> diesel::sql_types::Array<diesel::sql_types::BigInt>;

    fn melts_by_day(
        first_day: diesel::sql_types::Timestamptz,
        days: diesel::sql_types::Integer,
    ) -> diesel::sql_types::Array<diesel::sql_types::BigInt>;

    fn melted_satoshis_by_day(
        first_day: diesel::sql_types::Timestamptz,
        days: diesel::sql_types::Integer,
    ) -> diesel::sql_types::Array<diesel::sql_types::BigInt>;

    fn melt_fees_satoshis_by_day(
        first_day: diesel::sql_types::Timestamptz,
        days: diesel::sql_types::Integer,
    ) -> diesel::sql_types::Array<diesel::sql_types::BigInt>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Day {
    pub start: time::OffsetDateTime,
    pub mints: u64,
    pub minted_satoshis: u64,
    pub melts: u64,
    pub melted_satoshis: u64,
    pub melt_fees_satoshis: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Errors {
    pub failed_cron_runs: u64,
    pub dead_messages: u64,
    pub unavailable_payments: u64,
}

fn out_of_range() -> crate::Error {
    crate::Error::Query(diesel::result::Error::DeserializationError(
        "an activity total is outside the range of its day".into(),
    ))
}

fn totals(values: Vec<i64>) -> Result<Vec<u64>, crate::Error> {
    if values.len() != usize::from(DAYS.get()) {
        return Err(out_of_range());
    }
    values.into_iter().map(|value| u64::try_from(value).map_err(|_| out_of_range())).collect()
}

pub async fn days(connection: &mut crate::ReadConnection<'_>) -> Result<Vec<Day>, crate::Error> {
    let today = connection.now().get().to_offset(time::UtcOffset::UTC).truncate_to_day();
    let first_day = today - time::Duration::days(i64::from(DAYS.get()) - 1);
    let count = i32::from(DAYS.get());
    let mints = diesel::select(mints_by_day(first_day, count));
    let mints = totals(mints.load_one(connection).await?)?;
    let minted = diesel::select(minted_satoshis_by_day(first_day, count));
    let minted = totals(minted.load_one(connection).await?)?;
    let melts = diesel::select(melts_by_day(first_day, count));
    let melts = totals(melts.load_one(connection).await?)?;
    let melted = diesel::select(melted_satoshis_by_day(first_day, count));
    let melted = totals(melted.load_one(connection).await?)?;
    let fees = diesel::select(melt_fees_satoshis_by_day(first_day, count));
    let fees = totals(fees.load_one(connection).await?)?;
    let mints = mints.into_iter().zip(minted);
    let melts = melts.into_iter().zip(melted).zip(fees);
    let days: Vec<Day> = (0_i64..)
        .zip(mints.zip(melts))
        .map(|(day, ((mints, minted_satoshis), ((melts, melted_satoshis), melt_fees_satoshis)))| {
            Day {
                start: first_day + time::Duration::days(day),
                mints,
                minted_satoshis,
                melts,
                melted_satoshis,
                melt_fees_satoshis,
            }
        })
        .collect();
    assert_eq!(days.len(), usize::from(DAYS.get()));
    assert_eq!(days.last().map(|day| day.start), Some(today), "the last day is today");
    Ok(days)
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct CountRow {
    #[diesel(select_expression = diesel::dsl::count_star())]
    #[diesel(select_expression_type = diesel::dsl::count_star)]
    count: i64,
}

impl CountRow {
    fn get(&self) -> Result<u64, crate::Error> {
        u64::try_from(self.count).map_err(|_| out_of_range())
    }
}

pub async fn errors(connection: &mut crate::ReadConnection<'_>) -> Result<Errors, crate::Error> {
    let since = connection.now().get() - ERRORS_WITHIN;
    let failed_cron_runs: CountRow = crate::schema::cron_runs::table
        .filter(crate::schema::cron_runs::finished_at.gt(since))
        .filter(crate::queries::cron_runs::failed())
        .select(CountRow::as_select())
        .load_one(connection)
        .await?;
    let dead_messages: CountRow = crate::schema::outbox::table
        .filter(crate::queries::outbox::dead())
        .select(CountRow::as_select())
        .load_one(connection)
        .await?;
    let unavailable_payments: CountRow = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::created_at.gt(since))
        .filter(crate::queries::melt_quotes::payment_unavailable_now())
        .select(CountRow::as_select())
        .load_one(connection)
        .await?;
    Ok(Errors {
        failed_cron_runs: failed_cron_runs.get()?,
        dead_messages: dead_messages.get()?,
        unavailable_payments: unavailable_payments.get()?,
    })
}
