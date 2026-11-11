//! The runs of the crons: one row for each occurrence of a cron that a pod claimed, by its [`Key`]
//! and its slot, which the scheduler in `src/cron.rs` claims, finishes and prunes. The table holds
//! each occurrence to one run, by its primary key, each slot to the start of an interval of its
//! cron's, by `cron_runs_started_in_slot`, and each key to one run that hasn't finished, by
//! `cron_runs_one_open`, so that a claim that either refuses inserts nothing, and the pod skips the
//! slot. `cron_runs_finish_once` lets a run change once, as it finishes, `cron_runs_deadline_max`
//! holds its deadline to a day after its start, as [`Timeout`] holds a cron's timeout, and
//! `cron_runs_delete_finished` lets no open run be deleted, nor the table truncated while one is.
//!
//! Each write is guarded, so that it touches one row or none, and says which: [`claim`] works out
//! the slot itself, from the transaction's time, and inserts nothing where the slot is taken or a
//! run is open, an overdue run is abandoned only once its deadline is [`OVERDUE_AFTER`] past, and
//! [`finish`] ends only a run that [`claim`] gave a [`Claimed`] for, and only while it is open,
//! so the late end of one that was taken over changes nothing.

use std::{io::Write as _, num::NonZeroU16, ops::Deref, time::Duration};

use diesel::{
    expression::AsExpression,
    pg::Pg,
    serialize::{self, IsNull, Output, ToSql},
    sql_types::Text,
};
use time::OffsetDateTime;

use crate::{
    ATTEMPTS_MAX, Error, TRANSACTION_TIMEOUT, TxnAt, WriteConn,
    prelude::*,
    schema::{cron_runs, sql_types},
    types::PosInt,
};

/// The most bytes that a key holds, as `cron_key_words` does.
pub const KEY_SIZE_MAX: usize = 64;

/// The most bytes that a run's `error` holds, as `cron_error_size` does, so that a job that fails
/// with a page of text doesn't write it into each run. [`CronError::cut`] cuts an error to it.
pub const ERROR_SIZE_MAX: usize = 1024;

/// The least that a cron's interval may be.
pub const INTERVAL_MIN: Duration = Duration::from_millis(1);

/// The most that a cron's interval may be, so that its slot is the start of a week at the latest,
/// as `cron_runs_interval_max` holds.
pub const INTERVAL_MAX: Duration = Duration::from_hours(7 * 24);

/// The least that a cron's job may run for.
pub const TIMEOUT_MIN: Duration = Duration::from_millis(1);

/// The most that a cron's job may run for, so that a run's deadline is a day after its start at
/// the latest, as `cron_runs_deadline_max` holds.
pub const TIMEOUT_MAX: Duration = Duration::from_hours(24);

/// How long a run stays open past its deadline before it is abandoned as a dead pod's: what the
/// clocks of two pods may differ by, and what the write of a run's end may take, which has
/// [`ATTEMPTS_MAX`] attempts of [`TRANSACTION_TIMEOUT`] each at most, beside its waits for a
/// connection. `cron_runs_state` holds an `interrupted` run, a pod's own end, to within it of its
/// deadline, in SQL of its own, which a test holds to this.
pub const OVERDUE_AFTER: Duration = Duration::from_secs(60);

// The write of a run's end, each of its attempts taking its whole time, ends within the margin.
#[expect(clippy::as_conversions, reason = "a u8 to a u64, which widens, as `From` isn't const")]
const _: () =
    assert!(OVERDUE_AFTER.as_secs() > TRANSACTION_TIMEOUT.as_secs() * (ATTEMPTS_MAX as u64));

/// What a cron is known by: lowercase words, of letters and digits, joined by `-`, of
/// [`KEY_SIZE_MAX`] bytes at most, the `cron_key` domain, which holds the table to the same rule,
/// and a test holds the two together. Of a `&'static str`, as each cron is declared in code, and
/// [`Key::new`] is `const`, so a key that breaks the rule fails the build where it is declared:
///
/// ```compile_fail,E0080
/// const KEY: db::queries::cron_runs::Key = db::queries::cron_runs::Key::new("Prune Runs");
/// ```
///
/// where one that keeps it builds, so the error above is about the key:
///
/// ```
/// const KEY: db::queries::cron_runs::Key = db::queries::cron_runs::Key::new("prune-runs");
/// ```
///
/// The column takes a `Key`, and no other text:
///
/// ```compile_fail,E0277
/// use db::{prelude::*, schema::cron_runs};
///
/// let _ = cron_runs::key.eq("prune-runs");
/// ```
///
/// Written only, as the scheduler reads no run back, and a key read from a row would be no
/// `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression)]
#[diesel(sql_type = sql_types::CronKey)]
pub struct Key(&'static str);

impl Key {
    /// Panics where `key` breaks the rule, which [`Key::is_valid`] says, so a `const` or a
    /// `static` that holds one fails to build.
    #[must_use]
    pub const fn new(key: &'static str) -> Self {
        assert!(Self::is_valid(key), "a cron's key is lowercase words joined by '-'");
        Self(key)
    }

    /// Whether `key` keeps the rule: one word or more, each of `a` to `z` and `0` to `9`, a `-`
    /// between each two, and no more than [`KEY_SIZE_MAX`] bytes in all.
    #[must_use]
    pub const fn is_valid(key: &str) -> bool {
        let bytes = key.as_bytes();
        if bytes.is_empty() {
            return false;
        }
        if bytes.len() > KEY_SIZE_MAX {
            return false;
        }
        // Whether the byte before is a `-`, or there is none, so a word starts here.
        let mut word_starts = true;
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'a'..=b'z' | b'0'..=b'9' => word_starts = false,
                b'-' if !word_starts => word_starts = true,
                _ => return false,
            }
            index += 1;
        }
        // Not after a `-`, which would end the key with no word.
        !word_starts
    }

    #[must_use]
    pub const fn get(self) -> &'static str {
        self.0
    }
}

/// A domain's value goes over the wire as its base type's, text.
impl ToSql<sql_types::CronKey, Pg> for Key {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0, &mut out.reborrow())
    }
}

/// A cron's interval: whole milliseconds, from [`INTERVAL_MIN`] to [`INTERVAL_MAX`]. Its slots are
/// the intervals counted from the Unix epoch, so every pod agrees on where each begins, and
/// [`Interval::slot_of`] is the one place that works one out. [`Interval::new`] is `const`, so a
/// cron declared with one that breaks the rule fails the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval(Duration);

impl Interval {
    /// Panics where `interval` is less than [`INTERVAL_MIN`], past [`INTERVAL_MAX`], or not a whole
    /// number of milliseconds.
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

    /// Where the interval that `now` is in starts, counted from the Unix epoch.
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

    /// As `interval_ms` holds it: a week is some 6 * 10^8 milliseconds, well within an `i32`.
    fn millis(self) -> PosInt {
        let millis = i32::try_from(self.0.as_millis()).unwrap_or_else(|_| unreachable!());
        PosInt::try_from(millis).unwrap_or_else(|_| unreachable!("{millis}"))
    }
}

/// How long a cron's job may run for: whole milliseconds, from [`TIMEOUT_MIN`] to [`TIMEOUT_MAX`].
/// A run's deadline is its start plus this, which `cron_runs_deadline_max` holds to a day, so that
/// a dead pod's run holds its key closed for that and [`OVERDUE_AFTER`] at most. [`Timeout::new`]
/// is `const`, so a cron declared with one that breaks the rule fails the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeout(Duration);

impl Timeout {
    /// Panics where `timeout` is less than [`TIMEOUT_MIN`], past [`TIMEOUT_MAX`], or not a whole
    /// number of milliseconds.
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

/// What a run failed with, the `cron_error` domain: text with a character at least, no NUL, and
/// [`ERROR_SIZE_MAX`] bytes at most. [`CronError::cut`] is the only way to one, and makes one of
/// any text, so a failure's end is never refused for its error. Written only, as the scheduler
/// reads no run back.
///
/// The column takes a `CronError`, and no other text:
///
/// ```compile_fail,E0277
/// use db::{prelude::*, schema::cron_runs, types::NonEmptyText};
///
/// let text = NonEmptyText::try_from("refused".to_owned()).unwrap();
/// let _ = cron_runs::error.eq(text);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, AsExpression)]
#[diesel(sql_type = sql_types::CronError)]
pub struct CronError(String);

impl CronError {
    /// `text` as the domain takes it: each NUL, which Postgres can't store, as U+FFFD, cut at a
    /// character to [`ERROR_SIZE_MAX`] bytes at most, and something where it is empty.
    #[must_use]
    pub fn cut(text: &str) -> Self {
        let text = text.replace('\0', "\u{FFFD}");
        let cut = text.len().min(ERROR_SIZE_MAX);
        let mut end = cut;
        // Back to the start of the character that the cut is in, of 4 bytes at most.
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        assert!(cut - end < 4);
        let text = if end == 0 { "an error with no message" } else { &text[..end] };
        assert!(text.len() <= ERROR_SIZE_MAX);
        assert!(!text.contains('\0'));
        Self(text.to_owned())
    }
}

impl Deref for CronError {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A domain's value goes over the wire as its base type's, text.
impl ToSql<sql_types::CronError, Pg> for CronError {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0.as_str(), &mut out.reborrow())
    }
}

/// How a run ended, the `cron_outcome` type. Written only, as the scheduler reads no run back: a
/// claim and a finish are guarded writes, which say what they did by the rows they touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, AsExpression)]
#[diesel(sql_type = sql_types::CronOutcome)]
pub enum Outcome {
    Success,
    /// An error that the job returned, a panic, or its timeout, with what it said.
    Failure,
    /// Ended by its own pod with work left: a job that the stop cut short, or that saw the stop
    /// and returned, or a slot claimed as the drain began, which started no job. So within
    /// [`OVERDUE_AFTER`] of its deadline, as `cron_runs_state` holds: a later one is refused, and
    /// the run is left open for the next claim to abandon.
    Interrupted,
    /// Closed by another pod, or the prune, as still open [`OVERDUE_AFTER`] past its deadline: its
    /// pod died, or lost the answer to its claim's `COMMIT`, so whether its job ran, or how far, is
    /// unknown. Or closed by a person, at any time, once its pod is known gone, as the comment on
    /// `cron_runs_delete_finished` says to. No [`Ended`] is one, so a pod never abandons its own
    /// run.
    Abandoned,
}

impl Outcome {
    /// Its label in `cron_outcome`.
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

/// An enum's value goes over the wire as its label, as text.
impl ToSql<sql_types::CronOutcome, Pg> for Outcome {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        out.write_all(self.label().as_bytes())?;
        Ok(IsNull::No)
    }
}

/// How a run that its pod finishes ended: an [`Outcome`], with the error that a failure holds and
/// nothing else does, as `cron_runs_state` holds the table to. Never [`Outcome::Abandoned`], which
/// is another pod's end of it, or a person's.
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

/// A run that this transaction claimed. Only [`claim`] makes one, so [`finish`] ends a run that
/// was claimed, and never a slot that a caller worked out:
///
/// ```compile_fail,E0451
/// use db::queries::cron_runs::{Claimed, Key};
///
/// let _ = Claimed { key: Key::new("a-cron"), slot: time::OffsetDateTime::UNIX_EPOCH };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    key: Key,
    slot: OffsetDateTime,
}

/// What a claim found, at its transaction's time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// The transaction's time.
    pub now: OffsetDateTime,
    /// The slot that `now` is in.
    pub slot: OffsetDateTime,
    /// The run, where this took the slot.
    pub run: Option<Claimed>,
    /// Whether an overdue run of the key was abandoned first.
    pub abandoned: bool,
}

/// Claims the slot of `key` that the transaction's time is in, every `interval`, a run that starts
/// then and has until `timeout` after it, and says whether this claimed it. First it abandons the
/// key's open run, if its deadline is [`OVERDUE_AFTER`] past: a live pod never holds a run past its
/// deadline, so one still open past it, by more than that margin, is a dead pod's.
///
/// Nothing is inserted where the slot is taken, or where `key` has a run open still, as
/// `cron_runs_one_open` holds: the run that outlasts its interval makes the next slot skip.
pub async fn claim(
    conn: &mut WriteConn<'_>,
    key: Key,
    interval: Interval,
    timeout: Timeout,
) -> Result<Claim, Error> {
    let now = conn.now();
    let slot = interval.slot_of(now.get());
    let abandoned = abandon_overdue(conn, key).await?;
    let insert = diesel::insert_into(cron_runs::table)
        .values((
            cron_runs::key.eq(key),
            cron_runs::interval_ms.eq(interval.millis()),
            cron_runs::slot.eq(slot),
            cron_runs::started_at.eq(now),
            cron_runs::deadline.eq(now.get() + timeout.get()),
            cron_runs::finished_at.eq(None::<TxnAt>),
            cron_runs::outcome.eq(None::<Outcome>),
            cron_runs::error.eq(None::<CronError>),
        ))
        .on_conflict_do_nothing();
    let claimed = insert.execute_at_most_one(conn).await?;
    let run = claimed.then_some(Claimed { key, slot });
    Ok(Claim { now: now.get(), slot, run, abandoned })
}

/// Closes the open run of `key` as abandoned, at the transaction's time, if its deadline is
/// [`OVERDUE_AFTER`] before it, and says whether there was one. A key has one open run at most,
/// which `cron_runs_one_open` holds.
async fn abandon_overdue(conn: &mut WriteConn<'_>, key: Key) -> Result<bool, Error> {
    let now = conn.now();
    let overdue = cron_runs::table
        .filter(cron_runs::key.eq(key))
        .filter(cron_runs::finished_at.is_null())
        .filter(cron_runs::deadline.lt(now.get() - OVERDUE_AFTER));
    let abandon = diesel::update(overdue).set((
        cron_runs::finished_at.eq(now),
        cron_runs::outcome.eq(Outcome::Abandoned),
        // Written out, as each column is, though NULL is what an open run holds already.
        cron_runs::error.eq(None::<CronError>),
    ));
    abandon.execute_at_most_one(conn).await
}

/// Closes as abandoned the open runs of any key whose deadline is [`OVERDUE_AFTER`] before the
/// transaction's time, those due longest ago first, `batch` at most, and gives back how many. A
/// claim closes its own key's, but a key that no cron claims any more, as a deploy removed it, has
/// no claim to: the prune does it here, so that its dead pod's run is closed and, in time, pruned.
/// `cron_runs_one_open` holds the open runs, one for each key, so the read is of those alone. A
/// run that another transaction has locked, as a claim of its key closing it, is skipped, for the
/// next prune: this never waits on a claim, nor makes one wait.
pub async fn abandon_all_overdue(
    conn: &mut WriteConn<'_>,
    batch: NonZeroU16,
) -> Result<usize, Error> {
    let now = conn.now();
    // By another name, as diesel takes a subquery of the table that it updates for one that reads
    // the outer row.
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
    abandon.execute_at_most(conn, usize::from(batch.get())).await
}

/// Finishes `run` as `ended`, at the transaction's time, if it is still open, and says whether it
/// was. Guarded by `finished_at IS NULL`, so a run that the next claim abandoned, as its pod looked
/// dead, keeps that end, and the late finish changes nothing.
pub async fn finish(conn: &mut WriteConn<'_>, run: &Claimed, ended: &Ended) -> Result<bool, Error> {
    let now = conn.now();
    let open = cron_runs::table.find((run.key, run.slot)).filter(cron_runs::finished_at.is_null());
    let finish = diesel::update(open).set((
        cron_runs::finished_at.eq(now),
        cron_runs::outcome.eq(ended.outcome()),
        cron_runs::error.eq(ended.error()),
    ));
    finish.execute_at_most_one(conn).await
}

/// Deletes the oldest runs that finished before `before`, of any key, `batch` at most, and gives
/// back how many: fewer than `batch` where it left none. A run that is open stays, however old,
/// until [`abandon_all_overdue`] closes it. A batch, and not each run past the age, as a delete
/// of them all has no bound: after prunes that failed for a while, it would run past
/// `statement_timeout`, and fail each time after. The caller deletes a batch in each transaction,
/// until one comes back short. `cron_runs_finished` gives the oldest without a read of the table.
pub async fn prune_finished_before(
    conn: &mut WriteConn<'_>,
    before: OffsetDateTime,
    batch: NonZeroU16,
) -> Result<usize, Error> {
    // By another name, as diesel takes a subquery of the table that it deletes from for one that
    // reads the outer row.
    let finished_runs = diesel::alias!(cron_runs as finished_runs);
    let finished_at = finished_runs.field(cron_runs::finished_at);
    let oldest = finished_runs
        .select(finished_runs.field(cron_runs::id))
        .filter(finished_at.lt(before))
        .order(finished_at)
        .limit(i64::from(batch.get()));
    let finished = cron_runs::table.filter(cron_runs::id.eq_any(oldest));
    diesel::delete(finished).execute_at_most(conn, usize::from(batch.get())).await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use time::OffsetDateTime;

    use super::{CronError, ERROR_SIZE_MAX, Interval, Timeout};

    fn at(seconds: i64, millis: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
            + time::Duration::seconds(seconds)
            + time::Duration::milliseconds(millis)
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

    /// Each bound, as a literal, so that the constant is held and not only read: 1ms at least, and
    /// a week at most, as `interval_ms` holds it.
    #[test]
    fn an_interval_is_of_1ms_to_a_week_in_milliseconds() {
        let least = Interval::new(Duration::from_millis(1));
        assert_eq!((least.get(), *least.millis()), (Duration::from_millis(1), 1));
        let week = Interval::new(Duration::from_hours(7 * 24));
        assert_eq!((week.get(), *week.millis()), (Duration::from_hours(7 * 24), 604_800_000));
    }

    #[test]
    #[should_panic = "an interval of 1ms at least"]
    fn no_interval_is_refused() {
        let _ = Interval::new(Duration::ZERO);
    }

    /// Each bound, as a literal, so that the constant is held and not only read: 1ms at least, and
    /// a day at most, as `cron_runs_deadline_max` holds the deadline to.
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

    /// No NUL, cut at a character to the most, and never empty.
    #[test]
    fn a_cut_is_text_that_the_column_takes() {
        assert_eq!(&*CronError::cut("refused"), "refused");
        assert_eq!(&*CronError::cut("a\0b"), "a\u{FFFD}b");
        assert_eq!(&*CronError::cut(""), "an error with no message");
        let long = "x".repeat(ERROR_SIZE_MAX + 1);
        assert_eq!(&*CronError::cut(&long), &long[..ERROR_SIZE_MAX]);
        // A character of two bytes across the most is left out whole.
        let across = format!("{}é", "x".repeat(ERROR_SIZE_MAX - 1));
        assert_eq!(&*CronError::cut(&across), &across[..ERROR_SIZE_MAX - 1]);
        let exact = "x".repeat(ERROR_SIZE_MAX);
        assert_eq!(&*CronError::cut(&exact), exact);
    }
}
