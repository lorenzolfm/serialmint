//! What `queries::outbox` and `Database::listen` hold on their own, on a clock that each test sets:
//! a message sent in a write that rolls back, or in an attempt that a retry replaces, leaves no row
//! and wakes nobody, a claim takes what is due under a token of its own that alone ends it, one
//! whose claim expired passes to the next, a failure puts it back for its pause and the last try
//! leaves it dead, and claims at once take disjoint messages. Each row is read back from outside
//! `Database`. Then the rules that are written twice, held to the table's: an address's, and an
//! error's. Last, the migration that numbered the messages already sent, and its down.sql.

use std::{
    collections::BTreeSet,
    num::{NonZeroU16, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use database::{
    Database, Error, WaitTimeout,
    listen::{Channel, Listener},
    lock::Lock,
    prelude::*,
    queries::outbox::{
        self, ADDRESS_SIZE_MAX, Address, CLAIM_FOR, Claim, Claimed, Counts, ERROR_SIZE_MAX, Hold,
        MessageId, OutboxError, Payload, PutBack, TRIES_MAX, Try,
    },
    testing::TestDatabase,
};
use proptest::{
    prelude::*,
    test_runner::{Config, TestRunner},
};
use serde_json::json;
use time::OffsetDateTime;
use tokio::{runtime::Runtime, time::timeout};
use tokio_postgres::{Client, NoTls, error::SqlState};

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// Far more than a notification takes to come.
const WAIT_MAX: Duration = Duration::from_secs(10);

/// What a test waits for a notification that doesn't come: far more than one that does takes.
const QUIET: Duration = Duration::from_millis(500);

const ADDRESS: Address = Address::new("a-message");
const OTHER: Address = Address::new("another-message");

const BATCH: NonZeroU16 = NonZeroU16::new(4).unwrap();

/// The microsecond `microseconds` after a time in 2026, which each test's clock reads.
fn at(microseconds: i64) -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH
        + time::Duration::seconds(1_762_599_960)
        + time::Duration::microseconds(microseconds)
}

/// `time` in microseconds of the epoch.
fn micros_of(time: OffsetDateTime) -> i64 {
    let microseconds = (time - OffsetDateTime::UNIX_EPOCH).whole_microseconds();
    i64::try_from(microseconds).unwrap_or_else(|_| unreachable!("{time}"))
}

fn microseconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or_else(|_| unreachable!("{duration:?}"))
}

/// What a helper here fails with, which its test unwraps.
type Failed = Box<dyn std::error::Error + Send + Sync>;

/// A database of the test's own, a `Database` whose clock reads what the test last set, and a
/// client that reads what committed, in READ COMMITTED, as it takes no part in what `Database`
/// serializes.
struct Setup {
    test_database: TestDatabase,
    database: Database,
    microseconds: Arc<AtomicI64>,
    client: Client,
}

impl Setup {
    async fn new() -> Result<Self, Failed> {
        let test_database = database::testing::test_database().await;
        let microseconds = Arc::new(AtomicI64::new(0));
        let database = database_at(&test_database, &microseconds, NonZeroUsize::MIN)?;
        let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
        tokio::spawn(connection);
        let isolation = "SET default_transaction_isolation = 'read committed'";
        client.batch_execute(isolation).await?;
        Ok(Self { test_database, database, microseconds, client })
    }

    /// Sets the clock to [`at`] `microseconds`.
    fn at(&self, microseconds: i64) {
        self.microseconds.store(microseconds, Ordering::SeqCst);
    }

    async fn send(
        &self,
        address: Address,
        payload: serde_json::Value,
    ) -> Result<MessageId, Failed> {
        let payload = Payload::new(payload)?;
        let sent = self
            .database
            .write(async |connection| outbox::send(connection, address, &payload).await);
        Ok(sent.await?)
    }

    async fn claim(&self, addresses: &[Address]) -> Result<Claim, Error> {
        self.database
            .write(async |connection| outbox::claim(connection, addresses, BATCH).await)
            .await
    }

    async fn count(&self, addresses: &[Address]) -> Result<Counts, Error> {
        self.database
            .read(async |connection| outbox::count_by_state(connection, addresses).await)
            .await
    }

    async fn finish(&self, hold: Hold) -> Result<bool, Error> {
        self.database.write(async |connection| outbox::finish(connection, hold).await).await
    }

    async fn fail(&self, hold: Hold, error: &str) -> Result<PutBack, Error> {
        let error = OutboxError::cut(error);
        self.database.write(async |connection| outbox::fail(connection, hold, &error).await).await
    }

    /// Each message, as the table holds it, in the order of its id.
    async fn rows(&self) -> Result<Vec<Row>, Failed> {
        let rows = self
            .client
            .query(
                "SELECT id, address::text, payload::text, attempts::smallint,
                   (EXTRACT(EPOCH FROM available_at) * 1000000)::bigint - $1, claim::text,
                   last_error::text, (EXTRACT(EPOCH FROM dead_at) * 1000000)::bigint - $1
                 FROM outbox ORDER BY id",
                &[&micros_of(at(0))],
            )
            .await?;
        let row = |row: &tokio_postgres::Row| -> Result<Row, Failed> {
            Ok(Row {
                id: row.get(0),
                address: row.get(1),
                payload: serde_json::from_str(row.get(2))?,
                attempts: row.get(3),
                available_at: row.get(4),
                claim: row.get::<_, Option<&str>>(5).map(uuid::Uuid::parse_str).transpose()?,
                last_error: row.get(6),
                dead_at: row.get(7),
            })
        };
        rows.iter().map(row).collect()
    }

    /// The message `id`, which the table holds.
    async fn row(&self, id: MessageId) -> Result<Row, Failed> {
        let rows = self.rows().await?;
        rows.into_iter().find(|row| row.id == *id).ok_or_else(|| format!("no {id:?}").into())
    }
}

/// A `Database` on `test_database` of at most `connections`, whose clock reads [`at`] what
/// `microseconds` holds.
fn database_at(
    test_database: &TestDatabase,
    microseconds: &Arc<AtomicI64>,
    connections: NonZeroUsize,
) -> Result<Database, database::BuildError> {
    let read = Arc::clone(microseconds);
    let clock = Arc::new(move || at(read.load(Ordering::SeqCst)));
    Database::build_with_clock(test_database.url(), connections, CONNECTION_WAIT_MAX, clock)
}

/// A message, as the table holds it: each time in microseconds after [`at`] 0.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    id: i64,
    address: String,
    payload: serde_json::Value,
    attempts: i16,
    available_at: i64,
    claim: Option<uuid::Uuid>,
    last_error: Option<String>,
    dead_at: Option<i64>,
}

/// The one message that `claim` took, or what it took instead.
fn one(claim: Claim) -> Result<Claimed, Vec<Claimed>> {
    let [claimed] = <[Claimed; 1]>::try_from(claim.messages)?;
    Ok(claimed)
}

async fn listening(setup: &Setup) -> Result<Listener, database::listen::Error> {
    setup.database.listen(Channel::Outbox).await
}

/// Whether a notification comes within [`QUIET`].
async fn notified_soon(listener: &mut Listener) -> Result<bool, database::listen::Ended> {
    match timeout(QUIET, listener.notified()).await {
        Ok(notified) => notified.map(|()| true),
        Err(_elapsed) => Ok(false),
    }
}

/// A send whose write then rolls back leaves no row, and wakes no listener. One that commits wakes
/// it once, its three sends folded into one notification, as they are identical, and the row holds
/// what was sent, due at once and never tried.
#[tokio::test]
async fn a_message_sent_in_a_write_that_rolls_back_leaves_no_row_and_wakes_nobody() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let payload = Payload::new(json!({"n": 1})).unwrap();

    let rolled_back = setup.database.write(async |connection| {
        outbox::send(connection, ADDRESS, &payload).await?;
        Err::<(), _>(Error::RowCount { expected: 1..=1, found: database::Found::Exactly(0) })
    });
    assert!(rolled_back.await.is_err());
    assert_eq!(setup.rows().await.unwrap(), []);
    assert!(!notified_soon(&mut listener).await.unwrap());

    setup.at(5);
    let sent = setup.database.write(async |connection| {
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(outbox::send(connection, ADDRESS, &payload).await?);
        }
        Ok(ids)
    });
    let ids = sent.await.unwrap();
    timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    assert_eq!(listener.drain().unwrap(), 0);
    assert!(!notified_soon(&mut listener).await.unwrap());

    let rows = setup.rows().await.unwrap();
    let mut expected: Vec<_> = ids
        .iter()
        .map(|id| Row {
            id: **id,
            address: "a-message".to_owned(),
            payload: json!({"n": 1}),
            attempts: 0,
            available_at: 5,
            claim: None,
            last_error: None,
            dead_at: None,
        })
        .collect();
    expected.sort_by_key(|row| row.id);
    assert_eq!(rows, expected);
}

/// Each send's id is greater than that of every send before it: of the same write, of a write that
/// committed, and of one that rolled back, whose id is a gap that no row holds. So the rows read in
/// the order that they were sent.
#[tokio::test]
async fn each_send_gives_an_id_greater_than_every_one_before_it() {
    let setup = Setup::new().await.unwrap();
    let payload = Payload::new(json!({"n": 1})).unwrap();

    let first = setup.send(ADDRESS, json!(1)).await.unwrap();
    let gap = AtomicI64::new(0);
    let rolled_back = setup.database.write(async |connection| {
        gap.store(*outbox::send(connection, ADDRESS, &payload).await?, Ordering::SeqCst);
        Err::<(), _>(Error::RowCount { expected: 1..=1, found: database::Found::Exactly(0) })
    });
    assert!(rolled_back.await.is_err());
    let gap = gap.into_inner();
    let together = setup.database.write(async |connection| {
        let second = outbox::send(connection, ADDRESS, &payload).await?;
        let third = outbox::send(connection, OTHER, &payload).await?;
        Ok((second, third))
    });
    let (second, third) = together.await.unwrap();
    let fourth = setup.send(ADDRESS, json!(4)).await.unwrap();

    assert!(*first < gap && gap < *second, "{first:?} {gap} {second:?}");
    assert!(second < third && third < fourth, "{second:?} {third:?} {fourth:?}");
    let rows = setup.rows().await.unwrap();
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    assert_eq!(ids, [*first, *second, *third, *fourth]);
}

/// Three commits wake a listener three times, unless it drains them: one wake-up, and the other
/// two drained, and none after.
#[tokio::test]
async fn a_drain_takes_the_notifications_that_came_already() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    for index in 0..3 {
        setup.send(ADDRESS, json!(index)).await.unwrap();
    }
    timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    // Each came at its commit, before the next send began.
    let mut drained = 0;
    timeout(WAIT_MAX, async {
        while drained < 2 {
            drained += listener.drain().unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(drained, 2);
    assert_eq!(listener.drain().unwrap(), 0);
    assert!(!notified_soon(&mut listener).await.unwrap());
}

/// A send in an attempt that then fails to serialize is replaced by the retry's: one row, and one
/// notification, of the attempt that committed.
#[tokio::test]
async fn a_message_sent_in_an_attempt_that_fails_to_serialize_is_one_row() {
    #[declare_sql_function]
    extern "SQL" {
        fn fail_with(sqlstate: diesel::sql_types::Text) -> diesel::sql_types::Integer;
    }

    let setup = Setup::new().await.unwrap();
    setup
        .client
        .batch_execute(
            "CREATE FUNCTION fail_with(sqlstate TEXT) RETURNS INT LANGUAGE plpgsql AS $$
             BEGIN
               RAISE EXCEPTION 'failed on purpose' USING ERRCODE = sqlstate;
             END $$",
        )
        .await
        .unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let payload = Payload::new(json!({"n": 1})).unwrap();
    let attempts = AtomicUsize::new(0);
    let replaced = std::sync::Mutex::new(None);

    let sent = setup.database.write(async |connection| {
        let id = outbox::send(connection, ADDRESS, &payload).await?;
        if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            *replaced.lock().unwrap() = Some(id);
            diesel::select(fail_with("40001")).load_one::<i32>(connection).await?;
        }
        Ok(id)
    });
    let id = sent.await.unwrap();

    assert_eq!(attempts.into_inner(), 2);
    let rows = setup.rows().await.unwrap();
    assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [*id]);
    // The replaced attempt's id is a gap, before the retry's.
    assert!(replaced.into_inner().unwrap().unwrap() < id);
    timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    assert!(!notified_soon(&mut listener).await.unwrap());
}

/// A claim takes up to its batch of what is due, the first due first, as a first try under a token
/// of its own, until `CLAIM_FOR` on, and says when the next is due: one past the batch that is due
/// already, and once each is claimed, the first claim's expiry. A finish deletes the message once.
#[tokio::test]
async fn a_claim_takes_its_batch_of_what_is_due_and_a_finish_deletes_it_once() {
    let setup = Setup::new().await.unwrap();
    let mut sent = Vec::new();
    for microseconds in 0..6 {
        setup.at(microseconds);
        sent.push(setup.send(ADDRESS, json!(microseconds)).await.unwrap());
    }

    setup.at(4);
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    let ids: Vec<_> = claim.messages.iter().map(Claimed::id).collect();
    let mut first = sent[..4].to_vec();
    first.sort();
    let mut claimed = ids.clone();
    claimed.sort();
    assert_eq!(claimed, first);
    assert!(claim.messages.iter().all(|message| message.tries().get() == 1));
    assert!(claim.messages.iter().all(|message| message.address() == ADDRESS));
    // The batch is full, and the message sent at 4 is due already, beside the one at 5.
    assert_eq!(claim.next_due, Some(at(4)));
    assert_eq!((claim.now, claim.buried), (at(4), 0));
    let rows = setup.rows().await.unwrap();
    let tokens: BTreeSet<_> = rows.iter().filter_map(|row| row.claim).collect();
    assert_eq!(tokens.len(), 1);
    for row in rows.iter().filter(|row| first.iter().any(|id| **id == row.id)) {
        assert_eq!((row.attempts, row.available_at), (1, 4 + microseconds(CLAIM_FOR)), "{row:?}");
    }
    let mut payloads: Vec<_> =
        claim.messages.iter().map(|message| message.payload().as_i64().unwrap()).collect();
    payloads.sort_unstable();
    assert_eq!(payloads, [0, 1, 2, 3]);

    setup.at(5);
    let rest = setup.claim(&[ADDRESS]).await.unwrap();
    let mut rest_ids: Vec<_> = rest.messages.iter().map(Claimed::id).collect();
    rest_ids.sort();
    let mut last = sent[4..].to_vec();
    last.sort();
    assert_eq!(rest_ids, last);
    // Each is claimed, so the next due is the first claim's expiry.
    assert_eq!(rest.next_due, Some(at(4) + CLAIM_FOR));
    assert_eq!(setup.claim(&[ADDRESS]).await.unwrap().messages, []);

    let hold = claim.messages[0].hold();
    assert!(setup.finish(hold).await.unwrap());
    assert!(!setup.finish(hold).await.unwrap());
    assert_eq!(setup.rows().await.unwrap().len(), 5);
}

/// A claim takes only the addresses that it names, and the next due that it gives is of those.
#[tokio::test]
async fn a_claim_takes_only_the_addresses_that_it_names() {
    let setup = Setup::new().await.unwrap();
    let other = setup.send(OTHER, json!("other")).await.unwrap();
    setup.at(1);
    let named = setup.send(ADDRESS, json!("named")).await.unwrap();

    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(one(claim.clone()).unwrap().id(), named);
    assert_eq!(claim.next_due, Some(at(1) + CLAIM_FOR));
    let both = setup.claim(&[ADDRESS, OTHER]).await.unwrap();
    let claimed = one(both).unwrap();
    assert_eq!((claimed.id(), claimed.address()), (other, OTHER));
}

/// A message is claimed by one claim at a time: not again while its claim holds, and once it
/// expires, by the next, as a second try under a new token. The first claim's finish and failure
/// then change nothing, and the second's finish deletes it.
#[tokio::test]
async fn an_expired_claim_passes_to_the_next_and_the_first_changes_nothing() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, json!({})).await.unwrap();
    let first = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();

    setup.at(microseconds(CLAIM_FOR) - 1);
    assert_eq!(setup.claim(&[ADDRESS]).await.unwrap().messages, []);
    setup.at(microseconds(CLAIM_FOR));
    let second = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!((second.id(), second.tries().get()), (id, 2));
    let row = setup.row(id).await.unwrap();
    assert_eq!((row.attempts, row.available_at), (2, 2 * microseconds(CLAIM_FOR)));

    assert!(!setup.finish(first.hold()).await.unwrap());
    assert_eq!(setup.fail(first.hold(), "late").await.unwrap(), PutBack::Lost);
    assert_eq!(setup.row(id).await.unwrap(), row);
    assert!(setup.finish(second.hold()).await.unwrap());
    assert_eq!(setup.rows().await.unwrap(), []);
}

/// Each failure puts the message back with its error, due again its pause on, before which no
/// claim takes it, and the last try leaves it dead, after which none does, however late.
#[tokio::test]
async fn a_failed_try_is_put_back_for_its_pause_and_the_last_leaves_it_dead() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, json!({})).await.unwrap();
    let mut now = 0;
    for tries in 1..TRIES_MAX {
        let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        assert_eq!(claimed.tries().get(), tries);
        now += 1;
        setup.at(now);
        let due = now + microseconds(claimed.tries().pause().unwrap());
        let error = format!("try {tries}");
        assert_eq!(
            setup.fail(claimed.hold(), &error).await.unwrap(),
            PutBack::Retry { at: at(due) }
        );
        let row = setup.row(id).await.unwrap();
        let state = (row.attempts, row.available_at, row.claim, row.last_error, row.dead_at);
        assert_eq!(state, (tries, due, None, Some(error), None));

        setup.at(due - 1);
        assert_eq!(setup.claim(&[ADDRESS]).await.unwrap().messages, []);
        now = due;
        setup.at(now);
    }

    let last = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!(last.tries(), Try::new(TRIES_MAX).unwrap());
    setup.at(now + 1);
    assert_eq!(setup.fail(last.hold(), "the last").await.unwrap(), PutBack::Dead);
    let row = setup.row(id).await.unwrap();
    let state = (row.attempts, row.claim, row.last_error.as_deref(), row.dead_at);
    assert_eq!(state, (TRIES_MAX, None, Some("the last"), Some(now + 1)));

    setup.at(now + microseconds(Duration::from_hours(24 * 365)));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((claim.messages, claim.buried, claim.next_due), (vec![], 0, None));
}

/// A last try whose claim expires is left dead by the next claim, with an error that says so, as
/// no try is left for it, and no worker would end it.
#[tokio::test]
async fn a_last_try_whose_claim_expires_is_buried_by_the_next_claim() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, json!({})).await.unwrap();
    let mut now = 0;
    for _ in 1..TRIES_MAX {
        let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        now += microseconds(claimed.tries().pause().unwrap());
        setup.fail(claimed.hold(), "failed").await.unwrap();
        setup.at(now);
    }
    let last = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!(last.tries(), Try::new(TRIES_MAX).unwrap());

    setup.at(now + microseconds(CLAIM_FOR) - 1);
    let early = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((early.messages, early.buried), (vec![], 0));
    setup.at(now + microseconds(CLAIM_FOR));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((claim.messages, claim.buried, claim.next_due), (vec![], 1, None));
    let row = setup.row(id).await.unwrap();
    let error = "the claim of its last try expired, as its worker died or ran past it";
    let state = (row.attempts, row.claim, row.last_error.as_deref(), row.dead_at);
    assert_eq!(state, (TRIES_MAX, None, Some(error), Some(now + microseconds(CLAIM_FOR))));
    assert!(!setup.finish(last.hold()).await.unwrap());
}

/// More last tries whose claim expired than one claim buries: it buries a batch, and claims none
/// of the rest, as no try is left them, and the next claim buries those.
#[tokio::test]
async fn a_last_try_past_what_a_claim_buries_is_never_claimed() {
    let setup = Setup::new().await.unwrap();
    // Due at the clock's 0, `at(0)`, so expired at 1.
    let expired = "INSERT INTO outbox (
                     address, payload, created_at, attempts, available_at, claim
                   ) SELECT 'a-message', '{}', due, 12, due, uuidv7()
                   FROM generate_series(1, 5),
                     (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due)";
    setup.client.batch_execute(expired).await.unwrap();
    assert_eq!(setup.rows().await.unwrap()[0].available_at, 0);
    setup.at(1);

    let first = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((first.messages, first.buried), (vec![], usize::from(BATCH.get())));
    let second = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((second.messages, second.buried, second.next_due), (vec![], 1, None));
    let rows = setup.rows().await.unwrap();
    assert!(rows.iter().all(|row| row.dead_at.is_some() && row.attempts == TRIES_MAX), "{rows:?}");
}

/// Each message is counted in its one state, by the addresses that a release's handlers take:
/// waiting where one takes it, sent, claimed or put back alike, unhandled where none does, and dead
/// once out of tries, whatever its address.
#[tokio::test]
async fn each_message_is_counted_in_its_state_by_the_addresses_handled() {
    let setup = Setup::new().await.unwrap();
    let claimed = setup.send(ADDRESS, json!({})).await.unwrap();
    let put_back = setup.send(ADDRESS, json!({})).await.unwrap();
    setup.send(OTHER, json!({})).await.unwrap();
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    let ids: BTreeSet<_> = claim.messages.iter().map(Claimed::id).collect();
    assert_eq!(ids, BTreeSet::from([claimed, put_back]));
    let hold = claim.messages.iter().find(|message| message.id() == put_back).unwrap().hold();
    assert!(matches!(setup.fail(hold, "refused").await.unwrap(), PutBack::Retry { .. }));
    let dead = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at
                ) VALUES ('a-message', '{}', now(), 12, now(), 'refused', now())";
    setup.client.batch_execute(dead).await.unwrap();

    let handled = setup.count(&[ADDRESS]).await.unwrap();
    assert_eq!(handled, Counts { waiting: 2, unhandled: 1, dead: 1 });
    let both = setup.count(&[ADDRESS, OTHER]).await.unwrap();
    assert_eq!(both, Counts { waiting: 3, unhandled: 0, dead: 1 });
    let none = setup.count(&[]).await.unwrap();
    assert_eq!(none, Counts { waiting: 0, unhandled: 3, dead: 1 });
}

/// How many messages [`claims_in_turns_take_disjoint_messages_and_never_fail_each_other`] sends,
/// and how many workers share them.
const MESSAGES: usize = 200;
const WORKERS: usize = 2;

/// A worker of that test: on a pool of its own, as a pod is, it claims a batch in its turn, again
/// and again, until a claim takes none, while the others do. The messages that it claimed, each
/// held, and how many claims it made. Each attempt of a claim is counted as it begins.
async fn claim_in_turns(
    database: Database,
    attempts: Arc<AtomicUsize>,
) -> Result<(Vec<Hold>, usize), Failed> {
    let mut turns = database.turns(Lock::OutboxClaim);
    let mut held = Vec::new();
    // A claim for each batch, and one that takes none.
    for claims in 1..=MESSAGES + 1 {
        let turn = turns.take().await?;
        let counted = Arc::clone(&attempts);
        let claim = database.write(async move |connection| {
            counted.fetch_add(1, Ordering::SeqCst);
            outbox::claim(connection, &[ADDRESS], BATCH).await
        });
        let claim = claim.await;
        turn.release().await?;
        let claim = claim?;
        if claim.messages.is_empty() {
            return Ok((held, claims));
        }
        held.extend(claim.messages.iter().map(Claimed::hold));
    }
    Err("more claims than messages".into())
}

/// Workers on pools of their own, as pods are, each claiming in its turn while the others do, take
/// disjoint messages that are every one sent, and no claim fails to serialize, so none runs again:
/// the turn keeps them apart. Two claims at once, under SERIALIZABLE, on a table this small, fail
/// each other whatever `SKIP LOCKED` skips, as the module of the queries says. Then each message
/// is finished by the claim that holds it.
#[tokio::test]
async fn claims_in_turns_take_disjoint_messages_and_never_fail_each_other() {
    let setup = Setup::new().await.unwrap();
    let payload = Payload::new(json!({})).unwrap();
    let sent = setup.database.write(async |connection| {
        let mut ids = Vec::with_capacity(MESSAGES);
        for _ in 0..MESSAGES {
            ids.push(outbox::send(connection, ADDRESS, &payload).await?);
        }
        Ok(ids)
    });
    let sent: BTreeSet<_> = sent.await.unwrap().into_iter().collect();
    assert_eq!(sent.len(), MESSAGES);

    let attempts = Arc::new(AtomicUsize::new(0));
    let workers: Vec<_> = (0..WORKERS)
        .map(|_| {
            let database =
                database_at(&setup.test_database, &setup.microseconds, NonZeroUsize::MIN).unwrap();
            tokio::spawn(claim_in_turns(database, Arc::clone(&attempts)))
        })
        .collect();
    let mut held = Vec::new();
    let mut claims = 0;
    for worker in workers {
        let (its_own, its_claims) = worker.await.unwrap().unwrap();
        assert!(!its_own.is_empty(), "each worker claims some");
        held.extend(its_own);
        claims += its_claims;
    }

    let taken: BTreeSet<_> = held.iter().map(|hold| hold.id()).collect();
    assert_eq!(taken.len(), held.len(), "a message claimed twice");
    assert_eq!(taken, sent);
    assert_eq!(attempts.load(Ordering::SeqCst), claims, "a claim ran again");
    for hold in held {
        assert!(setup.finish(hold).await.unwrap());
    }
    assert_eq!(setup.rows().await.unwrap(), []);
}

/// More than a notification holds, as the payload travels in the row: 20,000 bytes of JSON, sent
/// and claimed back whole.
#[tokio::test]
async fn a_payload_past_what_a_notification_holds_is_claimed_whole() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let large = json!({"text": "x".repeat(20_000)});
    setup.send(ADDRESS, large.clone()).await.unwrap();
    timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!(**claimed.payload(), large);
}

/// The session ends, as an administrator ends it, and the listener says so, rather than wait for
/// what will never come.
#[tokio::test]
async fn a_listener_whose_session_ends_says_so() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let ended = setup
        .client
        .query_one(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
             WHERE application_name = 'outbox listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(ended.get::<_, i64>(0), 1);
    let notified = timeout(WAIT_MAX, listener.notified()).await.unwrap();
    let ended = notified.unwrap_err().to_string();
    assert!(ended.starts_with("the session that listened ended"), "{ended}");
}

/// A few bytes of the address's alphabet and of what is next to it, as the rule is of each byte.
/// Short, so that it makes each kind often, and longer, past the most.
fn address() -> impl Strategy<Value = String> {
    let bytes = prop_oneof![
        4 => proptest::sample::select(b"az09-".to_vec()),
        1 => proptest::sample::select(b"AZ_ .`{/:".to_vec()),
    ];
    let short = proptest::collection::vec(bytes.clone(), 0..8);
    let long = proptest::collection::vec(prop_oneof![9 => Just(b'a'), 1 => bytes], 60..70);
    prop_oneof![short, long].prop_map(|bytes| bytes.into_iter().map(char::from).collect())
}

/// What an address is, as the test reads it, to check that the strategy makes each kind.
fn kind(address: &str) -> &'static str {
    if address.is_empty() {
        "empty"
    } else if address.len() > ADDRESS_SIZE_MAX {
        "long"
    } else if address.starts_with('-') || address.ends_with('-') || address.contains("--") {
        "a dash out of place"
    } else if address
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        "words"
    } else {
        "another byte"
    }
}

/// `Address::is_valid` takes an address exactly when the domain does, over generated addresses,
/// each of whose kinds comes up.
#[test]
fn an_address_is_valid_exactly_when_the_domain_takes_it() {
    let runtime = Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let select = "SELECT $1::text::outbox_address";

    let config = Config { cases: 512, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    let seen = std::cell::RefCell::new(BTreeSet::new());
    runner
        .run(&address(), |address| {
            seen.borrow_mut().insert(kind(&address));
            let taken = match runtime.block_on(setup.client.query_one(select, &[&address])) {
                Ok(_) => true,
                Err(error) if error.code() == Some(&SqlState::CHECK_VIOLATION) => false,
                Err(error) => return Err(TestCaseError::fail(error.to_string())),
            };
            prop_assert_eq!(Address::is_valid(&address), taken, "{:?}", address);
            Ok(())
        })
        .unwrap();

    let kinds = ["empty", "long", "a dash out of place", "words", "another byte"];
    assert_eq!(seen.into_inner(), kinds.into_iter().collect());
}

/// Text of what is next to each rule: NUL, characters of two and three bytes, and none, short so
/// that it makes each kind often, and longer, past the most in bytes.
fn error() -> impl Strategy<Value = String> {
    let chars = proptest::sample::select(vec!['x', ' ', '\0', '\u{e9}', '\u{20ac}']);
    let short = proptest::collection::vec(chars.clone(), 0..8);
    let long = proptest::collection::vec(prop_oneof![9 => Just('x'), 1 => chars], 1000..1100);
    prop_oneof![short, long].prop_map(|chars| chars.into_iter().collect())
}

/// `OutboxError::cut` makes a value that the `outbox_error` domain takes of any text, and the text
/// as it was where the domain takes that already.
#[test]
fn a_cut_error_is_one_that_the_domain_takes_and_is_the_text_where_it_takes_that() {
    let runtime = Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let select = "SELECT $1::text::outbox_error";
    let domain_takes = async |text: &str| match setup.client.query_one(select, &[&text]).await {
        Ok(_) => Ok(true),
        Err(error) => match error.code() {
            Some(&SqlState::CHECK_VIOLATION | &SqlState::CHARACTER_NOT_IN_REPERTOIRE) => Ok(false),
            _ => Err(error),
        },
    };

    let config = Config { cases: 512, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    let (kept, changed) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    runner
        .run(&error(), |text| {
            let cut = OutboxError::cut(&text);
            let as_is = runtime
                .block_on(domain_takes(&text))
                .map_err(|error| TestCaseError::fail(error.to_string()))?;
            prop_assert!(runtime.block_on(domain_takes(&cut)).unwrap(), "{:?}", text);
            if as_is {
                kept.set(kept.get() + 1);
                prop_assert_eq!(&*cut, text.as_str());
            } else {
                changed.set(changed.get() + 1);
                prop_assert!(cut.len() <= ERROR_SIZE_MAX);
            }
            Ok(())
        })
        .unwrap();

    assert!(kept.get() > 0 && changed.get() > 0, "{} {}", kept.get(), changed.get());
}

/// The migration that gave each message a sequence's id, and its down.sql, on the database's own
/// table, as `include_str!` takes them from where diesel does.
const SERIAL_UP: &str =
    include_str!("../../migrations/2026-11-12-150000-0000_outbox_incremental_id/up.sql");
const SERIAL_DOWN: &str =
    include_str!("../../migrations/2026-11-12-150000-0000_outbox_incremental_id/down.sql");

/// The migration after it, which renamed the domains that its down.sql names, so that one runs
/// after this one's down.sql, and the code, which reads the new names, after its up.sql.
const NAMES_UP: &str = include_str!("../../migrations/2026-11-12-160000-0000_names_in_full/up.sql");
const NAMES_DOWN: &str =
    include_str!("../../migrations/2026-11-12-160000-0000_names_in_full/down.sql");

/// Each message, as the table holds it, but for its id, in the order of its id.
const ROWS_BUT_THE_ID: &str = "SELECT (to_jsonb(outbox) - 'id')::text FROM outbox ORDER BY id";

/// On a table of uuids that holds messages already, sent in another order than their rows, two of
/// them at one time, and of each state: the migration numbers them from 1, in the order that they
/// were sent, by their time and then their uuid, each as it was, and the next send's id is past
/// them. Its down.sql gives each a uuidv7 of its time again, each as it was.
#[tokio::test]
async fn the_migration_numbers_the_messages_already_sent_in_the_order_that_they_were_sent() {
    let setup = Setup::new().await.unwrap();
    setup.client.batch_execute(NAMES_DOWN).await.unwrap();
    setup.client.batch_execute(SERIAL_DOWN).await.unwrap();
    let sent = "INSERT INTO outbox (
                  id, address, payload, created_at, attempts, available_at, claim, last_error,
                  dead_at
                ) VALUES
                  ('01a1bb07-9a00-7000-8000-000000000002', 'a-message', '{\"n\": 3}',
                   '2026-11-08 12:00:01+00', 1, '2026-11-08 12:01:11+00',
                   '01a1bb07-9a00-7000-8000-0000000000c1', NULL, NULL),
                  ('01a1bb07-9a00-7000-8000-000000000001', 'a-message', '{\"n\": 2}',
                   '2026-11-08 12:00:01+00', 0, '2026-11-08 12:00:01+00', NULL, NULL, NULL),
                  ('01a1bb07-9a00-7000-8000-000000000003', 'another-message', '{\"n\": 4}',
                   '2026-11-08 12:00:02+00', 2, '2026-11-08 12:00:06+00', NULL, 'refused', NULL),
                  ('01a1bb07-9a00-7000-8000-000000000000', 'a-message', '{\"n\": 1}',
                   '2026-11-08 12:00:00+00', 12, '2026-11-08 12:00:00+00', NULL, 'refused',
                   '2026-11-08 12:30:00+00')";
    setup.client.batch_execute(sent).await.unwrap();
    let in_order = "SELECT (to_jsonb(outbox) - 'id')::text FROM outbox ORDER BY created_at, id";
    let rows = |rows: Vec<tokio_postgres::Row>| -> Vec<serde_json::Value> {
        rows.iter().map(|row| serde_json::from_str(row.get(0)).unwrap()).collect()
    };
    let before = rows(setup.client.query(in_order, &[]).await.unwrap());
    let payloads: Vec<_> = before.iter().map(|row| row["payload"]["n"].clone()).collect();
    assert_eq!(payloads, [json!(1), json!(2), json!(3), json!(4)]);

    setup.client.batch_execute(SERIAL_UP).await.unwrap();
    setup.client.batch_execute(NAMES_UP).await.unwrap();
    let ids = setup.client.query("SELECT id FROM outbox ORDER BY id", &[]).await.unwrap();
    let ids: Vec<i64> = ids.iter().map(|row| row.get(0)).collect();
    assert_eq!(ids, [1, 2, 3, 4]);
    assert_eq!(rows(setup.client.query(ROWS_BUT_THE_ID, &[]).await.unwrap()), before);
    let next = setup.send(ADDRESS, json!({"n": 5})).await.unwrap();
    assert_eq!(*next, 5);

    setup.client.batch_execute("DELETE FROM outbox WHERE id = 5").await.unwrap();
    setup.client.batch_execute(NAMES_DOWN).await.unwrap();
    setup.client.batch_execute(SERIAL_DOWN).await.unwrap();
    // By what each holds, as the two of one time have new uuids, in either order.
    let by_payload = "SELECT (to_jsonb(outbox) - 'id')::text FROM outbox ORDER BY payload";
    assert_eq!(rows(setup.client.query(by_payload, &[]).await.unwrap()), before);
    // Within a second, as the clock that uuidv7 reads has moved on since the one that its shift
    // was taken from.
    let times = "SELECT count(*) FROM outbox
                  WHERE uuid_extract_timestamp(id) - created_at
                    BETWEEN INTERVAL '0' AND INTERVAL '1 second'";
    assert_eq!(setup.client.query_one(times, &[]).await.unwrap().get::<_, i64>(0), 4);
}
