use crate::Run as _;

pub const DAYS: std::num::NonZeroU8 = std::num::NonZeroU8::new(30).unwrap();

pub const ERRORS_WITHIN: time::Duration = time::Duration::hours(24);

#[expect(clippy::as_conversions, reason = "a u8 to a usize, which widens")]
const DAY_COUNT: usize = DAYS.get() as usize;

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn admin_activity(
        first_day: diesel::sql_types::Timestamptz,
        days: diesel::sql_types::Integer,
        errors_since: diesel::sql_types::Timestamptz,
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

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    pub days: Vec<Day>,
    pub errors: Errors,
}

fn out_of_range() -> crate::Error {
    crate::Error::Query(diesel::result::Error::DeserializationError(
        "an activity total is outside the range of its day".into(),
    ))
}

fn totals(values: Vec<i64>) -> Result<Vec<u64>, crate::Error> {
    values.into_iter().map(|value| u64::try_from(value).map_err(|_| out_of_range())).collect()
}

pub async fn report(connection: &mut crate::ReadConnection<'_>) -> Result<Report, crate::Error> {
    let now = connection.now().get();
    let today = now.to_offset(time::UtcOffset::UTC).truncate_to_day();
    let first_day = today - time::Duration::days(i64::from(DAYS.get()) - 1);
    let days_count = i32::from(DAYS.get());
    let since = now - ERRORS_WITHIN;
    let query = diesel::select(admin_activity(first_day, days_count, since));
    let values = totals(query.load_one(connection).await?)?;
    let (series, errors) = values.as_chunks::<DAY_COUNT>();
    let [mints, minted, melts, melted, fees] = series else {
        return Err(out_of_range());
    };
    let &[failed_cron_runs, dead_messages, unavailable_payments] = errors else {
        return Err(out_of_range());
    };
    let mints = mints.iter().copied().zip(minted.iter().copied());
    let melts = melts.iter().copied().zip(melted.iter().copied()).zip(fees.iter().copied());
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
    assert_eq!(days.len(), DAY_COUNT);
    assert_eq!(days.last().map(|day| day.start), Some(today), "the last day is today");
    let errors = Errors { failed_cron_runs, dead_messages, unavailable_payments };
    Ok(Report { days, errors })
}
