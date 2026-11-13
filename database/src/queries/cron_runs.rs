use std::{io::Write as _, num::NonZeroU16, ops::Deref, time::Duration};

use diesel::{
    expression::AsExpression,
    pg::Pg,
    serialize::{self, IsNull, Output, ToSql},
    sql_types::Text,
};
use time::OffsetDateTime;

use crate::{
    ATTEMPTS_MAX, Error, TRANSACTION_TIMEOUT, TransactionAt, WriteConnection,
    prelude::*,
    schema::{cron_runs, sql_types},
    types::PositiveInteger,
};

pub const KEY_SIZE_MAX: usize = 64;

pub const ERROR_SIZE_MAX: usize = 1024;

pub const INTERVAL_MIN: Duration = Duration::from_millis(1);

pub const INTERVAL_MAX: Duration = Duration::from_hours(7 * 24);

pub const TIMEOUT_MIN: Duration = Duration::from_millis(1);

pub const TIMEOUT_MAX: Duration = Duration::from_hours(24);

pub const OVERDUE_AFTER: Duration = Duration::from_secs(60);

#[expect(clippy::as_conversions, reason = "a u8 to a u64, which widens, as `From` isn't const")]
const _: () =
    assert!(OVERDUE_AFTER.as_secs() > TRANSACTION_TIMEOUT.as_secs() * (ATTEMPTS_MAX as u64));

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression)]
#[diesel(sql_type = sql_types::CronKey)]
pub struct Key(&'static str);

impl Key {
    #[must_use]
    pub const fn new(key: &'static str) -> Self {
        assert!(Self::is_valid(key), "a cron's key is lowercase words joined by '-'");
        Self(key)
    }

    #[must_use]
    pub const fn is_valid(key: &str) -> bool {
        super::is_words(key, KEY_SIZE_MAX)
    }

    #[must_use]
    pub const fn get(self) -> &'static str {
        self.0
    }
}

impl ToSql<sql_types::CronKey, Pg> for Key {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0, &mut out.reborrow())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval(Duration);

impl Interval {
    #[must_use]
    pub const fn new(interval: Duration) -> Self {
        assert!(interval.as_millis() >= INTERVAL_MIN.as_millis(), "an interval of 1ms at least");
        assert!(interval.as_millis() <= INTERVAL_MAX.as_millis(), "an interval of a week at most");
        assert!(interval.subsec_nanos() % 1_000_000 == 0, "an interval of whole milliseconds");
        Self(interval)
    }

    #[must_use]
    pub const fn get(self) -> Duration {
        self.0
    }

    #[must_use]
    pub fn slot_of(self, now: OffsetDateTime) -> OffsetDateTime {
        let since = (now - OffsetDateTime::UNIX_EPOCH).whole_nanoseconds();
        assert!(since >= 0, "{now} is before the epoch");
        let interval_nanos = i128::try_from(self.0.as_nanos()).unwrap_or_else(|_| unreachable!());
        assert!(interval_nanos > 0);
        let slot = OffsetDateTime::UNIX_EPOCH
            + time::Duration::nanoseconds_i128(since - since.rem_euclid(interval_nanos));
        assert!(slot <= now, "{slot} for {now} every {:?}", self.0);
        assert!(now < slot + self.0, "{slot} for {now} every {:?}", self.0);
        slot
    }

    fn milliseconds(self) -> PositiveInteger {
        let milliseconds = i32::try_from(self.0.as_millis()).unwrap_or_else(|_| unreachable!());
        PositiveInteger::try_from(milliseconds).unwrap_or_else(|_| unreachable!("{milliseconds}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeout(Duration);

impl Timeout {
    #[must_use]
    pub const fn new(timeout: Duration) -> Self {
        assert!(timeout.as_millis() >= TIMEOUT_MIN.as_millis(), "a timeout of 1ms at least");
        assert!(timeout.as_millis() <= TIMEOUT_MAX.as_millis(), "a timeout of a day at most");
        assert!(timeout.subsec_nanos() % 1_000_000 == 0, "a timeout of whole milliseconds");
        Self(timeout)
    }

    #[must_use]
    pub const fn get(self) -> Duration {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, AsExpression)]
#[diesel(sql_type = sql_types::CronError)]
pub struct CronError(String);

impl CronError {
    #[must_use]
    pub fn cut(text: &str) -> Self {
        Self(super::cut(text, ERROR_SIZE_MAX))
    }
}

impl Deref for CronError {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ToSql<sql_types::CronError, Pg> for CronError {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0.as_str(), &mut out.reborrow())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, AsExpression)]
#[diesel(sql_type = sql_types::CronOutcome)]
pub enum Outcome {
    Success,
    Failure,
    Interrupted,
    Abandoned,
}

impl Outcome {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Interrupted => "interrupted",
            Self::Abandoned => "abandoned",
        }
    }
}

impl ToSql<sql_types::CronOutcome, Pg> for Outcome {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        out.write_all(self.label().as_bytes())?;
        Ok(IsNull::No)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    Success,
    Failure(CronError),
    Interrupted,
}

impl Ended {
    #[must_use]
    pub const fn outcome(&self) -> Outcome {
        match self {
            Self::Success => Outcome::Success,
            Self::Failure(_) => Outcome::Failure,
            Self::Interrupted => Outcome::Interrupted,
        }
    }

    #[must_use]
    pub const fn error(&self) -> Option<&CronError> {
        match self {
            Self::Failure(error) => Some(error),
            Self::Success | Self::Interrupted => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    key: Key,
    slot: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub now: OffsetDateTime,
    pub slot: OffsetDateTime,
    pub run: Option<Claimed>,
    pub abandoned: bool,
}

pub async fn claim(
    connection: &mut WriteConnection<'_>,
    key: Key,
    interval: Interval,
    timeout: Timeout,
) -> Result<Claim, Error> {
    let now = connection.now();
    let slot = interval.slot_of(now.get());
    let abandoned = abandon_overdue(connection, key).await?;
    let insert = diesel::insert_into(cron_runs::table)
        .values((
            cron_runs::key.eq(key),
            cron_runs::interval_ms.eq(interval.milliseconds()),
            cron_runs::slot.eq(slot),
            cron_runs::started_at.eq(now),
            cron_runs::deadline.eq(now.get() + timeout.get()),
            cron_runs::finished_at.eq(None::<TransactionAt>),
            cron_runs::outcome.eq(None::<Outcome>),
            cron_runs::error.eq(None::<CronError>),
        ))
        .on_conflict_do_nothing();
    let claimed = insert.execute_at_most_one(connection).await?;
    let run = claimed.then_some(Claimed { key, slot });
    Ok(Claim { now: now.get(), slot, run, abandoned })
}

async fn abandon_overdue(connection: &mut WriteConnection<'_>, key: Key) -> Result<bool, Error> {
    let now = connection.now();
    let overdue = cron_runs::table
        .filter(cron_runs::key.eq(key))
        .filter(cron_runs::finished_at.is_null())
        .filter(cron_runs::deadline.lt(now.get() - OVERDUE_AFTER));
    let abandon = diesel::update(overdue).set((
        cron_runs::finished_at.eq(now),
        cron_runs::outcome.eq(Outcome::Abandoned),
        cron_runs::error.eq(None::<CronError>),
    ));
    abandon.execute_at_most_one(connection).await
}

pub async fn abandon_all_overdue(
    connection: &mut WriteConnection<'_>,
    batch: NonZeroU16,
) -> Result<usize, Error> {
    let now = connection.now();
    let open_runs = diesel::alias!(cron_runs as open_runs);
    let deadline = open_runs.field(cron_runs::deadline);
    let overdue = open_runs
        .select(open_runs.field(cron_runs::id))
        .filter(open_runs.field(cron_runs::finished_at).is_null())
        .filter(deadline.lt(now.get() - OVERDUE_AFTER))
        .order(deadline)
        .limit(i64::from(batch.get()))
        .for_update()
        .skip_locked();
    let abandon = diesel::update(cron_runs::table.filter(cron_runs::id.eq_any(overdue))).set((
        cron_runs::finished_at.eq(now),
        cron_runs::outcome.eq(Outcome::Abandoned),
        cron_runs::error.eq(None::<CronError>),
    ));
    abandon.execute_at_most(connection, usize::from(batch.get())).await
}

pub async fn finish(
    connection: &mut WriteConnection<'_>,
    run: &Claimed,
    ended: &Ended,
) -> Result<bool, Error> {
    let now = connection.now();
    let open = cron_runs::table.find((run.key, run.slot)).filter(cron_runs::finished_at.is_null());
    let finish = diesel::update(open).set((
        cron_runs::finished_at.eq(now),
        cron_runs::outcome.eq(ended.outcome()),
        cron_runs::error.eq(ended.error()),
    ));
    finish.execute_at_most_one(connection).await
}

pub async fn prune_finished_before(
    connection: &mut WriteConnection<'_>,
    before: OffsetDateTime,
    batch: NonZeroU16,
) -> Result<usize, Error> {
    let finished_runs = diesel::alias!(cron_runs as finished_runs);
    let finished_at = finished_runs.field(cron_runs::finished_at);
    let oldest = finished_runs
        .select(finished_runs.field(cron_runs::id))
        .filter(finished_at.lt(before))
        .order(finished_at)
        .limit(i64::from(batch.get()));
    let finished = cron_runs::table.filter(cron_runs::id.eq_any(oldest));
    diesel::delete(finished).execute_at_most(connection, usize::from(batch.get())).await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use time::OffsetDateTime;

    use super::{CronError, ERROR_SIZE_MAX, Interval, Timeout};

    fn at(seconds: i64, milliseconds: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
            + time::Duration::seconds(seconds)
            + time::Duration::milliseconds(milliseconds)
    }

    #[test]
    fn a_slot_starts_where_the_interval_that_the_time_is_in_does_counted_from_the_epoch() {
        let minute = Interval::new(Duration::from_secs(60));
        assert_eq!(minute.slot_of(at(1_762_600_000, 0)), at(1_762_599_960, 0));
        assert_eq!(minute.slot_of(at(1_762_599_960, 0)), at(1_762_599_960, 0));
        assert_eq!(minute.slot_of(at(1_762_600_019, 999)), at(1_762_599_960, 0));
        let short = Interval::new(Duration::from_millis(300));
        assert_eq!(short.slot_of(at(10, 499)), at(10, 200));
        assert_eq!(short.slot_of(at(10, 500)), at(10, 500));
        assert_eq!(short.slot_of(at(10, 199)), at(9, 900));
        assert_eq!(short.slot_of(OffsetDateTime::UNIX_EPOCH), OffsetDateTime::UNIX_EPOCH);
    }

    #[test]
    fn an_interval_is_of_1ms_to_a_week_in_milliseconds() {
        let least = Interval::new(Duration::from_millis(1));
        assert_eq!((least.get(), *least.milliseconds()), (Duration::from_millis(1), 1));
        let week = Interval::new(Duration::from_hours(7 * 24));
        assert_eq!((week.get(), *week.milliseconds()), (Duration::from_hours(7 * 24), 604_800_000));
    }

    #[test]
    #[should_panic = "an interval of 1ms at least"]
    fn no_interval_is_refused() {
        let _ = Interval::new(Duration::ZERO);
    }

    #[test]
    fn a_timeout_is_of_1ms_to_a_day_in_milliseconds() {
        assert_eq!(Timeout::new(Duration::from_millis(1)).get(), Duration::from_millis(1));
        assert_eq!(Timeout::new(Duration::from_hours(24)).get(), Duration::from_hours(24));
    }

    #[test]
    #[should_panic = "a timeout of 1ms at least"]
    fn no_timeout_is_refused() {
        let _ = Timeout::new(Duration::from_micros(999));
    }

    #[test]
    #[should_panic = "a timeout of a day at most"]
    fn a_timeout_past_a_day_is_refused() {
        let _ = Timeout::new(Duration::from_hours(24) + Duration::from_millis(1));
    }

    #[test]
    #[should_panic = "a timeout of whole milliseconds"]
    fn a_timeout_of_part_of_a_millisecond_is_refused() {
        let _ = Timeout::new(Duration::from_micros(1_500));
    }

    #[test]
    fn a_cut_is_text_that_the_column_takes() {
        assert_eq!(&*CronError::cut("refused"), "refused");
        assert_eq!(&*CronError::cut("a\0b"), "a\u{FFFD}b");
        assert_eq!(&*CronError::cut(""), "an error with no message");
        let long = "x".repeat(ERROR_SIZE_MAX + 1);
        assert_eq!(&*CronError::cut(&long), &long[..ERROR_SIZE_MAX]);
        let across = format!("{}é", "x".repeat(ERROR_SIZE_MAX - 1));
        assert_eq!(&*CronError::cut(&across), &across[..ERROR_SIZE_MAX - 1]);
        let exact = "x".repeat(ERROR_SIZE_MAX);
        assert_eq!(&*CronError::cut(&exact), exact);
    }
}
