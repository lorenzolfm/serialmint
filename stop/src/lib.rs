//! A stop that many observe and one triggers, and the tasks that run until it.
//!
//! [`new`] gives a [`Stop`] and its [`Guard`]. A clone of the `Stop` can see that the stop has come
//! and wait for it, and can't bring it: dropping the one `Guard` is the only way. The token under
//! both is private, so no observer can cancel it, and the `Guard` has no clone, so there is one
//! trigger.
//!
//! [`Tasks`] is the one place that a long-running task is spawned: each has a name and is handed a
//! clone of the set's own stop, which it runs until. The set holds that stop's guard, so tasks are
//! spawned before the stop, as the set is all there is to spawn on, and [`Tasks::stop`] is how the
//! stop comes, which gives the [`Stopping`] that alone waits for them. One that ends before the
//! stop, or fails at any time, is a [`Failure`] that names it, and so is one that still runs at the
//! deadline that the rest finish by. Nothing here names the project, and it depends on no crate of
//! the workspace.
//!
//! A [`Draining`] within a set is the phase before its stop: the drop of its [`Drain`] begins it,
//! and the set's stop does at the latest.

use std::{
    collections::HashMap,
    error::Error as StdError,
    fmt::{self, Display},
    ops::Deref,
};

use tokio::{
    task::{Id, JoinError, JoinSet},
    time::{Instant, timeout_at},
};
use tokio_util::sync::CancellationToken;

/// What a task fails with. `Send`, as it crosses from the task to what awaits it.
pub type Error = Box<dyn StdError + Send + Sync>;

/// The most tasks that one [`Tasks`] holds. A process has a handful that run until its stop: its
/// servers, and the workers to come, such as an outbox's and the crons'. More would be a task for
/// each piece of work, which belongs in a queue that one task drains, and not here. It bounds the
/// set, the names and the failures, and keeps the check of a name against the others trivial.
pub const TASKS_MAX: usize = 16;

/// A stop that hasn't come, and the one guard whose drop brings it.
#[must_use = "dropping the guard brings the stop"]
pub fn new() -> (Stop, Guard) {
    let token = CancellationToken::new();
    (Stop(token.clone()), Guard(token))
}

/// Sees the stop and waits for it, and can't bring it. Cheap to clone, as clones share it.
#[derive(Clone, Debug)]
pub struct Stop(CancellationToken);

impl Stop {
    /// Resolves once the stop has come, at once if it has. Holds a clone and no borrow, so it can
    /// be handed to what takes a `'static` future, as a server's shutdown does.
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        self.0.clone().cancelled_owned()
    }

    /// Whether the stop has come. Once it has, it has for good.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// The one trigger of its [`Stop`]: its drop brings the stop, and nothing else can.
#[derive(Debug)]
pub struct Guard(CancellationToken);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Whether the drain has begun: a phase before the stop, from which, for good, a task winds down,
/// as a server says that it isn't ready and still serves, and a worker takes no new work. Clones
/// share it. The drop of its [`Drain`] begins it, and so does the stop of the set that it is
/// within, so no stop of that set comes before it. A drain and not a stop, so a type of its own,
/// though a [`Stop`] is under it, so that what takes both can't be handed one for the other.
#[derive(Clone, Debug)]
pub struct Draining(Stop);

impl Draining {
    /// A drain within `tasks` that hasn't begun, and the one [`Drain`] that begins it before the
    /// set's stop.
    #[must_use = "dropping the drain begins it"]
    pub fn within(tasks: &Tasks) -> (Self, Drain) {
        let (stop, guard) = tasks.child();
        (Self(stop), Drain { _guard: guard })
    }

    /// Whether the drain has begun. Once it has, it has for good.
    #[must_use]
    pub fn has_begun(&self) -> bool {
        self.0.is_closed()
    }

    /// Resolves once the drain has begun, at once if it has. Holds a clone and no borrow, as
    /// [`Stop::closed`] does.
    pub fn begun(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        self.0.closed()
    }
}

/// The one way to begin the drain of its [`Draining`]: its drop, which every clone sees at once,
/// as a [`Guard`]'s brings its stop.
#[derive(Debug)]
pub struct Drain {
    _guard: Guard,
}

/// The tasks that run until the set's own stop, each by its name, at most [`TASKS_MAX`]. The stop
/// hasn't come for as long as this is, as it holds the guard: [`Tasks::stop`] brings it, and so
/// does the drop, which aborts every task too.
pub struct Tasks {
    guard: Guard,
    stop: Stop,
    set: Set,
}

impl Tasks {
    /// None yet, and a stop that hasn't come.
    #[expect(
        clippy::new_without_default,
        reason = "a set is made where its stop is to come, and is no value of nothing"
    )]
    #[must_use = "dropping the set brings its stop"]
    pub fn new() -> Self {
        let (stop, guard) = new();
        Self { guard, stop, set: Set { running: JoinSet::new(), names: HashMap::new() } }
    }

    /// A stop of its own and its one guard, which the set's stop brings too, at once: one that can
    /// come before the set's, by its guard's drop, and never after it.
    #[must_use = "dropping the guard brings the stop"]
    pub fn child(&self) -> (Stop, Guard) {
        let token = self.stop.0.child_token();
        (Stop(token.clone()), Guard(token))
    }

    /// Spawns what `task` makes of a clone of the stop, as `name`, which a [`Failure`] names it by.
    /// By a name of its own, so that a failure names one task, and no more than [`TASKS_MAX`].
    pub fn spawn<T>(&mut self, name: &'static str, task: impl FnOnce(Stop) -> T)
    where
        T: Future<Output = Result<(), Error>> + Send + 'static,
    {
        let Set { running, names } = &mut self.set;
        assert!(names.len() < TASKS_MAX, "{name}: past the {TASKS_MAX} tasks at most");
        assert!(!names.values().any(|named| *named == name), "{name}: spawned twice");
        let task = task(self.stop.clone());
        let stop = self.stop.clone();
        // Whether the stop had come is read as the task ends, and not as it is joined, which can
        // be later: one that ended on its own just before the stop still ended before it.
        let handle = running.spawn(async move {
            match task.await {
                Ok(()) if stop.is_closed() => End::Stopped,
                Ok(()) => End::Early,
                Err(error) => End::Failed(error),
            }
        });
        let named = names.insert(handle.id(), name);
        assert!(named.is_none(), "{name}: the id of a task that runs");
        assert_eq!(names.len(), running.len());
    }

    /// The first task to end, which before the stop is a failure, whichever way it ends, as each
    /// runs until it. Pending for as long as every task runs. Cancel-safe, so a `select!` can race
    /// it with what else ends a phase.
    pub async fn failure(&mut self) -> Failure {
        let Some(joined) = self.set.running.join_next_with_id().await else {
            unreachable!("no task to fail: none was spawned, or each has failed already");
        };
        let (task, end) = self.set.end(joined);
        // The set holds the guard, so no task has seen the stop, and none has ended well after
        // it. `wait` is where one has.
        let Some(failure) = Failure::of(task, end) else {
            unreachable!("{task}: ended after a stop that the set holds back");
        };
        failure
    }

    /// Brings the stop, to each task at once, and gives what waits for them to finish. The set is
    /// gone with it, so no task is spawned after the stop:
    ///
    /// ```compile_fail,E0599
    /// let mut stopping = stop::Tasks::new().stop();
    /// stopping.spawn("late", |stop| async move { Ok(()) });
    /// ```
    ///
    /// and nothing waits for the tasks to finish before it:
    ///
    /// ```compile_fail,E0599
    /// # async {
    /// let _ = stop::Tasks::new().wait(tokio::time::Instant::now()).await;
    /// # };
    /// ```
    #[must_use = "dropping what waits aborts every task"]
    pub fn stop(self) -> Stopping {
        let Self { guard, stop: _, set } = self;
        drop(guard);
        Stopping(set)
    }
}

/// The tasks of a [`Tasks`] once its stop has come, which finish what they have in flight.
pub struct Stopping(Set);

impl Stopping {
    /// Every task to its end, by `deadline`. A task that fails doesn't cut the others short: each
    /// still has until the deadline to finish what it has in flight. The error is every failure, in
    /// the order that they came, then those still running at the deadline, which are left to the
    /// drop, which aborts them. Not what one of them spawned apart, as a server does each of its
    /// connections, which isn't in the set, and which runs on for as long as the runtime does.
    pub async fn wait(self, deadline: Instant) -> Result<(), Failures> {
        let Self(mut set) = self;
        // A failure for each task at most, and one more for those still running at the deadline.
        let mut failures = Vec::with_capacity(TASKS_MAX + 1);
        // Each pass but the last joins a task, of `TASKS_MAX` at most, and the last finds none
        // left, or the deadline.
        'waited: {
            for _ in 0..=TASKS_MAX {
                match timeout_at(deadline, set.running.join_next_with_id()).await {
                    Ok(None) => {
                        assert!(set.names.is_empty(), "the set is empty, and so are its names");
                        break 'waited;
                    },
                    Ok(Some(joined)) => {
                        let (task, end) = set.end(joined);
                        failures.extend(Failure::of(task, end));
                    },
                    Err(_elapsed) => {
                        let mut unfinished: Vec<_> = set.names.values().copied().collect();
                        unfinished.sort_unstable();
                        let mut unfinished = unfinished.into_iter();
                        // A set with no task left is joined at once, as `timeout_at` polls the
                        // join before the deadline.
                        let Some(first) = unfinished.next() else {
                            unreachable!("the deadline, with no task left");
                        };
                        failures.push(Failure::Unfinished { first, rest: unfinished.collect() });
                        break 'waited;
                    },
                }
            }
            unreachable!("a task joined past the {TASKS_MAX} that the set holds at most");
        }
        assert!(failures.len() <= TASKS_MAX + 1);
        if failures.is_empty() { Ok(()) } else { Err(Failures::new(failures)) }
    }
}

/// The tasks that run, and the name of each.
struct Set {
    running: JoinSet<End>,
    /// The name of each task in `running`, and of no other.
    names: HashMap<Id, &'static str>,
}

impl Set {
    /// The name of the task that `joined` is the end of, which leaves the set, and how it ended.
    fn end(
        &mut self,
        joined: Result<(Id, End), JoinError>,
    ) -> (&'static str, Result<End, JoinError>) {
        let id = match &joined {
            Ok((id, _)) => *id,
            Err(error) => error.id(),
        };
        let Some(task) = self.names.remove(&id) else {
            unreachable!("a task that ended has the name that it was spawned with");
        };
        assert_eq!(self.names.len(), self.running.len());
        (task, joined.map(|(_, ended)| ended))
    }
}

/// How a task ended, as judged when it did: well after the stop, as each is to, or not.
enum End {
    /// Well, once the stop had come.
    Stopped,
    /// Well, before the stop, which it was to run until.
    Early,
    /// With an error, before the stop or after it.
    Failed(Error),
}

/// Each [`Failure`] of a [`Stopping::wait`], in the order that they came, and never none: a wait
/// with none is `Ok`. A slice of them, as each is read in turn.
#[derive(Debug)]
pub struct Failures(Vec<Failure>);

impl Failures {
    fn new(failures: Vec<Failure>) -> Self {
        assert!(!failures.is_empty(), "a wait that failed has a failure");
        Self(failures)
    }
}

impl Deref for Failures {
    type Target = [Failure];

    fn deref(&self) -> &[Failure] {
        &self.0
    }
}

/// How a task kept the process from stopping well, by the name of each that did.
#[derive(Debug)]
pub enum Failure {
    /// It ended well, before the stop, which it was to run until.
    Ended(&'static str),
    /// It ended with an error.
    Failed(&'static str, Error),
    /// It panicked.
    Panicked(&'static str),
    /// These still ran at the deadline, in the order of their names: the first, then the rest.
    /// What each had spawned apart, such as a server's connections, may still be running.
    Unfinished { first: &'static str, rest: Vec<&'static str> },
}

impl Failure {
    /// `task`'s `end`, if it is a failure: any end before the stop, and an error or a panic after
    /// it. Not one that came well after the stop, which is done.
    fn of(task: &'static str, end: Result<End, JoinError>) -> Option<Self> {
        match end {
            Ok(End::Stopped) => None,
            Ok(End::Early) => Some(Self::Ended(task)),
            Ok(End::Failed(error)) => Some(Self::Failed(task, error)),
            Err(error) => {
                // Only the drop aborts a task, and then nothing joins it.
                assert!(error.is_panic(), "{task}: {error}");
                Some(Self::Panicked(task))
            },
        }
    }
}

impl Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended(task) => write!(formatter, "{task} ended before the stop"),
            Self::Failed(task, error) => write!(formatter, "{task}: {error}"),
            Self::Panicked(task) => write!(formatter, "{task} panicked"),
            Self::Unfinished { first, rest } => {
                write!(formatter, "still running at the deadline: {first}")?;
                rest.iter().try_for_each(|task| write!(formatter, ", {task}"))
            },
        }
    }
}

impl StdError for Failure {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Failed(_, error) => Some(error.as_ref()),
            Self::Ended(_) | Self::Panicked(_) | Self::Unfinished { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{future, time::Duration};

    use tokio::time::{Instant, sleep, timeout};

    use super::{Draining, Failure, Stop, TASKS_MAX, Tasks};

    /// A deadline that the tests' paused clock reaches at once, where nothing else is left to run.
    const DEADLINE: Duration = Duration::from_secs(20);

    /// A task that runs until the stop, then takes `rest` more to end well.
    async fn finishing(stop: Stop, rest: Duration) -> Result<(), super::Error> {
        stop.closed().await;
        sleep(rest).await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_guards_drop_brings_the_stop_and_every_clone_sees_it() {
        let (stop, guard) = super::new();
        let clone = stop.clone();
        assert!(!stop.is_closed());
        assert!(timeout(DEADLINE, clone.closed()).await.is_err());
        let closed = stop.closed();

        drop(guard);
        assert!(stop.is_closed());
        assert!(clone.is_closed());
        timeout(Duration::ZERO, closed).await.unwrap();
        timeout(Duration::ZERO, clone.closed()).await.unwrap();
        // A clone made after it sees it too.
        assert!(stop.clone().is_closed());
    }

    /// A child's guard brings the child alone, and the set's stop brings each child that hasn't
    /// come, so none comes after the set's.
    #[tokio::test(start_paused = true)]
    async fn a_child_comes_by_its_guard_or_with_the_set_and_never_after_it() {
        let tasks = Tasks::new();
        let (first, first_guard) = tasks.child();
        let (second, _second_guard) = tasks.child();

        drop(first_guard);
        assert!(first.is_closed());
        assert!(!second.is_closed());
        let stopping = tasks.stop();
        assert!(second.is_closed());
        stopping.wait(Instant::now()).await.unwrap();
    }

    /// A drain begins at its drain's drop, before the stop, or at the set's stop, and never after
    /// it, as a child does. Once begun, it is for good, and every clone sees it.
    #[tokio::test(start_paused = true)]
    async fn a_drain_begins_by_its_drop_or_with_the_set_and_never_after_it() {
        let tasks = Tasks::new();
        let (early, early_drain) = Draining::within(&tasks);
        let (late, _late_drain) = Draining::within(&tasks);
        let clone = early.clone();
        assert!(timeout(DEADLINE, early.begun()).await.is_err());

        drop(early_drain);
        assert!(early.has_begun());
        assert!(clone.has_begun());
        timeout(Duration::ZERO, clone.begun()).await.unwrap();
        assert!(!late.has_begun());
        let stopping = tasks.stop();
        assert!(late.has_begun());
        stopping.wait(Instant::now()).await.unwrap();
    }

    /// Each task runs until the set's stop, which `stop` brings.
    #[tokio::test(start_paused = true)]
    async fn tasks_that_finish_by_the_deadline_end_well() {
        let mut tasks = Tasks::new();
        let almost = DEADLINE.checked_sub(Duration::from_millis(1)).unwrap();
        tasks.spawn("quick", |stop| finishing(stop, Duration::ZERO));
        tasks.spawn("slow", |stop| finishing(stop, almost));

        let started = Instant::now();
        tasks.stop().wait(started + DEADLINE).await.unwrap();
        assert_eq!(started.elapsed(), almost);
    }

    /// As a request that never finishes keeps its server from finishing. Only those still
    /// running are named, in order, however they were spawned.
    #[tokio::test(start_paused = true)]
    async fn tasks_still_running_at_the_deadline_are_named() {
        let mut tasks = Tasks::new();
        let past = DEADLINE + Duration::from_millis(1);
        tasks.spawn("c", |stop| finishing(stop, past));
        tasks.spawn("b", |stop| finishing(stop, Duration::ZERO));
        tasks.spawn("a", |stop| finishing(stop, past));

        let started = Instant::now();
        let failures = tasks.stop().wait(started + DEADLINE).await.unwrap_err();
        assert_eq!(started.elapsed(), DEADLINE);
        assert!(
            matches!(&failures[..], [Failure::Unfinished { first: "a", rest }] if *rest == ["c"]),
            "{failures:?}",
        );
        assert_eq!(failures[0].to_string(), "still running at the deadline: a, c");
    }

    /// A task that fails during the wait doesn't cut the others short: one still finishes in its
    /// time, and one past it is named too, after the failure.
    #[tokio::test(start_paused = true)]
    async fn a_task_that_fails_after_the_stop_leaves_the_others_their_time() {
        let mut tasks = Tasks::new();
        let almost = DEADLINE.checked_sub(Duration::from_millis(1)).unwrap();
        tasks.spawn("finishing", |stop| finishing(stop, almost));
        tasks.spawn("failing", |stop| async move {
            stop.closed().await;
            Err("refused".into())
        });
        let started = Instant::now();
        let failures = tasks.stop().wait(started + DEADLINE).await.unwrap_err();
        assert_eq!(started.elapsed(), almost);
        let failures: Vec<_> = failures.iter().map(ToString::to_string).collect();
        assert_eq!(failures, ["failing: refused"]);

        let mut tasks = Tasks::new();
        tasks.spawn("running", |stop| finishing(stop, DEADLINE * 2));
        tasks.spawn("failing", |stop| async move {
            stop.closed().await;
            Err("refused".into())
        });
        let started = Instant::now();
        let failures = tasks.stop().wait(started + DEADLINE).await.unwrap_err();
        assert_eq!(started.elapsed(), DEADLINE);
        let failures: Vec<_> = failures.iter().map(ToString::to_string).collect();
        assert_eq!(failures, ["failing: refused", "still running at the deadline: running"]);
    }

    /// Each way that a task ends before the stop is a failure that names it, as each runs until
    /// the stop: well, with an error, and with a panic. Only the first error is the source.
    #[tokio::test(start_paused = true)]
    async fn a_task_that_ends_before_the_stop_is_a_failure_that_names_it() {
        use std::error::Error as _;

        let mut tasks = Tasks::new();
        tasks.spawn("ended", |_| async { Ok(()) });
        let failure = tasks.failure().await;
        assert!(matches!(failure, Failure::Ended("ended")), "{failure:?}");
        assert_eq!(failure.to_string(), "ended ended before the stop");
        assert!(failure.source().is_none());

        tasks.spawn("failed", |_| async { Err("bind".into()) });
        let failure = tasks.failure().await;
        assert_eq!(failure.to_string(), "failed: bind");
        assert_eq!(failure.source().unwrap().to_string(), "bind");

        tasks.spawn("panicked", |_| async { panic!("a bug") });
        let failure = tasks.failure().await;
        assert!(matches!(failure, Failure::Panicked("panicked")), "{failure:?}");
        assert_eq!(failure.to_string(), "panicked panicked");
        assert!(failure.source().is_none());
    }

    /// While every task runs, nothing fails, however long. A failure that comes later is seen.
    #[tokio::test(start_paused = true)]
    async fn no_failure_while_every_task_runs() {
        let mut tasks = Tasks::new();
        tasks.spawn("running", |stop| finishing(stop, Duration::ZERO));
        tasks.spawn("late", |_| async {
            sleep(DEADLINE * 2).await;
            Err("late".into())
        });

        assert!(timeout(DEADLINE, tasks.failure()).await.is_err());
        let failure = timeout(DEADLINE * 2, tasks.failure()).await.unwrap();
        assert_eq!(failure.to_string(), "late: late");
    }

    /// One that ended on its own before the stop, and is joined only after it, still ended
    /// before it.
    #[tokio::test(start_paused = true)]
    async fn a_task_that_ends_before_the_stop_is_judged_so_however_late_it_is_joined() {
        let mut tasks = Tasks::new();
        tasks.spawn("early", |_| future::ready(Ok(())));
        // Long enough for the task to end, and nothing joins it.
        sleep(Duration::from_millis(1)).await;

        let started = Instant::now();
        let failures = tasks.stop().wait(started + DEADLINE).await.unwrap_err();
        assert!(matches!(&failures[..], [Failure::Ended("early")]), "{failures:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_tasks_the_wait_ends_at_once() {
        Tasks::new().stop().wait(Instant::now()).await.unwrap();
    }

    /// With no task, nothing could fail, and the wait for a failure would be for good.
    #[tokio::test]
    #[should_panic = "no task to fail"]
    async fn the_wait_for_a_failure_needs_a_task() {
        let _unreached = Tasks::new().failure().await;
    }

    #[tokio::test]
    #[should_panic = "past: past the 16 tasks at most"]
    async fn no_more_than_the_most_tasks() {
        const NAMES: [&str; TASKS_MAX] =
            ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "a", "b", "c", "d", "e", "f"];
        let mut tasks = Tasks::new();
        for name in NAMES {
            tasks.spawn(name, |stop| finishing(stop, Duration::ZERO));
        }
        tasks.spawn("past", |stop| finishing(stop, Duration::ZERO));
    }

    #[tokio::test]
    #[should_panic = "twice: spawned twice"]
    async fn each_task_has_a_name_of_its_own() {
        let mut tasks = Tasks::new();
        tasks.spawn("twice", |stop| finishing(stop, Duration::ZERO));
        tasks.spawn("twice", |stop| finishing(stop, Duration::ZERO));
    }
}
