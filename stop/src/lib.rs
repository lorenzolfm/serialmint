#[cfg(doctest)]
mod doctests;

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

pub type Error = Box<dyn StdError + Send + Sync>;

pub const TASKS_MAX: usize = 16;

#[must_use = "dropping the guard brings the stop"]
pub fn new() -> (Stop, Guard) {
    let token = CancellationToken::new();
    (Stop(token.clone()), Guard(token))
}

#[derive(Clone, Debug)]
pub struct Stop(CancellationToken);

impl Stop {
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        self.0.clone().cancelled_owned()
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.0.is_cancelled()
    }
}

#[derive(Debug)]
pub struct Guard(CancellationToken);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Clone, Debug)]
pub struct Draining(Stop);

impl Draining {
    #[must_use = "dropping the drain begins it"]
    pub fn within(tasks: &Tasks) -> (Self, Drain) {
        let (stop, guard) = tasks.child();
        (Self(stop), Drain { _guard: guard })
    }

    #[must_use]
    pub fn has_begun(&self) -> bool {
        self.0.is_closed()
    }

    pub fn begun(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        self.0.closed()
    }
}

#[derive(Debug)]
pub struct Drain {
    _guard: Guard,
}

pub struct Tasks {
    guard: Guard,
    stop: Stop,
    set: Set,
}

impl Tasks {
    #[expect(
        clippy::new_without_default,
        reason = "a set is made where its stop is to come, and is no value of nothing"
    )]
    #[must_use = "dropping the set brings its stop"]
    pub fn new() -> Self {
        let (stop, guard) = new();
        Self { guard, stop, set: Set { running: JoinSet::new(), names: HashMap::new() } }
    }

    #[must_use = "dropping the guard brings the stop"]
    pub fn child(&self) -> (Stop, Guard) {
        let token = self.stop.0.child_token();
        (Stop(token.clone()), Guard(token))
    }

    pub fn spawn<T>(&mut self, name: &'static str, task: impl FnOnce(Stop) -> T)
    where
        T: Future<Output = Result<(), Error>> + Send + 'static,
    {
        let Set { running, names } = &mut self.set;
        assert!(names.len() < TASKS_MAX, "{name}: past the {TASKS_MAX} tasks at most");
        assert!(!names.values().any(|named| *named == name), "{name}: spawned twice");
        let task = task(self.stop.clone());
        let stop = self.stop.clone();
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

    pub async fn failure(&mut self) -> Failure {
        let Some(joined) = self.set.running.join_next_with_id().await else {
            unreachable!("no task to fail: none was spawned, or each has failed already");
        };
        let (task, end) = self.set.end(joined);
        let Some(failure) = Failure::of(task, end) else {
            unreachable!("{task}: ended after a stop that the set holds back");
        };
        failure
    }

    #[must_use = "dropping what waits aborts every task"]
    pub fn stop(self) -> Stopping {
        let Self { guard, stop: _, set } = self;
        drop(guard);
        Stopping(set)
    }
}

pub struct Stopping(Set);

impl Stopping {
    pub async fn wait(self, deadline: Instant) -> Result<(), Failures> {
        let Self(mut set) = self;
        let mut failures = Vec::with_capacity(TASKS_MAX + 1);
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

struct Set {
    running: JoinSet<End>,
    names: HashMap<Id, &'static str>,
}

impl Set {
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

enum End {
    Stopped,
    Early,
    Failed(Error),
}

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

#[derive(Debug)]
pub enum Failure {
    Ended(&'static str),
    Failed(&'static str, Error),
    Panicked(&'static str),
    Unfinished { first: &'static str, rest: Vec<&'static str> },
}

impl Failure {
    fn of(task: &'static str, end: Result<End, JoinError>) -> Option<Self> {
        match end {
            Ok(End::Stopped) => None,
            Ok(End::Early) => Some(Self::Ended(task)),
            Ok(End::Failed(error)) => Some(Self::Failed(task, error)),
            Err(error) => {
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

    const DEADLINE: Duration = Duration::from_secs(20);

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
        assert!(stop.clone().is_closed());
    }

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

    #[tokio::test(start_paused = true)]
    async fn a_task_that_ends_before_the_stop_is_judged_so_however_late_it_is_joined() {
        let mut tasks = Tasks::new();
        tasks.spawn("early", |_| future::ready(Ok(())));
        sleep(Duration::from_millis(1)).await;

        let started = Instant::now();
        let failures = tasks.stop().wait(started + DEADLINE).await.unwrap_err();
        assert!(matches!(&failures[..], [Failure::Ended("early")]), "{failures:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_tasks_the_wait_ends_at_once() {
        Tasks::new().stop().wait(Instant::now()).await.unwrap();
    }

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
