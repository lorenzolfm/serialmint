#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use proptest::strategy::Strategy as _;

use database::Run as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const QUIET: std::time::Duration = std::time::Duration::from_millis(500);

const ADDRESS: database::queries::outbox::Address =
    database::queries::outbox::Address::new("a-message");
const OTHER: database::queries::outbox::Address =
    database::queries::outbox::Address::new("another-message");

const LAST: i16 = database::queries::outbox::Policy::DEFAULT.tries_max().cast_signed();

const LASTING: database::queries::outbox::Kind = database::queries::outbox::Kind::Lasting;

const BATCH: std::num::NonZeroU16 = std::num::NonZeroU16::new(4).unwrap();

fn batches(addresses: &[database::queries::outbox::Address]) -> database::queries::outbox::Rooms {
    let batch = |&address| database::queries::outbox::AddressRoom {
        address,
        room: database::queries::outbox::Room::Open(
            database::queries::outbox::OpenRoom::Concurrent(BATCH),
        ),
    };
    database::queries::outbox::Rooms::new(addresses.iter().map(batch).collect())
        .unwrap_or_else(|error| unreachable!("{error}"))
}

fn at(microseconds: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH
        + time::Duration::seconds(1_762_599_960)
        + time::Duration::microseconds(microseconds)
}

fn micros_of(time: time::OffsetDateTime) -> i64 {
    let microseconds = (time - time::OffsetDateTime::UNIX_EPOCH).whole_microseconds();
    i64::try_from(microseconds).unwrap_or_else(|_| unreachable!("{time}"))
}

fn microseconds(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or_else(|_| unreachable!("{duration:?}"))
}

type Failed = Box<dyn std::error::Error + Send + Sync>;

struct Setup {
    test_database: database::testing::TestDatabase,
    database: database_runtime::Database,
    sessions: database_runtime::Sessions,
    microseconds: std::sync::Arc<std::sync::atomic::AtomicI64>,
    client: tokio_postgres::Client,
}

impl Setup {
    async fn new() -> Result<Self, Failed> {
        let test_database = database::testing::test_database().await;
        let microseconds = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
        let database = database_at(&test_database, &microseconds, std::num::NonZeroU16::MIN);
        let (sessions, _close_sessions) =
            database_runtime::Sessions::new(test_database.database_url());
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
        tokio::spawn(connection);
        let isolation = "SET default_transaction_isolation = 'read committed'";
        client.batch_execute(isolation).await?;
        Ok(Self { test_database, database, sessions, microseconds, client })
    }

    fn at(&self, microseconds: i64) {
        self.microseconds.store(microseconds, std::sync::atomic::Ordering::SeqCst);
    }

    fn reconnect(&mut self) {
        self.database =
            database_at(&self.test_database, &self.microseconds, std::num::NonZeroU16::MIN);
    }

    async fn vacuum_until_all_visible(&self) -> Result<(), Failed> {
        const VACUUMS_MAX: usize = 1000;

        let visible = tokio::time::timeout(WAIT_MAX, async {
            for _ in 0..VACUUMS_MAX {
                self.client.batch_execute("VACUUM ANALYZE outbox").await?;
                let visible: bool = self
                    .client
                    .query_one(
                        "SELECT relpages > 0 AND relallvisible = relpages FROM pg_class
                         WHERE oid = 'outbox'::regclass",
                        &[],
                    )
                    .await?
                    .get(0);
                if visible {
                    return Ok::<bool, Failed>(true);
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Ok(false)
        })
        .await??;
        assert!(visible, "expected a vacuum to mark each page of outbox all-visible");
        Ok(())
    }

    async fn flush_statistics(&mut self) -> Result<(), Failed> {
        const POLLS_MAX: usize = 1000;

        self.reconnect();

        let closed = tokio::time::timeout(WAIT_MAX, async {
            for _ in 0..POLLS_MAX {
                let active: i64 = self
                    .client
                    .query_one(
                        "SELECT count(*) FROM pg_stat_activity
                         WHERE datname = current_database()
                           AND application_name = 'test'
                           AND pid <> pg_backend_pid()",
                        &[],
                    )
                    .await?
                    .get(0);
                if active == 0 {
                    return Ok::<bool, Failed>(true);
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Ok(false)
        })
        .await??;
        assert!(closed, "expected the test pool backend to close and flush pg_stat");

        self.client.batch_execute("SELECT pg_stat_clear_snapshot();").await?;
        Ok(())
    }

    async fn send(
        &self,
        address: database::queries::outbox::Address,
        payload: serde_json::Value,
    ) -> Result<database::queries::outbox::MessageId, Failed> {
        self.send_kind(address, payload, LASTING).await
    }

    async fn send_serial(
        &self,
        address: database::queries::outbox::Address,
        payload: serde_json::Value,
    ) -> Result<database::queries::outbox::MessageId, Failed> {
        let payload = database::queries::outbox::Payload::new(payload)?;
        let sent = self.database.write(async |connection| {
            database::queries::outbox::send(
                connection,
                address,
                &payload,
                LASTING,
                database::queries::outbox::Policy::DEFAULT,
                database::queries::outbox::Concurrency::Serial,
            )
            .await
        });
        Ok(sent.await?)
    }

    async fn send_kind(
        &self,
        address: database::queries::outbox::Address,
        payload: serde_json::Value,
        kind: database::queries::outbox::Kind,
    ) -> Result<database::queries::outbox::MessageId, Failed> {
        self.send_under(address, payload, kind, database::queries::outbox::Policy::DEFAULT).await
    }

    async fn send_under(
        &self,
        address: database::queries::outbox::Address,
        payload: serde_json::Value,
        kind: database::queries::outbox::Kind,
        policy: database::queries::outbox::Policy,
    ) -> Result<database::queries::outbox::MessageId, Failed> {
        let payload = database::queries::outbox::Payload::new(payload)?;
        let sent = self.database.write(async |connection| {
            database::queries::outbox::send(
                connection,
                address,
                &payload,
                kind,
                policy,
                database::queries::outbox::Concurrency::Concurrent,
            )
            .await
        });
        Ok(sent.await?)
    }

    async fn claim(
        &self,
        addresses: &[database::queries::outbox::Address],
    ) -> Result<database::queries::outbox::Claim, database::Error> {
        let rooms = batches(addresses);
        self.database
            .write(async |connection| database::queries::outbox::claim(connection, &rooms).await)
            .await
    }

    async fn claim_of(
        &self,
        rooms: &[database::queries::outbox::AddressRoom],
    ) -> Result<database::queries::outbox::Claim, database::Error> {
        let rooms = database::queries::outbox::Rooms::new(rooms.to_vec())
            .unwrap_or_else(|error| unreachable!("{error}"));
        self.database
            .write(async |connection| database::queries::outbox::claim(connection, &rooms).await)
            .await
    }

    async fn maintain(
        &self,
        addresses: &[database::queries::outbox::Address],
    ) -> Result<database::queries::outbox::Maintenance, database::Error> {
        self.database
            .write(async |connection| {
                database::queries::outbox::maintain(connection, addresses).await
            })
            .await
    }

    async fn count(
        &self,
        addresses: &[database::queries::outbox::Address],
    ) -> Result<database::queries::outbox::Counts, database::Error> {
        self.database
            .read(async |connection| {
                database::queries::outbox::count_by_state(connection, addresses).await
            })
            .await
    }

    async fn finish(&self, hold: database::queries::outbox::Hold) -> Result<bool, database::Error> {
        self.database
            .write(async |connection| database::queries::outbox::finish(connection, hold).await)
            .await
    }

    async fn fail(
        &self,
        hold: database::queries::outbox::Hold,
        error: &str,
    ) -> Result<database::queries::outbox::PutBack, database::Error> {
        let error = database::queries::outbox::OutboxError::cut(error);
        self.database
            .write(async |connection| {
                database::queries::outbox::fail(connection, hold, &error).await
            })
            .await
    }

    async fn revive(
        &self,
        id: database::queries::outbox::MessageId,
        addresses: &[database::queries::outbox::Address],
    ) -> Result<database::queries::outbox::Revival, database::Error> {
        self.database
            .write(async |connection| {
                database::queries::outbox::revive(connection, id, addresses).await
            })
            .await
    }

    async fn dead(
        &self,
        address: Option<database::queries::outbox::Address>,
        after: Option<database::queries::outbox::MessageId>,
    ) -> Result<database::queries::outbox::DeadPage, database::Error> {
        self.database
            .read(async |connection| {
                database::queries::outbox::list_dead(connection, address, after).await
            })
            .await
    }

    async fn dead_metadata(
        &self,
        address: Option<database::queries::outbox::Address>,
        after: Option<database::queries::outbox::MessageId>,
    ) -> Result<database::Page<database::queries::outbox::DeadMetadata>, database::Error> {
        self.database
            .read(async |connection| {
                database::queries::outbox::list_dead_metadata(connection, address, after).await
            })
            .await
    }

    async fn dead_after_one_try(
        &self,
        address: database::queries::outbox::Address,
        error: &str,
    ) -> Result<database::queries::outbox::MessageId, Failed> {
        let id = self.send_under(address, serde_json::json!({}), LASTING, policy(1, 1, 1)).await?;
        let claim = self.claim(&[address]).await?;
        let claimed = claim.messages.into_iter().find(|claimed| claimed.id() == id);
        let claimed = claimed.ok_or_else(|| format!("{id:?} not claimed"))?;
        let put = self.fail(claimed.hold(), error).await?;
        if put != database::queries::outbox::PutBack::Dead {
            return Err(format!("{id:?}: {put:?}").into());
        }
        Ok(id)
    }

    async fn rows(&self) -> Result<Vec<Row>, Failed> {
        let rows = self
            .client
            .query(
                "SELECT id, address::text, payload::text, attempts::smallint,
                   (EXTRACT(EPOCH FROM available_at) * 1000000)::bigint - $1, claim::text,
                   last_error::text, (EXTRACT(EPOCH FROM dead_at) * 1000000)::bigint - $1,
                   (EXTRACT(EPOCH FROM expires_at) * 1000000)::bigint - $1,
                   (EXTRACT(EPOCH FROM expired_at) * 1000000)::bigint - $1, revivals::integer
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
                expires_at: row.get(8),
                expired_at: row.get(9),
                revivals: row.get(10),
            })
        };
        rows.iter().map(row).collect()
    }

    async fn row(&self, id: database::queries::outbox::MessageId) -> Result<Row, Failed> {
        let rows = self.rows().await?;
        rows.into_iter().find(|row| row.id == *id).ok_or_else(|| format!("no {id:?}").into())
    }
}

fn policy(tries_max: u16, first_ms: u64, max_ms: u64) -> database::queries::outbox::Policy {
    database::queries::outbox::Policy::new(
        tries_max,
        std::time::Duration::from_millis(first_ms),
        std::time::Duration::from_millis(max_ms),
    )
    .unwrap_or_else(|error| unreachable!("{error}"))
}

fn database_at(
    test_database: &database::testing::TestDatabase,
    microseconds: &std::sync::Arc<std::sync::atomic::AtomicI64>,
    connections: std::num::NonZeroU16,
) -> database_runtime::Database {
    let read = std::sync::Arc::clone(microseconds);
    let clock = std::sync::Arc::new(move || at(read.load(std::sync::atomic::Ordering::SeqCst)));
    let (database, _close) = database_runtime::Database::build_with_clock(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", connections, CONNECTION_WAIT_MAX),
        clock,
        database::Budgeting::WhenScoped,
    );
    database
}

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
    expires_at: Option<i64>,
    expired_at: Option<i64>,
    revivals: i32,
}

fn one(
    claim: database::queries::outbox::Claim,
) -> Result<database::queries::outbox::Claimed, Vec<database::queries::outbox::Claimed>> {
    let [claimed] = <[database::queries::outbox::Claimed; 1]>::try_from(claim.messages)?;
    Ok(claimed)
}

async fn listening(
    setup: &Setup,
) -> Result<database_runtime::listen::Listener, database_runtime::listen::Error> {
    setup.sessions.listen(database::listen::Channel::Outbox).await
}

async fn notified_soon(
    listener: &mut database_runtime::listen::Listener,
) -> Result<bool, database_runtime::listen::Ended> {
    match tokio::time::timeout(QUIET, listener.notified()).await {
        Ok(notified) => notified.map(|()| true),
        Err(_elapsed) => Ok(false),
    }
}

#[tokio::test]
async fn a_message_sent_in_a_write_that_rolls_back_leaves_no_row_and_wakes_nobody() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let payload = database::queries::outbox::Payload::new(serde_json::json!({"n": 1})).unwrap();

    let rolled_back = setup.database.write(async |connection| {
        database::queries::outbox::send(
            connection,
            ADDRESS,
            &payload,
            LASTING,
            database::queries::outbox::Policy::DEFAULT,
            database::queries::outbox::Concurrency::Concurrent,
        )
        .await?;
        Err::<(), _>(database::Error::RowCount {
            expected: 1..=1,
            found: database::Found::Exactly(0),
        })
    });
    assert!(rolled_back.await.is_err());
    assert_eq!(setup.rows().await.unwrap(), []);
    assert!(!notified_soon(&mut listener).await.unwrap());

    setup.at(5);
    let sent = setup.database.write(async |connection| {
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(
                database::queries::outbox::send(
                    connection,
                    ADDRESS,
                    &payload,
                    LASTING,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?,
            );
        }
        Ok(ids)
    });
    let ids = sent.await.unwrap();
    tokio::time::timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    assert_eq!(listener.drain().unwrap(), 0);
    assert!(!notified_soon(&mut listener).await.unwrap());

    let rows = setup.rows().await.unwrap();
    let mut expected: Vec<_> = ids
        .iter()
        .map(|id| Row {
            id: **id,
            address: "a-message".to_owned(),
            payload: serde_json::json!({"n": 1}),
            attempts: 0,
            available_at: 5,
            claim: None,
            last_error: None,
            dead_at: None,
            expires_at: None,
            expired_at: None,
            revivals: 0,
        })
        .collect();
    expected.sort_by_key(|row| row.id);
    assert_eq!(rows, expected);
}

#[tokio::test]
async fn each_send_gives_an_id_greater_than_every_one_before_it() {
    let setup = Setup::new().await.unwrap();
    let payload = database::queries::outbox::Payload::new(serde_json::json!({"n": 1})).unwrap();

    let first = setup.send(ADDRESS, serde_json::json!(1)).await.unwrap();
    let gap = std::sync::atomic::AtomicI64::new(0);
    let rolled_back = setup.database.write(async |connection| {
        gap.store(
            *database::queries::outbox::send(
                connection,
                ADDRESS,
                &payload,
                LASTING,
                database::queries::outbox::Policy::DEFAULT,
                database::queries::outbox::Concurrency::Concurrent,
            )
            .await?,
            std::sync::atomic::Ordering::SeqCst,
        );
        Err::<(), _>(database::Error::RowCount {
            expected: 1..=1,
            found: database::Found::Exactly(0),
        })
    });
    assert!(rolled_back.await.is_err());
    let gap = gap.into_inner();
    let together = setup.database.write(async |connection| {
        let second = database::queries::outbox::send(
            connection,
            ADDRESS,
            &payload,
            LASTING,
            database::queries::outbox::Policy::DEFAULT,
            database::queries::outbox::Concurrency::Concurrent,
        )
        .await?;
        let third = database::queries::outbox::send(
            connection,
            OTHER,
            &payload,
            LASTING,
            database::queries::outbox::Policy::DEFAULT,
            database::queries::outbox::Concurrency::Concurrent,
        )
        .await?;
        Ok((second, third))
    });
    let (second, third) = together.await.unwrap();
    let fourth = setup.send(ADDRESS, serde_json::json!(4)).await.unwrap();

    assert!(*first < gap && gap < *second, "{first:?} {gap} {second:?}");
    assert!(second < third && third < fourth, "{second:?} {third:?} {fourth:?}");
    let rows = setup.rows().await.unwrap();
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    assert_eq!(ids, [*first, *second, *third, *fourth]);
}

#[tokio::test]
async fn a_drain_takes_the_notifications_that_came_already() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    for index in 0..3 {
        setup.send(ADDRESS, serde_json::json!(index)).await.unwrap();
    }
    tokio::time::timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    let mut drained = 0;
    tokio::time::timeout(WAIT_MAX, async {
        while drained < 2 {
            drained += listener.drain().unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(drained, 2);
    assert_eq!(listener.drain().unwrap(), 0);
    assert!(!notified_soon(&mut listener).await.unwrap());
}

#[tokio::test]
async fn a_message_sent_in_an_attempt_that_fails_to_serialize_is_one_row() {
    #[diesel::expression::functions::declare_sql_function]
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
    let payload = database::queries::outbox::Payload::new(serde_json::json!({"n": 1})).unwrap();
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let replaced = std::sync::Mutex::new(None);

    let sent = setup.database.write(async |connection| {
        let id = database::queries::outbox::send(
            connection,
            ADDRESS,
            &payload,
            LASTING,
            database::queries::outbox::Policy::DEFAULT,
            database::queries::outbox::Concurrency::Concurrent,
        )
        .await?;
        if attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            *replaced.lock().unwrap() = Some(id);
            diesel::select(fail_with("40001")).load_one::<i32>(connection).await?;
        }
        Ok(id)
    });
    let id = sent.await.unwrap();

    assert_eq!(attempts.into_inner(), 2);
    let rows = setup.rows().await.unwrap();
    assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [*id]);
    assert!(replaced.into_inner().unwrap().unwrap() < id);
    tokio::time::timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    assert!(!notified_soon(&mut listener).await.unwrap());
}

#[tokio::test]
async fn a_claim_takes_its_batch_of_what_is_due_and_a_finish_deletes_it_once() {
    let setup = Setup::new().await.unwrap();
    let mut sent = Vec::new();
    for microseconds in 0..6 {
        setup.at(microseconds);
        sent.push(setup.send(ADDRESS, serde_json::json!(microseconds)).await.unwrap());
    }

    setup.at(4);
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    let ids: Vec<_> = claim.messages.iter().map(database::queries::outbox::Claimed::id).collect();
    let mut first = sent[..4].to_vec();
    first.sort();
    let mut claimed = ids.clone();
    claimed.sort();
    assert_eq!(claimed, first);
    assert!(claim.messages.iter().all(|message| message.tries().get() == 1));
    assert!(claim.messages.iter().all(|message| message.address() == ADDRESS));
    assert_eq!(claim.next_due, Some(at(5)));
    assert_eq!(claim.now, at(4));
    let rows = setup.rows().await.unwrap();
    let tokens: std::collections::BTreeSet<_> = rows.iter().filter_map(|row| row.claim).collect();
    assert_eq!(tokens.len(), 1);
    for row in rows.iter().filter(|row| first.iter().any(|id| **id == row.id)) {
        assert_eq!(
            (row.attempts, row.available_at),
            (1, 4 + microseconds(database::queries::outbox::CLAIM_FOR)),
            "{row:?}"
        );
    }
    let mut payloads: Vec<_> =
        claim.messages.iter().map(|message| message.payload().as_i64().unwrap()).collect();
    payloads.sort_unstable();
    assert_eq!(payloads, [0, 1, 2, 3]);

    setup.at(5);
    let rest = setup.claim(&[ADDRESS]).await.unwrap();
    let mut rest_ids: Vec<_> =
        rest.messages.iter().map(database::queries::outbox::Claimed::id).collect();
    rest_ids.sort();
    let mut last = sent[4..].to_vec();
    last.sort();
    assert_eq!(rest_ids, last);
    assert_eq!(rest.next_due, Some(at(4) + database::queries::outbox::CLAIM_FOR));
    assert_eq!(setup.claim(&[ADDRESS]).await.unwrap().messages, []);

    let hold = claim.messages[0].hold();
    assert!(setup.finish(hold).await.unwrap());
    assert!(!setup.finish(hold).await.unwrap());
    assert_eq!(setup.rows().await.unwrap().len(), 5);
}

#[tokio::test]
async fn a_claim_takes_only_the_addresses_that_it_names() {
    let setup = Setup::new().await.unwrap();
    let other = setup.send(OTHER, serde_json::json!("other")).await.unwrap();
    setup.at(1);
    let named = setup.send(ADDRESS, serde_json::json!("named")).await.unwrap();

    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(one(claim.clone()).unwrap().id(), named);
    assert_eq!(claim.next_due, Some(at(1) + database::queries::outbox::CLAIM_FOR));
    let both = setup.claim(&[ADDRESS, OTHER]).await.unwrap();
    let claimed = one(both).unwrap();
    assert_eq!((claimed.id(), claimed.address()), (other, OTHER));
}

fn room(
    address: database::queries::outbox::Address,
    room: database::queries::outbox::Room,
) -> database::queries::outbox::AddressRoom {
    database::queries::outbox::AddressRoom { address, room }
}

fn rows(rows: u16) -> database::queries::outbox::Room {
    let rows = std::num::NonZeroU16::new(rows).unwrap_or_else(|| unreachable!("{rows} rows"));
    database::queries::outbox::Room::Open(database::queries::outbox::OpenRoom::Concurrent(rows))
}

const FULL: database::queries::outbox::Room = database::queries::outbox::Room::Full;
const SERIAL: database::queries::outbox::Room =
    database::queries::outbox::Room::Open(database::queries::outbox::OpenRoom::Serial);

const NOTHING_SWEPT: database::queries::outbox::Maintenance =
    database::queries::outbox::Maintenance { expired: vec![], buried: vec![], released: 0 };

fn swept(buried: usize, released: usize) -> database::queries::outbox::Maintenance {
    database::queries::outbox::Maintenance {
        expired: vec![],
        buried: vec![ADDRESS; buried],
        released,
    }
}

fn swept_expired(
    id: database::queries::outbox::MessageId,
    address: database::queries::outbox::Address,
) -> database::queries::outbox::Maintenance {
    database::queries::outbox::Maintenance {
        expired: vec![database::queries::outbox::Expired { id, address }],
        buried: vec![],
        released: 0,
    }
}

#[test]
fn maintenance_swept_any_once_it_expired_buried_or_released_one() {
    let id = database::queries::outbox::MessageId::parse("1").unwrap();
    assert!(!NOTHING_SWEPT.swept_any());
    for maintenance in [swept_expired(id, ADDRESS), swept(1, 0), swept(0, 1)] {
        assert!(maintenance.swept_any(), "{maintenance:?}");
    }
}

fn ids(claim: &database::queries::outbox::Claim) -> Vec<database::queries::outbox::MessageId> {
    let mut ids: Vec<_> =
        claim.messages.iter().map(database::queries::outbox::Claimed::id).collect();
    ids.sort_unstable();
    ids
}

#[tokio::test]
async fn a_claim_takes_of_each_address_what_it_has_room_for_oldest_first_and_none_of_a_full_one() {
    let setup = Setup::new().await.unwrap();
    let (mut named, mut other) = (Vec::new(), Vec::new());
    for microseconds in 0..3 {
        setup.at(microseconds);
        named.push(setup.send(ADDRESS, serde_json::json!("named")).await.unwrap());
        other.push(setup.send(OTHER, serde_json::json!("other")).await.unwrap());
    }

    let claim = setup.claim_of(&[room(ADDRESS, rows(2)), room(OTHER, FULL)]).await.unwrap();
    assert_eq!(ids(&claim), named[..2]);
    assert_eq!(claim.next_due, Some(at(2) + database::queries::outbox::CLAIM_FOR));
    let claim = setup.claim_of(&[room(ADDRESS, FULL), room(OTHER, rows(4))]).await.unwrap();
    assert_eq!(ids(&claim), other);
    let claim = setup.claim_of(&[room(OTHER, rows(1)), room(ADDRESS, rows(1))]).await.unwrap();
    assert_eq!(ids(&claim), named[2..]);
}

#[tokio::test]
async fn a_serial_address_is_claimed_while_no_claim_of_it_lives_and_one_at_a_time() {
    let setup = Setup::new().await.unwrap();
    let mut sent = Vec::new();
    for microseconds in 0..4 {
        setup.at(microseconds);
        sent.push(setup.send_serial(ADDRESS, serde_json::json!(microseconds)).await.unwrap());
    }
    let other = setup.send(OTHER, serde_json::json!("other")).await.unwrap();
    let held = setup.claim(&[OTHER]).await.unwrap();
    assert_eq!(ids(&held), [other]);

    let serial = [room(ADDRESS, SERIAL)];
    let first = one(setup.claim_of(&serial).await.unwrap()).unwrap();
    assert_eq!(first.id(), sent[0]);
    let held = setup.claim_of(&serial).await.unwrap();
    assert_eq!(
        (held.messages, held.next_due),
        (vec![], Some(at(3) + database::queries::outbox::CLAIM_FOR))
    );
    assert!(setup.finish(first.hold()).await.unwrap());

    let second = one(setup.claim_of(&serial).await.unwrap()).unwrap();
    assert_eq!(second.id(), sent[1]);
    setup.fail(second.hold(), "refused").await.unwrap();
    let third = one(setup.claim_of(&serial).await.unwrap()).unwrap();
    assert_eq!(third.id(), sent[2]);

    setup.at(3 + microseconds(database::queries::outbox::CLAIM_FOR) - 1);
    assert_eq!(setup.claim_of(&serial).await.unwrap().messages, []);
    setup.at(3 + microseconds(database::queries::outbox::CLAIM_FOR));
    assert_eq!(setup.claim_of(&serial).await.unwrap().messages, []);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept(0, 1));
    let fourth = one(setup.claim_of(&serial).await.unwrap()).unwrap();
    assert_eq!(fourth.id(), sent[3]);
    let lapsed = setup.row(sent[2]).await.unwrap();
    assert_eq!(
        (lapsed.claim, lapsed.last_error.as_deref()),
        (None, Some("the claim of its try lapsed, as its worker died or ran past it"))
    );
    assert!(!setup.finish(third.hold()).await.unwrap());
    assert_eq!(
        setup.fail(third.hold(), "late").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert!(setup.finish(fourth.hold()).await.unwrap());
    let fifth = one(setup.claim_of(&serial).await.unwrap()).unwrap();
    assert_eq!((fifth.id(), fifth.tries().get()), (sent[1], 2));
}

#[tokio::test]
async fn a_serial_address_cannot_hold_two_claims_at_once_even_under_read_committed() {
    let setup = Setup::new().await.unwrap();
    let first = setup.send_serial(ADDRESS, serde_json::json!(1)).await.unwrap();
    let second = setup.send_serial(ADDRESS, serde_json::json!(2)).await.unwrap();
    let claimed = one(setup.claim_of(&[room(ADDRESS, SERIAL)]).await.unwrap()).unwrap();
    assert_eq!(claimed.id(), first);

    let conflict = setup
        .client
        .execute(
            "UPDATE outbox SET attempts = 1, available_at = now() + INTERVAL '130 seconds',
               claim = uuidv7()
             WHERE id = $1",
            &[&*second],
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION));
    assert_eq!(
        conflict.as_db_error().and_then(tokio_postgres::error::DbError::constraint),
        Some("outbox_serial_claimed")
    );
}

#[tokio::test]
async fn a_lapsed_claim_cannot_finish_or_fail_even_before_maintenance_releases_it() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let first = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    let before = setup.row(id).await.unwrap();

    setup.at(microseconds(database::queries::outbox::CLAIM_FOR));
    assert!(!setup.finish(first.hold()).await.unwrap());
    assert_eq!(
        setup.fail(first.hold(), "late").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert_eq!(setup.row(id).await.unwrap(), before);
}

#[tokio::test]
async fn a_lapsed_claim_past_what_one_maintenance_releases_is_released_by_the_next() {
    let setup = Setup::new().await.unwrap();
    let total = usize::from(database::queries::outbox::RELEASED_MAX.get()) + 1;
    let lapsed = format!(
        "INSERT INTO outbox (
           address, payload, created_at, attempts, available_at, claim, tries_max,
           pause_first_ms, pause_max_ms, revivals, kind, concurrency
         ) SELECT 'a-message', '{{}}', due - INTERVAL '1 second', 1,
             CASE n WHEN {total} THEN due - INTERVAL '1 second' ELSE due END,
             uuidv7(), 12, 1000, 600000, 0, 'lasting', 'concurrent'
         FROM generate_series(1, {total}) AS n,
           (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due)"
    );
    setup.client.batch_execute(&lapsed).await.unwrap();
    setup.at(1);

    let released_max = usize::from(database::queries::outbox::RELEASED_MAX.get());
    for released in [released_max, 1] {
        let maintenance = setup.maintain(&[ADDRESS]).await.unwrap();
        assert_eq!(maintenance, swept(0, released));
        assert_eq!(maintenance.reached_a_cap(), released == released_max);
        one(setup.claim_of(&[room(ADDRESS, rows(1))]).await.unwrap()).unwrap();
    }
    let rows = setup.rows().await.unwrap();
    let claimed_count = rows.iter().filter(|row| row.claim.is_some()).count();
    assert_eq!(claimed_count, 2);
    let error = Some("the claim of its try lapsed, as its worker died or ran past it");
    assert!(rows.iter().all(|row| row.last_error.as_deref() == error), "{rows:?}");
}

#[tokio::test]
async fn a_claim_updates_a_row_s_concurrency_when_an_address_changes_mode() {
    let setup = Setup::new().await.unwrap();
    let mut serial_rows = Vec::new();
    for microseconds in 0..3 {
        setup.at(microseconds);
        serial_rows
            .push(setup.send_serial(ADDRESS, serde_json::json!(microseconds)).await.unwrap());
    }
    let concurrent = setup.claim_of(&[room(ADDRESS, rows(3))]).await.unwrap();
    assert_eq!(ids(&concurrent), serial_rows);
    for message in concurrent.messages {
        assert!(setup.finish(message.hold()).await.unwrap());
    }

    let first = setup.send(OTHER, serde_json::json!(1)).await.unwrap();
    let second = setup.send(OTHER, serde_json::json!(2)).await.unwrap();
    let serial = one(setup.claim_of(&[room(OTHER, SERIAL)]).await.unwrap()).unwrap();
    assert_eq!(serial.id(), first);

    let conflict = setup
        .client
        .execute(
            "UPDATE outbox SET attempts = 1, available_at = now() + INTERVAL '130 seconds',
               claim = uuidv7(), concurrency = 'serial'
             WHERE id = $1",
            &[&*second],
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION));
    assert_eq!(
        conflict.as_db_error().and_then(tokio_postgres::error::DbError::constraint),
        Some("outbox_serial_claimed")
    );
}

#[tokio::test]
async fn two_workers_claiming_different_rows_of_a_serial_address_retry_and_take_one() {
    let setup = Setup::new().await.unwrap();
    setup.at(0);
    let first = setup.send_kind(ADDRESS, serde_json::json!(1), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(1);
    let second = setup.send_serial(ADDRESS, serde_json::json!(2)).await.unwrap();

    let b_claimed = std::sync::Arc::new(tokio::sync::Notify::new());
    let a_blocked = std::sync::Arc::new(tokio::sync::Notify::new());
    let b_attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a_attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let db_b = database_at(&setup.test_database, &setup.microseconds, std::num::NonZeroU16::MIN);
    let worker_b = tokio::spawn({
        let b_claimed = std::sync::Arc::clone(&b_claimed);
        let a_blocked = std::sync::Arc::clone(&a_blocked);
        let b_attempts = std::sync::Arc::clone(&b_attempts);
        async move {
            db_b.write(async move |connection| {
                let attempt = b_attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let serial =
                    database::queries::outbox::Rooms::new(vec![room(ADDRESS, SERIAL)]).unwrap();
                let claim = database::queries::outbox::claim(connection, &serial).await?;
                if attempt == 0 {
                    b_claimed.notify_one();
                    a_blocked.notified().await;
                }
                Ok(claim)
            })
            .await
        }
    });

    tokio::time::timeout(WAIT_MAX, b_claimed.notified()).await.unwrap();
    setup.at(microseconds(SECOND.get()));

    let db_a = database_at(&setup.test_database, &setup.microseconds, std::num::NonZeroU16::MIN);
    let worker_a = tokio::spawn({
        let a_attempts = std::sync::Arc::clone(&a_attempts);
        async move {
            db_a.write(async move |connection| {
                a_attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let serial =
                    database::queries::outbox::Rooms::new(vec![room(ADDRESS, SERIAL)]).unwrap();
                database::queries::outbox::claim(connection, &serial).await
            })
            .await
        }
    });

    let blocked = tokio::time::timeout(std::time::Duration::from_millis(500), async {
        loop {
            let waiting = setup
                .client
                .query(
                    "SELECT 1 FROM pg_stat_activity
                     WHERE datname = current_database()
                       AND wait_event_type = 'Lock'
                       AND wait_event = 'transactionid'",
                    &[],
                )
                .await
                .unwrap();
            if !waiting.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await;
    let second_locked = setup
        .client
        .query("SELECT 1 FROM outbox WHERE id = $1 FOR UPDATE NOWAIT", &[&*second])
        .await;
    a_blocked.notify_one();
    blocked.unwrap();
    let lock_error = second_locked.unwrap_err();
    assert_eq!(lock_error.code(), Some(&tokio_postgres::error::SqlState::LOCK_NOT_AVAILABLE));

    let claim_b = tokio::time::timeout(WAIT_MAX, worker_b).await.unwrap().unwrap().unwrap();
    let claim_a = tokio::time::timeout(WAIT_MAX, worker_a).await.unwrap().unwrap().unwrap();
    assert_eq!(b_attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(a_attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(ids(&claim_b), [first]);
    assert_eq!(claim_a.messages, []);
    assert!(setup.finish(claim_b.messages[0].hold()).await.unwrap());
    let next = one(setup.claim_of(&[room(ADDRESS, SERIAL)]).await.unwrap()).unwrap();
    assert_eq!(next.id(), second);
}

#[tokio::test]
async fn the_address_indexes_serve_the_serial_and_due_claim_predicates() {
    let setup = Setup::new().await.unwrap();
    let backlog = "INSERT INTO outbox (
                     address, payload, created_at, attempts, available_at, claim, tries_max,
                     pause_first_ms, pause_max_ms, revivals, kind, concurrency
                   ) SELECT CASE n % 2 WHEN 0 THEN 'a-message' ELSE 'another-message' END, '{}',
                     due, CASE n % 100 WHEN 0 THEN 1 ELSE 0 END, due,
                     CASE n % 100 WHEN 0 THEN uuidv7() END, 12, 1000, 600000, 0,
                     'lasting', 'concurrent'
                   FROM generate_series(1, 2000) AS n,
                     (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due);
                   ANALYZE outbox;";
    setup.client.batch_execute(backlog).await.unwrap();
    setup.client.batch_execute("BEGIN; SET LOCAL enable_seqscan = off;").await.unwrap();
    let held_plan = setup
        .client
        .query(
            "EXPLAIN SELECT id FROM outbox
             WHERE address = 'a-message'
               AND claim IS NOT NULL
               AND dead_at IS NULL
               AND expired_at IS NULL",
            &[],
        )
        .await
        .unwrap();
    let held_text: Vec<String> = held_plan.iter().map(|row| row.get(0)).collect();
    assert!(
        held_text.iter().any(|line| line.contains("outbox_claimed_of_address")),
        "expected outbox_claimed_of_address in:\n{}",
        held_text.join("\n")
    );
    let released_plan = setup
        .client
        .query(
            "EXPLAIN SELECT id FROM outbox
             WHERE dead_at IS NULL
               AND expired_at IS NULL
               AND claim IS NOT NULL
               AND available_at <= TIMESTAMPTZ '2025-11-08 11:06:00+00'
               AND address = ANY(ARRAY['a-message'::outbox_address])
             LIMIT 64",
            &[],
        )
        .await
        .unwrap();
    let released_text: Vec<String> = released_plan.iter().map(|row| row.get(0)).collect();
    assert!(
        released_text.iter().any(|line| line.contains("outbox_claimed_of_address")),
        "expected outbox_claimed_of_address in:\n{}",
        released_text.join("\n")
    );
    let due_plan = setup
        .client
        .query(
            "EXPLAIN SELECT id FROM outbox
             WHERE dead_at IS NULL
               AND expired_at IS NULL
               AND claim IS NULL
               AND available_at <= TIMESTAMPTZ '2025-11-08 11:06:00+00'
               AND address = 'a-message'
             ORDER BY available_at, id
             LIMIT 1",
            &[],
        )
        .await
        .unwrap();
    let due_text: Vec<String> = due_plan.iter().map(|row| row.get(0)).collect();
    assert!(
        due_text.iter().any(|line| line.contains("outbox_available_of_address")),
        "expected outbox_available_of_address in:\n{}",
        due_text.join("\n")
    );
    setup.client.batch_execute("ROLLBACK;").await.unwrap();
}

#[tokio::test]
async fn maintenance_uses_the_claimed_of_address_index_with_a_seeded_backlog() {
    let mut setup = Setup::new().await.unwrap();
    let backlog = "INSERT INTO outbox (
                     address, payload, created_at, attempts, available_at, claim, tries_max,
                     pause_first_ms, pause_max_ms, revivals, kind, concurrency
                   ) SELECT 'a-message', '{}', due, 0, due, NULL, 12, 1000, 600000, 0,
                     'lasting', 'concurrent'
                   FROM generate_series(1, 2000),
                     (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due);";
    setup.client.batch_execute(backlog).await.unwrap();
    let lapsed_id: i64 = setup
        .client
        .query_one(
            "INSERT INTO outbox (
               address, payload, created_at, attempts, available_at, claim, tries_max,
               pause_first_ms, pause_max_ms, revivals, kind, concurrency
             ) VALUES (
               'a-message', '{}', TIMESTAMPTZ '2025-11-08 11:06:00+00', 12,
               TIMESTAMPTZ '2025-11-08 11:06:00+00', uuidv7(), 12, 1000, 600000, 0,
               'lasting', 'concurrent'
             ) RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let lapsed_id = database::queries::outbox::MessageId::parse(&lapsed_id.to_string()).unwrap();
    setup.client.batch_execute("ANALYZE outbox;").await.unwrap();

    let buried_plan = setup
        .client
        .query(
            "EXPLAIN SELECT id FROM outbox AS lapsed
             WHERE lapsed.dead_at IS NULL
               AND lapsed.expired_at IS NULL
               AND lapsed.claim IS NOT NULL
               AND lapsed.available_at <= TIMESTAMPTZ '2025-11-08 11:06:01+00'
               AND (
                 lapsed.kind = 'lasting'
                 OR lapsed.expires_at > TIMESTAMPTZ '2025-11-08 11:06:01+00'
               )
               AND lapsed.attempts >= lapsed.tries_max
               AND lapsed.address = ANY(ARRAY['a-message'::outbox_address])
             LIMIT 64
             FOR UPDATE SKIP LOCKED",
            &[],
        )
        .await
        .unwrap();
    let buried_text: Vec<String> = buried_plan.iter().map(|row| row.get(0)).collect();
    assert!(
        buried_text.iter().any(|line| line.contains("outbox_claimed_of_address")),
        "expected outbox_claimed_of_address in:\n{}",
        buried_text.join("\n")
    );

    setup.client.batch_execute("SELECT pg_stat_reset();").await.unwrap();
    setup.at(1_000_000);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept(1, 0));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(claim.messages.len(), usize::from(BATCH.get()));
    setup.flush_statistics().await.unwrap();

    let claimed_scans: i64 = setup
        .client
        .query_one(
            "SELECT idx_scan FROM pg_stat_user_indexes
             WHERE indexrelname = 'outbox_claimed_of_address'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        claimed_scans, 2,
        "expected outbox_claimed_of_address to be scanned once for buried and once for released"
    );

    let seq_scans: i64 = setup
        .client
        .query_one("SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'outbox'", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(seq_scans, 0, "expected neither maintenance nor a claim to seq scan outbox");

    let available_read: i64 = setup
        .client
        .query_one(
            "SELECT idx_tup_read FROM pg_stat_user_indexes
             WHERE indexrelname = 'outbox_available'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(
        available_read <= 2,
        "expected neither maintenance nor a claim to scan unclaimed rows via outbox_available, \
         read {available_read}"
    );

    let buried = setup.row(lapsed_id).await.unwrap();
    assert_eq!((buried.attempts, buried.claim, buried.dead_at), (LAST, None, Some(1_000_000)));
}

#[tokio::test]
async fn a_claim_updates_once_per_open_address_and_maintenance_three_times() {
    let setup = Setup::new().await.unwrap();
    setup
        .client
        .batch_execute(
            "CREATE TABLE updates (id BIGINT GENERATED ALWAYS AS IDENTITY);
             CREATE FUNCTION updated() RETURNS TRIGGER LANGUAGE plpgsql AS $$
             BEGIN
               INSERT INTO updates DEFAULT VALUES;
               RETURN NULL;
             END $$;
             CREATE TRIGGER updated AFTER UPDATE ON outbox
               FOR EACH STATEMENT EXECUTE FUNCTION updated();",
        )
        .await
        .unwrap();
    let updates = async || -> i64 {
        let counted = "WITH gone AS (DELETE FROM updates RETURNING 1) SELECT count(*) FROM gone";
        setup.client.query_one(counted, &[]).await.unwrap().get(0)
    };

    setup.claim(&[ADDRESS, OTHER]).await.unwrap();
    assert_eq!(updates().await, 2);
    assert_eq!(setup.maintain(&[ADDRESS, OTHER]).await.unwrap(), NOTHING_SWEPT);
    assert_eq!(updates().await, 3);
}

#[tokio::test]
async fn a_lapsed_claim_passes_to_the_next_and_the_first_changes_nothing() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let first = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();

    setup.at(microseconds(database::queries::outbox::CLAIM_FOR) - 1);
    assert_eq!(setup.claim(&[ADDRESS]).await.unwrap().messages, []);
    setup.at(microseconds(database::queries::outbox::CLAIM_FOR));
    assert_eq!(setup.claim(&[ADDRESS]).await.unwrap().messages, []);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept(0, 1));
    let second = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!((second.id(), second.tries().get()), (id, 2));
    let row = setup.row(id).await.unwrap();
    assert_eq!(
        (row.attempts, row.available_at),
        (2, 2 * microseconds(database::queries::outbox::CLAIM_FOR))
    );

    assert!(!setup.finish(first.hold()).await.unwrap());
    assert_eq!(
        setup.fail(first.hold(), "late").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert_eq!(setup.row(id).await.unwrap(), row);
    assert!(setup.finish(second.hold()).await.unwrap());
    assert_eq!(setup.rows().await.unwrap(), []);
}

#[tokio::test]
async fn a_failed_try_is_put_back_for_its_pause_and_the_last_leaves_it_dead() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let mut now = 0;
    for tries in 1..LAST {
        let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        assert_eq!(claimed.tries().get(), tries);
        now += 1;
        setup.at(now);
        let due = now + microseconds(claimed.tries().pause().unwrap());
        let error = format!("try {tries}");
        assert_eq!(
            setup.fail(claimed.hold(), &error).await.unwrap(),
            database::queries::outbox::PutBack::Retry { at: at(due) }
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
    assert_eq!(
        last.tries(),
        database::queries::outbox::Try::new(LAST, database::queries::outbox::Policy::DEFAULT)
            .unwrap()
    );
    setup.at(now + 1);
    assert_eq!(
        setup.fail(last.hold(), "the last").await.unwrap(),
        database::queries::outbox::PutBack::Dead
    );
    let row = setup.row(id).await.unwrap();
    let state = (row.attempts, row.claim, row.last_error.as_deref(), row.dead_at);
    assert_eq!(state, (LAST, None, Some("the last"), Some(now + 1)));

    setup.at(now + microseconds(std::time::Duration::from_hours(24 * 365)));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((claim.messages, claim.next_due), (vec![], None));
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), NOTHING_SWEPT);
}

#[tokio::test]
async fn a_last_try_whose_claim_lapses_is_buried_by_the_next_maintenance() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let mut now = 0;
    for _ in 1..LAST {
        let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        now += microseconds(claimed.tries().pause().unwrap());
        setup.fail(claimed.hold(), "failed").await.unwrap();
        setup.at(now);
    }
    let last = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!(
        last.tries(),
        database::queries::outbox::Try::new(LAST, database::queries::outbox::Policy::DEFAULT)
            .unwrap()
    );

    setup.at(now + microseconds(database::queries::outbox::CLAIM_FOR) - 1);
    let early = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(early.messages, []);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), NOTHING_SWEPT);
    setup.at(now + microseconds(database::queries::outbox::CLAIM_FOR));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((claim.messages, claim.next_due), (vec![], None));
    assert_eq!(setup.row(id).await.unwrap().dead_at, None);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept(1, 0));
    let row = setup.row(id).await.unwrap();
    let error = "the claim of its last try lapsed, as its worker died or ran past it";
    let state = (row.attempts, row.claim, row.last_error.as_deref(), row.dead_at);
    assert_eq!(
        state,
        (LAST, None, Some(error), Some(now + microseconds(database::queries::outbox::CLAIM_FOR)))
    );
    assert!(!setup.finish(last.hold()).await.unwrap());
}

#[tokio::test]
async fn a_last_try_past_what_one_maintenance_buries_is_never_claimed() {
    let setup = Setup::new().await.unwrap();
    let lapsed = "INSERT INTO outbox (
                     address, payload, created_at, attempts, available_at, claim, tries_max,
                     pause_first_ms, pause_max_ms, revivals, kind, concurrency
                   ) SELECT 'a-message', '{}', due, 12, due, uuidv7(), 12, 1000, 600000, 0,
                     'lasting', 'concurrent'
                   FROM generate_series(1, 65),
                     (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due)";
    setup.client.batch_execute(lapsed).await.unwrap();
    assert_eq!(setup.rows().await.unwrap()[0].available_at, 0);
    setup.at(1);

    let buried_max = usize::from(database::queries::outbox::BURIED_MAX.get());
    for buried in [buried_max, 1] {
        let claim = setup.claim(&[ADDRESS]).await.unwrap();
        assert_eq!((claim.messages, claim.next_due), (vec![], None));
        let maintenance = setup.maintain(&[ADDRESS]).await.unwrap();
        assert_eq!(maintenance, swept(buried, 0));
        assert_eq!(maintenance.reached_a_cap(), buried == buried_max);
    }
    let rows = setup.rows().await.unwrap();
    assert!(rows.iter().all(|row| row.dead_at.is_some() && row.attempts == LAST), "{rows:?}");
}

const SECOND: database::queries::outbox::TimeToLive =
    database::queries::outbox::TimeToLive::new(std::time::Duration::from_secs(1));

const EXPIRING_IN_A_SECOND: database::queries::outbox::Kind =
    database::queries::outbox::Kind::Expiring(SECOND);

#[tokio::test]
async fn a_message_still_waiting_at_its_expiry_is_never_claimed() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);
    let expiring =
        setup.send_kind(ADDRESS, serde_json::json!("stale"), EXPIRING_IN_A_SECOND).await.unwrap();
    let lasting = setup.send(ADDRESS, serde_json::json!("fresh")).await.unwrap();
    let expires_at = 5 + microseconds(SECOND.get());
    let row = setup.row(expiring).await.unwrap();
    assert_eq!((row.expires_at, row.expired_at), (Some(expires_at), None));

    setup.at(expires_at);
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(setup.row(expiring).await.unwrap(), row);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept_expired(expiring, ADDRESS));
    let claimed = one(claim.clone()).unwrap();
    assert_eq!(claimed.id(), lasting);
    assert_eq!(claim.next_due, Some(at(expires_at) + database::queries::outbox::CLAIM_FOR));
    let row = setup.row(expiring).await.unwrap();
    let state = (row.attempts, row.claim, row.last_error, row.dead_at, row.expired_at);
    assert_eq!(state, (0, None, None, None, Some(expires_at)));
    let counts = setup.count(&[ADDRESS]).await.unwrap();
    let (waiting, expired) = (vec![counted(ADDRESS, 1)], vec![counted(ADDRESS, 1)]);
    assert_eq!(
        counts,
        database::queries::outbox::Counts {
            waiting,
            unhandled: vec![],
            dead: vec![],
            expired,
            more: false
        }
    );

    assert!(setup.finish(claimed.hold()).await.unwrap());
    setup.at(expires_at + microseconds(std::time::Duration::from_hours(24 * 365)));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((claim.messages, claim.next_due), (vec![], None));
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), NOTHING_SWEPT);
    assert_eq!(setup.row(expiring).await.unwrap().expired_at, Some(expires_at));
}

#[tokio::test]
async fn a_message_that_keeps_failing_expires_before_its_last_try_and_is_not_dead() {
    let setup = Setup::new().await.unwrap();
    let ten = database::queries::outbox::TimeToLive::new(std::time::Duration::from_secs(10));
    let id = setup
        .send_kind(ADDRESS, serde_json::json!({}), database::queries::outbox::Kind::Expiring(ten))
        .await
        .unwrap();
    let expires_at = microseconds(ten.get());
    let mut now = 0;
    let (ended, tries) = loop {
        let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        let tries = claimed.tries().get();
        now += 1;
        setup.at(now);
        match setup.fail(claimed.hold(), &format!("try {tries}")).await.unwrap() {
            database::queries::outbox::PutBack::Retry { at: due } => {
                let due = micros_of(due) - micros_of(at(0));
                assert!(due < expires_at, "try {tries} put back to {due}");
                assert_eq!(setup.row(id).await.unwrap().available_at, due);
                now = due;
                setup.at(now);
            },
            ended => break (ended, tries),
        }
    };
    assert_eq!((ended, tries), (database::queries::outbox::PutBack::Expired, 4));
    let row = setup.row(id).await.unwrap();
    let state = (row.attempts, row.claim, row.last_error.as_deref(), row.dead_at, row.expired_at);
    assert_eq!(state, (4, None, Some("try 4"), None, Some(now)));

    setup.at(expires_at + microseconds(std::time::Duration::from_hours(1)));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((claim.messages, claim.next_due), (vec![], None));
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), NOTHING_SWEPT);
}

#[tokio::test]
async fn a_try_that_began_before_the_expiry_runs_past_it_and_is_handled() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send_kind(ADDRESS, serde_json::json!({}), EXPIRING_IN_A_SECOND).await.unwrap();
    let expires_at = microseconds(SECOND.get());
    setup.at(expires_at - 1);
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(claim.next_due, None);
    let claimed = one(claim).unwrap();
    assert_eq!(claimed.id(), id);

    setup.at(expires_at + microseconds(std::time::Duration::from_secs(9)));
    let later = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!((later.messages, later.next_due), (vec![], None));
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), NOTHING_SWEPT);
    assert!(setup.finish(claimed.hold()).await.unwrap());
    assert_eq!(setup.rows().await.unwrap(), []);
}

#[tokio::test]
async fn a_try_whose_claim_lapses_past_the_expiry_leaves_it_expired() {
    let setup = Setup::new().await.unwrap();
    let id = setup.send_kind(ADDRESS, serde_json::json!({}), EXPIRING_IN_A_SECOND).await.unwrap();
    let first = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();

    setup.at(microseconds(database::queries::outbox::CLAIM_FOR));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(claim.messages, []);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept_expired(id, ADDRESS));
    let row = setup.row(id).await.unwrap();
    let state = (row.attempts, row.claim, row.dead_at, row.expired_at);
    assert_eq!(state, (1, None, None, Some(microseconds(database::queries::outbox::CLAIM_FOR))));
    let lapsed = "the claim of its try lapsed past its expiry, as its worker died or ran past it";
    assert_eq!(row.last_error.as_deref(), Some(lapsed));
    assert!(!setup.finish(first.hold()).await.unwrap());
    assert_eq!(
        setup.fail(first.hold(), "late").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert_eq!(setup.row(id).await.unwrap(), row);
}

#[tokio::test]
async fn a_message_put_back_and_waiting_at_its_expiry_keeps_its_error() {
    let setup = Setup::new().await.unwrap();
    let ten = database::queries::outbox::TimeToLive::new(std::time::Duration::from_secs(10));
    let id = setup
        .send_kind(ADDRESS, serde_json::json!({}), database::queries::outbox::Kind::Expiring(ten))
        .await
        .unwrap();
    let first = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert!(matches!(
        setup.fail(first.hold(), "refused").await.unwrap(),
        database::queries::outbox::PutBack::Retry { .. }
    ));

    let expires_at = microseconds(ten.get());
    setup.at(expires_at);
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    assert_eq!(claim.messages, []);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), swept_expired(id, ADDRESS));
    let row = setup.row(id).await.unwrap();
    let state = (row.attempts, row.claim, row.last_error.as_deref(), row.dead_at, row.expired_at);
    assert_eq!(state, (1, None, Some("refused"), None, Some(expires_at)));
}

#[tokio::test]
async fn a_last_try_failed_past_its_expiry_leaves_it_expired_and_before_it_dead() {
    let setup = Setup::new().await.unwrap();
    let last_tries = "INSERT INTO outbox (
                        address, payload, created_at, attempts, available_at, last_error,
                        expires_at, tries_max, pause_first_ms, pause_max_ms, revivals, kind,
                        concurrency
                      ) SELECT 'a-message', '{}', due - INTERVAL '1 hour', 11, due, 'refused',
                          due + INTERVAL '1 second', 12, 1000, 600000, 0, 'expiring', 'concurrent'
                      FROM generate_series(1, 2),
                        (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due)";
    setup.client.batch_execute(last_tries).await.unwrap();
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    let [early, late] =
        <[database::queries::outbox::Claimed; 2]>::try_from(claim.messages).unwrap();
    let last =
        database::queries::outbox::Try::new(LAST, database::queries::outbox::Policy::DEFAULT)
            .unwrap();
    assert_eq!((early.tries(), late.tries()), (last, last));

    let expires_at = microseconds(SECOND.get());
    setup.at(expires_at - 1);
    assert_eq!(
        setup.fail(early.hold(), "before").await.unwrap(),
        database::queries::outbox::PutBack::Dead
    );
    setup.at(expires_at);
    assert_eq!(
        setup.fail(late.hold(), "after").await.unwrap(),
        database::queries::outbox::PutBack::Expired
    );
    let early = setup.row(early.id()).await.unwrap();
    assert_eq!((early.dead_at, early.expired_at), (Some(expires_at - 1), None));
    let late = setup.row(late.id()).await.unwrap();
    assert_eq!((late.dead_at, late.expired_at), (None, Some(expires_at)));
}

#[tokio::test]
async fn a_last_try_past_what_one_maintenance_expires_is_neither_buried_nor_claimed() {
    let setup = Setup::new().await.unwrap();
    let expired = format!(
        "INSERT INTO outbox (
           address, payload, created_at, attempts, available_at, claim, expires_at, tries_max,
           pause_first_ms, pause_max_ms, revivals, kind, concurrency
         ) SELECT 'a-message', '{{}}', due - INTERVAL '1 hour', 12, due,
             uuidv7(due - INTERVAL '130 seconds' - clock_timestamp()), due, 12, 1000, 600000, 0,
             'expiring', 'concurrent'
         FROM generate_series(1, {}),
           (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due)",
        database::queries::outbox::EXPIRED_MAX.get() + 1,
    );
    setup.client.batch_execute(&expired).await.unwrap();
    setup.at(1);
    assert_past_what_one_maintenance_expires(&setup).await.unwrap();
}

#[tokio::test]
async fn a_message_past_what_one_maintenance_expires_is_never_claimed() {
    let setup = Setup::new().await.unwrap();
    let expired = format!(
        "INSERT INTO outbox (address, payload, created_at, attempts, available_at, expires_at,
           tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency)
         SELECT 'a-message', '{{}}', due - INTERVAL '1 second', 0, due - INTERVAL '1 second', due,
           12, 1000, 600000, 0, 'expiring', 'concurrent'
         FROM generate_series(1, {}),
           (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS at(due)",
        database::queries::outbox::EXPIRED_MAX.get() + 1,
    );
    setup.client.batch_execute(&expired).await.unwrap();
    setup.at(1);
    assert_past_what_one_maintenance_expires(&setup).await.unwrap();
}

async fn assert_past_what_one_maintenance_expires(setup: &Setup) -> Result<(), Failed> {
    let expired_max = usize::from(database::queries::outbox::EXPIRED_MAX.get());
    for expired in [expired_max, 1] {
        let claim = setup.claim(&[ADDRESS]).await?;
        assert_eq!((claim.messages, claim.next_due), (vec![], None));
        let maintenance = setup.maintain(&[ADDRESS]).await?;
        assert_eq!(maintenance.expired.len(), expired);
        assert_eq!((maintenance.buried.len(), maintenance.released), (0, 0));
        assert_eq!(maintenance.reached_a_cap(), expired == expired_max);
    }
    let rows = setup.rows().await?;
    assert!(rows.iter().all(|row| row.expired_at == Some(1) && row.dead_at.is_none()), "{rows:?}");
    Ok(())
}

#[tokio::test]
async fn each_message_is_counted_in_its_state_by_the_addresses_handled() {
    let setup = Setup::new().await.unwrap();
    let claimed = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let put_back = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    setup.send(OTHER, serde_json::json!({})).await.unwrap();
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    let ids: std::collections::BTreeSet<_> =
        claim.messages.iter().map(database::queries::outbox::Claimed::id).collect();
    assert_eq!(ids, std::collections::BTreeSet::from([claimed, put_back]));
    let hold = claim.messages.iter().find(|message| message.id() == put_back).unwrap().hold();
    assert!(matches!(
        setup.fail(hold, "refused").await.unwrap(),
        database::queries::outbox::PutBack::Retry { .. }
    ));
    let dead = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at,
                  tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency
                ) VALUES (
                  'a-message', '{}', now(), 12, now(), 'refused', now(), 12, 1000, 600000, 0,
                  'lasting', 'concurrent'
                )";
    setup.client.batch_execute(dead).await.unwrap();
    let expired = "INSERT INTO outbox (
                     address, payload, created_at, attempts, available_at, expires_at, expired_at,
                     tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency
                   ) VALUES ('another-message', '{}', now(), 0, now(), now() + INTERVAL '1 second',
                     now() + INTERVAL '1 second', 12, 1000, 600000, 0, 'expiring', 'concurrent'),
                     ('another-message', '{}', now(), 0, now(), now() + INTERVAL '1 second',
                     now() + INTERVAL '1 second', 12, 1000, 600000, 0, 'expiring', 'concurrent')";
    setup.client.batch_execute(expired).await.unwrap();

    let (dead, expired) = (vec![counted(ADDRESS, 1)], vec![counted(OTHER, 2)]);
    let counts = |waiting, unhandled| database::queries::outbox::Counts {
        waiting,
        unhandled,
        dead: dead.clone(),
        expired: expired.clone(),
        more: false,
    };
    let handled = setup.count(&[ADDRESS]).await.unwrap();
    assert_eq!(handled, counts(vec![counted(ADDRESS, 2)], vec![counted(OTHER, 1)]));
    let each = vec![counted(ADDRESS, 2), counted(OTHER, 1)];
    let both = setup.count(&[ADDRESS, OTHER]).await.unwrap();
    assert_eq!(both, counts(each.clone(), vec![]));
    let none = setup.count(&[]).await.unwrap();
    assert_eq!(none, counts(vec![], each));
}

fn counted(
    address: database::queries::outbox::Address,
    messages: u64,
) -> database::queries::outbox::AddressCount {
    database::queries::outbox::AddressCount { address: address.get().to_owned(), messages }
}

#[tokio::test]
async fn a_state_of_more_addresses_than_a_count_gives_says_so_and_gives_the_most() {
    let setup = Setup::new().await.unwrap();
    let addresses = usize::from(database::queries::outbox::COUNTED_ADDRESSES_MAX.get()) + 1;
    let dead = format!(
        "INSERT INTO outbox (
           address, payload, created_at, attempts, available_at, last_error, dead_at, tries_max,
           pause_first_ms, pause_max_ms, revivals, kind, concurrency
         ) SELECT 'dead-' || n, '{{}}', now(), 12, now(), 'refused', now(), 12, 1000, 600000, 0,
             'lasting', 'concurrent'
         FROM generate_series(1, {addresses}) AS n,
           generate_series(1, CASE n WHEN 1 THEN 2 ELSE 1 END)"
    );
    setup.client.batch_execute(&dead).await.unwrap();

    let counts = setup.count(&[ADDRESS]).await.unwrap();
    assert!(counts.more);
    assert_eq!(
        counts.dead.len(),
        usize::from(database::queries::outbox::COUNTED_ADDRESSES_MAX.get())
    );
    let first =
        database::queries::outbox::AddressCount { address: "dead-1".to_owned(), messages: 2 };
    let second =
        database::queries::outbox::AddressCount { address: "dead-10".to_owned(), messages: 1 };
    assert_eq!(counts.dead[..2], [first, second]);
    let last = counts.dead.last().unwrap();
    assert_eq!((last.address.as_str(), last.messages), ("dead-8", 1));
    assert_eq!((counts.waiting, counts.unhandled, counts.expired), (vec![], vec![], vec![]));
}

fn live(number: usize) -> database::queries::outbox::AddressCount {
    database::queries::outbox::AddressCount { address: format!("live-{number:03}"), messages: 1 }
}

async fn seed_live(setup: &Setup, addresses: usize) -> Result<(), Failed> {
    let live = format!(
        "INSERT INTO outbox (
           address, payload, created_at, attempts, available_at, tries_max, pause_first_ms,
           pause_max_ms, revivals, kind, concurrency
         ) SELECT 'live-' || lpad(n::text, 3, '0'), '{{}}', now(), 0, now(), 12, 1000, 600000, 0,
             'lasting', 'concurrent'
         FROM generate_series({addresses}, 1, -1) AS n"
    );
    setup.client.batch_execute(&live).await?;
    Ok(())
}

#[tokio::test]
async fn unhandled_addresses_past_the_most_are_cut_and_said_whoever_is_handled() {
    const HANDLED: [database::queries::outbox::Address; 3] =
        [ADDRESS, OTHER, database::queries::outbox::Address::new("live-002")];
    let most = usize::from(database::queries::outbox::COUNTED_ADDRESSES_MAX.get());

    let setup = Setup::new().await.unwrap();
    seed_live(&setup, most).await.unwrap();
    let all: Vec<_> = (1..=most).map(live).collect();
    let counts = setup.count(&[]).await.unwrap();
    assert_eq!((counts.waiting, counts.unhandled, counts.more), (vec![], all.clone(), false));
    let counts = setup.count(&[ADDRESS]).await.unwrap();
    assert_eq!((counts.waiting, counts.unhandled, counts.more), (vec![], all.clone(), false));

    seed_one(&setup, "live-065").await.unwrap();
    for handled in [&[][..], &[ADDRESS], &[ADDRESS, OTHER]] {
        let counts = setup.count(handled).await.unwrap();
        assert_eq!((counts.waiting, counts.unhandled, counts.more), (vec![], all.clone(), true));
    }

    seed_one(&setup, "live-065").await.unwrap();
    setup.send(OTHER, serde_json::json!({})).await.unwrap();
    let counts = setup.count(&HANDLED).await.unwrap();
    assert_eq!(counts.waiting, [counted(OTHER, 1), live(2)]);
    let mut unhandled = all;
    unhandled.remove(1);
    let twice = database::queries::outbox::AddressCount { messages: 2, ..live(65) };
    unhandled.insert(0, twice);
    assert_eq!((counts.unhandled, counts.more), (unhandled, false));

    seed_one(&setup, "live-066").await.unwrap();
    seed_one(&setup, "live-067").await.unwrap();
    let counts = setup.count(&HANDLED).await.unwrap();
    assert_eq!(counts.waiting, [counted(OTHER, 1), live(2)]);
    assert_eq!((counts.unhandled.len(), counts.more), (most, true));
}

async fn seed_one(setup: &Setup, address: &'static str) -> Result<(), Failed> {
    let address = database::queries::outbox::Address::new(address);
    setup.send(address, serde_json::json!({})).await?;
    Ok(())
}

#[tokio::test]
async fn a_count_reads_each_state_once_from_its_index_alone() {
    const INDEXES: [&str; 3] = ["outbox_available", "outbox_dead_of_address", "outbox_expired"];

    let mut setup = Setup::new().await.unwrap();
    let seed = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at,
                  expires_at, expired_at, tries_max, pause_first_ms, pause_max_ms, revivals, kind,
                  concurrency
                ) SELECT 'address-' || n % 4, jsonb_build_object('text', repeat('x', 500)), at,
                    CASE state WHEN 'dead' THEN 12 ELSE 0 END, at,
                    CASE state WHEN 'dead' THEN 'refused' END,
                    CASE state WHEN 'dead' THEN at END,
                    CASE state WHEN 'expired' THEN at + INTERVAL '1 second' END,
                    CASE state WHEN 'expired' THEN at + INTERVAL '1 second' END,
                    12, 1000, 600000, 0,
                    CASE state WHEN 'expired' THEN 'expiring' ELSE 'lasting' END::outbox_kind,
                    'concurrent'
                  FROM (VALUES ('live'), ('dead'), ('expired')) AS states(state),
                    generate_series(1, 1000) AS n,
                    (SELECT TIMESTAMPTZ '2025-11-08 11:06:00+00') AS times(at)";
    setup.client.batch_execute("SET synchronous_commit = on").await.unwrap();
    setup.client.batch_execute(seed).await.unwrap();
    setup.vacuum_until_all_visible().await.unwrap();

    let states = [
        (
            "dead_at IS NULL AND expired_at IS NULL",
            "address = ANY(ARRAY['address-1'::outbox_address]) DESC,",
        ),
        ("dead_at IS NOT NULL", ""),
        ("expired_at IS NOT NULL", ""),
    ];
    for (index, (state, handled_first)) in INDEXES.into_iter().zip(states) {
        let explain = format!(
            "EXPLAIN SELECT address, count(*) FROM outbox
             WHERE {state}
             GROUP BY address
             ORDER BY {handled_first} count(*) DESC, address
             LIMIT 65"
        );
        let plan = setup.client.query(&explain, &[]).await.unwrap();
        let plan: Vec<String> = plan.iter().map(|row| row.get(0)).collect();
        let scan = format!("Index Only Scan using {index} on outbox ");
        assert!(
            plan.iter().any(|line| line.contains(&scan)),
            "expected {scan}in:\n{}",
            plan.join("\n")
        );
    }

    setup.client.batch_execute("SELECT pg_stat_reset();").await.unwrap();
    let handled = [database::queries::outbox::Address::new("address-1")];
    let counts = setup.count(&handled).await.unwrap();
    assert_eq!((counts.waiting.len(), counts.unhandled.len()), (1, 3));
    assert_eq!((counts.dead.len(), counts.expired.len(), counts.more), (4, 4, false));
    setup.flush_statistics().await.unwrap();

    let scanned = setup
        .client
        .query(
            "SELECT indexrelname::text, idx_scan, idx_tup_fetch FROM pg_stat_user_indexes
             WHERE relname = 'outbox' AND idx_scan > 0
             ORDER BY indexrelname",
            &[],
        )
        .await
        .unwrap();
    let scanned: Vec<(String, i64, i64)> =
        scanned.iter().map(|row| (row.get(0), row.get(1), row.get(2))).collect();
    assert_eq!(scanned, INDEXES.map(|index| (index.to_owned(), 1, 0)));
    let seq_scans: i64 = setup
        .client
        .query_one("SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'outbox'", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(seq_scans, 0, "expected outbox::count_by_state not to seq scan outbox");
}

#[tokio::test]
async fn one_try_is_dead_after_its_first_failure_and_twenty_still_wait_after_their_twelfth() {
    let setup = Setup::new().await.unwrap();
    let once = setup
        .send_under(ADDRESS, serde_json::json!("once"), LASTING, policy(1, 1, 1))
        .await
        .unwrap();
    let twenty = setup
        .send_under(OTHER, serde_json::json!("twenty"), LASTING, policy(20, 1, 1))
        .await
        .unwrap();

    let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!((claimed.id(), claimed.tries().get(), claimed.tries().pause()), (once, 1, None));
    assert_eq!(
        setup.fail(claimed.hold(), "the only").await.unwrap(),
        database::queries::outbox::PutBack::Dead
    );
    let row = setup.row(once).await.unwrap();
    assert_eq!(
        (row.attempts, row.dead_at, row.last_error.as_deref()),
        (1, Some(0), Some("the only"))
    );

    let mut now = 0;
    for tries in 1..20 {
        let claimed = one(setup.claim(&[OTHER]).await.unwrap()).unwrap();
        assert_eq!((claimed.id(), claimed.tries().get()), (twenty, tries));
        assert_eq!(
            setup.fail(claimed.hold(), "refused").await.unwrap(),
            database::queries::outbox::PutBack::Retry { at: at(now + 1_000) }
        );
        now += 1_000;
        setup.at(now);
        if tries == 12 {
            let row = setup.row(twenty).await.unwrap();
            assert_eq!(
                (row.attempts, row.available_at, row.claim, row.dead_at),
                (12, now, None, None)
            );
        }
    }
    let last = one(setup.claim(&[OTHER]).await.unwrap()).unwrap();
    assert_eq!((last.tries().get(), last.tries().pause()), (20, None));
    assert_eq!(
        setup.fail(last.hold(), "refused").await.unwrap(),
        database::queries::outbox::PutBack::Dead
    );
    assert_eq!(setup.row(twenty).await.unwrap().attempts, 20);
}

#[tokio::test]
async fn each_message_keeps_the_policy_it_was_sent_under_whatever_its_address_has_since() {
    let setup = Setup::new().await.unwrap();
    let (first, second) = (policy(2, 5, 5), policy(3, 7, 7));
    let before =
        setup.send_under(ADDRESS, serde_json::json!("before"), LASTING, first).await.unwrap();
    let after =
        setup.send_under(ADDRESS, serde_json::json!("after"), LASTING, second).await.unwrap();

    let fail_each = async |expected: [(
        database::queries::outbox::MessageId,
        database::queries::outbox::PutBack,
    ); 2]| {
        let claim = setup.claim(&[ADDRESS]).await.unwrap();
        let mut put = Vec::new();
        for claimed in claim.messages {
            let policy = if claimed.id() == before { first } else { second };
            assert_eq!(claimed.tries().policy(), policy);
            put.push((claimed.id(), setup.fail(claimed.hold(), "refused").await.unwrap()));
        }
        put.sort_by_key(|(id, _)| *id);
        assert_eq!(put, expected);
    };
    fail_each([
        (before, database::queries::outbox::PutBack::Retry { at: at(5_000) }),
        (after, database::queries::outbox::PutBack::Retry { at: at(7_000) }),
    ])
    .await;
    setup.at(7_000);
    fail_each([
        (before, database::queries::outbox::PutBack::Dead),
        (after, database::queries::outbox::PutBack::Retry { at: at(14_000) }),
    ])
    .await;
}

#[tokio::test]
async fn a_revived_message_waits_under_its_id_with_its_error_and_a_fresh_round_of_tries() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let two = policy(2, 1, 1);
    let id = setup.send_under(ADDRESS, serde_json::json!({"n": 1}), LASTING, two).await.unwrap();
    assert!(notified_soon(&mut listener).await.unwrap());
    let die = async |from: i64, expected_revivals: u32| {
        let first = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        assert_eq!(
            (first.id(), first.tries().get(), first.revivals(), first.tries().policy()),
            (id, 1, expected_revivals, two)
        );
        setup.fail(first.hold(), "refused").await.unwrap();
        setup.at(from + 1_000);
        let last = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
        assert_eq!((last.id(), last.tries().get(), last.revivals()), (id, 2, expected_revivals));
        let put = setup.fail(last.hold(), "the last").await.unwrap();
        assert_eq!(put, database::queries::outbox::PutBack::Dead);
    };
    die(0, 0).await;
    let dead = database::queries::outbox::Counts {
        waiting: vec![],
        unhandled: vec![],
        dead: vec![counted(ADDRESS, 1)],
        expired: vec![],
        more: false,
    };
    assert_eq!(setup.count(&[ADDRESS]).await.unwrap(), dead);
    assert!(!notified_soon(&mut listener).await.unwrap());

    setup.at(5_000);
    assert_eq!(
        setup.revive(id, &[OTHER, ADDRESS]).await.unwrap(),
        database::queries::outbox::Revival::Revived
    );
    assert!(notified_soon(&mut listener).await.unwrap());
    let row = setup.row(id).await.unwrap();
    let state = (row.attempts, row.available_at, row.claim, row.last_error.as_deref(), row.dead_at);
    assert_eq!((state, row.revivals), ((0, 5_000, None, Some("the last"), None), 1));
    let waiting = database::queries::outbox::Counts {
        waiting: vec![counted(ADDRESS, 1)],
        dead: vec![],
        ..dead.clone()
    };
    assert_eq!(setup.count(&[ADDRESS]).await.unwrap(), waiting);
    assert_eq!(setup.dead(None, None).await.unwrap().messages, []);

    die(5_000, 1).await;
    let observed = setup
        .database
        .write(async |connection| {
            let states = database::queries::outbox::message_states(connection, &[id]).await?;
            let locked =
                database::queries::outbox::message_state_for_update(connection, id).await?;
            assert_eq!(states.get(&id), Some(&locked));
            let conflict = setup
                .client
                .query_one("SELECT id FROM outbox WHERE id = $1 FOR NO KEY UPDATE NOWAIT", &[&*id])
                .await
                .unwrap_err();
            assert_eq!(conflict.code(), Some(&tokio_postgres::error::SqlState::LOCK_NOT_AVAILABLE));
            Ok(locked)
        })
        .await
        .unwrap();
    assert_eq!(observed, database::queries::outbox::MessageState::Dead { revivals: 1 });
    let row = setup.row(id).await.unwrap();
    assert_eq!((row.attempts, row.dead_at, row.revivals), (2, Some(6_000), 1));
    assert_eq!(
        setup.revive(id, &[ADDRESS]).await.unwrap(),
        database::queries::outbox::Revival::Revived
    );
    assert_eq!(setup.row(id).await.unwrap().revivals, 2);
    let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!((claimed.id(), claimed.tries().get(), claimed.revivals()), (id, 1, 2));
    assert!(setup.finish(claimed.hold()).await.unwrap());
    assert_eq!(setup.rows().await.unwrap(), []);
}

#[tokio::test]
async fn a_revive_of_a_message_not_dead_past_its_expiry_or_of_another_address_changes_nothing() {
    let setup = Setup::new().await.unwrap();
    let one_try = policy(1, 1, 1);
    let dead_expiring = setup
        .send_under(ADDRESS, serde_json::json!({}), EXPIRING_IN_A_SECOND, one_try)
        .await
        .unwrap();
    let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    let put = setup.fail(claimed.hold(), "refused").await.unwrap();
    assert_eq!(put, database::queries::outbox::PutBack::Dead);
    let claimed = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    assert_eq!(one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap().id(), claimed);
    let dead_of_other = setup.dead_after_one_try(OTHER, "refused").await.unwrap();
    let expired =
        setup.send_kind(OTHER, serde_json::json!({}), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(setup.maintain(&[OTHER]).await.unwrap(), swept_expired(expired, OTHER));
    let waiting = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let before = setup.rows().await.unwrap();

    let none_dead = database::queries::outbox::Revival::NoneDead;
    for id in [waiting, claimed, expired] {
        assert_eq!(setup.revive(id, &[ADDRESS, OTHER]).await.unwrap(), none_dead, "{id:?}");
    }
    let past = database::queries::outbox::Revival::PastItsExpiry {
        expires_at: at(microseconds(SECOND.get())),
    };
    assert_eq!(setup.revive(dead_expiring, &[ADDRESS, OTHER]).await.unwrap(), past);
    assert_eq!(setup.revive(dead_expiring, &[OTHER]).await.unwrap(), none_dead);
    assert_eq!(setup.revive(dead_of_other, &[ADDRESS]).await.unwrap(), none_dead);
    let unsent = database::queries::outbox::MessageId::parse("999").unwrap();
    assert_eq!(setup.revive(unsent, &[ADDRESS, OTHER]).await.unwrap(), none_dead);
    let listed = setup.dead(Some(ADDRESS), None).await.unwrap();
    let expiries: Vec<_> = listed.messages.iter().map(|dead| (dead.id, dead.expiry)).collect();
    assert_eq!(
        expiries,
        [(
            dead_expiring,
            database::queries::outbox::Expiry::Expiring(at(microseconds(SECOND.get())))
        )]
    );
    assert_eq!(listed.now, at(microseconds(SECOND.get())));
    assert_eq!(setup.rows().await.unwrap(), before);
}

#[tokio::test]
async fn the_dead_are_listed_in_order_a_hundred_at_a_time_with_their_last_error() {
    let setup = Setup::new().await.unwrap();
    let first = setup.dead_after_one_try(ADDRESS, "first refused").await.unwrap();
    setup.at(5);
    let other = setup.dead_after_one_try(OTHER, "other refused").await.unwrap();
    let live = setup.send(ADDRESS, serde_json::json!({})).await.unwrap();
    let finished = setup.send(OTHER, serde_json::json!({})).await.unwrap();
    let finished_claim = setup.claim(&[OTHER]).await.unwrap();
    let finished_hold =
        finished_claim.messages.into_iter().find(|claimed| claimed.id() == finished).unwrap();
    assert!(setup.finish(finished_hold.hold()).await.unwrap());
    let expiring = setup
        .send_under(
            OTHER,
            serde_json::json!({}),
            database::queries::outbox::Kind::Expiring(database::queries::outbox::TimeToLive::new(
                std::time::Duration::from_secs(1),
            )),
            policy(2, 2_000, 2_000),
        )
        .await
        .unwrap();
    let expiring_claim = setup.claim(&[OTHER]).await.unwrap();
    let expiring_hold =
        expiring_claim.messages.into_iter().find(|claimed| claimed.id() == expiring).unwrap();
    assert_eq!(
        setup.fail(expiring_hold.hold(), "expired").await.unwrap(),
        database::queries::outbox::PutBack::Expired
    );
    let (first_state, live_state, finished_state, expired_state) = setup
        .database
        .write(async move |connection| {
            let dead_state =
                database::queries::outbox::message_state_for_update(connection, first).await?;
            let live_state =
                database::queries::outbox::message_state_for_update(connection, live).await?;
            let finished_state =
                database::queries::outbox::message_state_for_update(connection, finished).await?;
            let expired_state =
                database::queries::outbox::message_state_for_update(connection, expiring).await?;
            Ok((dead_state, live_state, finished_state, expired_state))
        })
        .await
        .unwrap();
    assert_eq!(first_state, database::queries::outbox::MessageState::Dead { revivals: 0 });
    assert_eq!(live_state, database::queries::outbox::MessageState::Live);
    assert_eq!(finished_state, database::queries::outbox::MessageState::Finished);
    assert_eq!(expired_state, database::queries::outbox::MessageState::Expired);

    let page = setup.dead(None, None).await.unwrap();
    let first_dead = database::queries::outbox::Dead {
        id: first,
        address: "a-message".to_owned(),
        payload: database::queries::outbox::Payload::new(serde_json::json!({})).unwrap(),
        created_at: at(0),
        dead_at: at(0),
        attempts: 1,
        revivals: 0,
        last_error: database::queries::outbox::OutboxError::cut("first refused"),
        expiry: database::queries::outbox::Expiry::Lasting,
    };
    let other_dead = database::queries::outbox::Dead {
        id: other,
        address: "another-message".to_owned(),
        created_at: at(5),
        dead_at: at(5),
        last_error: database::queries::outbox::OutboxError::cut("other refused"),
        ..first_dead.clone()
    };
    let listed = database::queries::outbox::DeadPage {
        now: at(5),
        messages: vec![first_dead.clone(), other_dead.clone()],
        more: false,
    };
    assert_eq!(page, listed);
    let of_other = setup.dead(Some(OTHER), None).await.unwrap();
    assert_eq!((of_other.messages, of_other.more), (vec![other_dead.clone()], false));
    let after_first = setup.dead(None, Some(first)).await.unwrap();
    assert_eq!(after_first.messages, std::slice::from_ref(&other_dead));
    assert_eq!(setup.dead(Some(ADDRESS), Some(first)).await.unwrap().messages, []);

    let more = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at,
                  tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency
                ) SELECT 'a-message', '{}', now(), 12, now(), 'refused', now(), 12, 1000, 600000,
                    0, 'lasting', 'concurrent'
                FROM generate_series(1, 99)";
    setup.client.batch_execute(more).await.unwrap();
    let page = setup.dead(None, None).await.unwrap();
    assert_eq!((page.messages.len(), page.more), (100, true));
    assert_eq!(page.messages[..2], [first_dead, other_dead]);
    let last = page.messages.last().unwrap().id;
    let rest = setup.dead(None, Some(last)).await.unwrap();
    assert_eq!((rest.messages.len(), rest.more), (1, false));
    assert!(*rest.messages[0].id > *last);
    let of_address = setup.dead(Some(ADDRESS), None).await.unwrap();
    assert_eq!((of_address.messages.len(), of_address.more), (100, false));
}

#[tokio::test]
async fn list_dead_metadata_matches_list_dead_across_filters_expiry_and_page_boundaries() {
    let setup = Setup::new().await.unwrap();

    let empty = setup.dead_metadata(None, None).await.unwrap();
    assert_eq!(empty.rows(), []);
    assert_eq!(empty.more_after(), None);

    let first = setup.dead_after_one_try(ADDRESS, "first refused").await.unwrap();
    setup.at(5);
    let expiring_id = setup
        .send_under(
            OTHER,
            serde_json::json!({"big": "payload"}),
            database::queries::outbox::Kind::Expiring(database::queries::outbox::TimeToLive::new(
                std::time::Duration::from_secs(60),
            )),
            policy(1, 1, 1),
        )
        .await
        .unwrap();
    let claim = setup.claim(&[OTHER]).await.unwrap();
    let claimed = one(claim).unwrap();
    assert_eq!(claimed.id(), expiring_id);
    assert_eq!(
        setup.fail(claimed.hold(), "expiring refused").await.unwrap(),
        database::queries::outbox::PutBack::Dead
    );

    let to_metadata =
        |dead: database::queries::outbox::Dead| database::queries::outbox::DeadMetadata {
            id: dead.id,
            address: dead.address,
            created_at: dead.created_at,
            dead_at: dead.dead_at,
            attempts: std::num::NonZeroU16::new(dead.attempts).unwrap(),
            revivals: dead.revivals,
            expiry: dead.expiry,
        };

    for (address, after) in [
        (None, None),
        (Some(ADDRESS), None),
        (Some(OTHER), None),
        (None, Some(first)),
        (Some(ADDRESS), Some(first)),
    ] {
        let full = setup.dead(address, after).await.unwrap();
        let meta = setup.dead_metadata(address, after).await.unwrap();
        let expected: Vec<_> = full.messages.into_iter().map(to_metadata).collect();
        assert_eq!(meta.more_after().is_some(), full.more);
        assert_eq!(meta.rows(), expected.as_slice());
    }

    let both = setup.dead_metadata(None, None).await.unwrap();
    assert_eq!(both.rows().len(), 2);
    assert_eq!(both.rows()[0].id, first);
    assert_eq!(both.rows()[0].expiry, database::queries::outbox::Expiry::Lasting);
    assert_eq!(both.rows()[1].id, expiring_id);
    assert_eq!(both.rows()[1].expiry, database::queries::outbox::Expiry::Expiring(at(60_000_005)));

    let ninety_eight = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at,
                  tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency
                ) SELECT 'a-message', '{}', now(), 12, now(), 'refused', now(), 12, 1000, 600000,
                    0, 'lasting', 'concurrent'
                FROM generate_series(1, 98)";
    setup.client.batch_execute(ninety_eight).await.unwrap();

    let exact_hundred = setup.dead_metadata(None, None).await.unwrap();
    assert_eq!((exact_hundred.rows().len(), exact_hundred.more_after().is_some()), (100, false));

    let one_more = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at,
                  tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency
                ) VALUES ('a-message', '{}', now(), 12, now(), 'refused', now(), 12, 1000, 600000,
                    0, 'lasting', 'concurrent')";
    setup.client.batch_execute(one_more).await.unwrap();

    let full_page = setup.dead(None, None).await.unwrap();
    let meta_page = setup.dead_metadata(None, None).await.unwrap();
    assert_eq!((meta_page.rows().len(), meta_page.more_after().is_some()), (100, true));
    let expected_page: Vec<_> = full_page.messages.into_iter().map(to_metadata).collect();
    assert_eq!(meta_page.rows(), expected_page.as_slice());

    let last = meta_page.more_after().unwrap().id;
    let rest = setup.dead_metadata(None, Some(last)).await.unwrap();
    assert_eq!((rest.rows().len(), rest.more_after().is_some()), (1, false));
    assert!(*rest.rows()[0].id > *last);

    let of_address = setup.dead_metadata(Some(ADDRESS), None).await.unwrap();
    assert_eq!((of_address.rows().len(), of_address.more_after().is_some()), (100, false));
}

const MESSAGES: usize = 200;
const WORKERS: usize = 2;
#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const ROUNDS: usize = MESSAGES / (WORKERS * BATCH.get() as usize);

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const _: () = assert!(ROUNDS * WORKERS * BATCH.get() as usize == MESSAGES);

#[tokio::test]
async fn two_workers_claiming_together_each_round_take_disjoint_messages_and_never_fail_each_other()
{
    let setup = Setup::new().await.unwrap();
    let payload = database::queries::outbox::Payload::new(serde_json::json!({})).unwrap();
    let sent = setup.database.write(async |connection| {
        let mut ids = Vec::with_capacity(MESSAGES);
        for _ in 0..MESSAGES {
            ids.push(
                database::queries::outbox::send(
                    connection,
                    ADDRESS,
                    &payload,
                    LASTING,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?,
            );
        }
        Ok(ids)
    });
    let sent: std::collections::BTreeSet<_> = sent.await.unwrap().into_iter().collect();
    assert_eq!(sent.len(), MESSAGES);

    let together = std::sync::Arc::new(tokio::sync::Barrier::new(WORKERS));
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let workers: Vec<_> = (0..WORKERS)
        .map(|_| {
            let database =
                database_at(&setup.test_database, &setup.microseconds, std::num::NonZeroU16::MIN);
            let together = std::sync::Arc::clone(&together);
            let attempts = std::sync::Arc::clone(&attempts);
            tokio::spawn(async move {
                let mut held = Vec::new();
                for round in 0..=ROUNDS {
                    together.wait().await;
                    let counted = std::sync::Arc::clone(&attempts);
                    let claim = database.write(async move |connection| {
                        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        database::queries::outbox::claim(connection, &batches(&[ADDRESS])).await
                    });
                    let claim = claim.await?;
                    let expected = if round < ROUNDS { usize::from(BATCH.get()) } else { 0 };
                    if claim.messages.len() != expected {
                        return Err(
                            format!("round {round}: {} messages", claim.messages.len()).into()
                        );
                    }
                    held.extend(
                        claim.messages.iter().map(database::queries::outbox::Claimed::hold),
                    );
                }
                Ok::<_, Failed>(held)
            })
        })
        .collect();
    let mut held = Vec::new();
    for worker in workers {
        let its_own = worker.await.unwrap().unwrap();
        assert_eq!(its_own.len(), MESSAGES / WORKERS);
        held.extend(its_own);
    }
    let attempts = attempts.load(std::sync::atomic::Ordering::SeqCst);
    let claims = WORKERS * (ROUNDS + 1);
    assert!(attempts > claims, "no claim was made again: {attempts} attempts of {claims} claims");

    let taken: std::collections::BTreeSet<_> = held.iter().map(|hold| hold.id()).collect();
    assert_eq!(taken.len(), held.len(), "a message claimed twice");
    assert_eq!(taken, sent);
    for hold in held {
        assert!(setup.finish(hold).await.unwrap());
    }
    assert_eq!(setup.rows().await.unwrap(), []);
}

const SERIAL_ROUNDS: usize = 20;

#[tokio::test]
async fn two_workers_claiming_a_serial_address_together_take_one_message_between_them() {
    let setup = Setup::new().await.unwrap();
    for _ in 0..SERIAL_ROUNDS {
        setup.send_serial(ADDRESS, serde_json::json!({})).await.unwrap();
    }

    let together = std::sync::Arc::new(tokio::sync::Barrier::new(WORKERS));
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let taken = std::sync::Arc::new(std::sync::Mutex::new(vec![0_usize; SERIAL_ROUNDS]));
    let workers: Vec<_> = (0..WORKERS)
        .map(|_| {
            let database =
                database_at(&setup.test_database, &setup.microseconds, std::num::NonZeroU16::MIN);
            let (together, attempts, taken) = (
                std::sync::Arc::clone(&together),
                std::sync::Arc::clone(&attempts),
                std::sync::Arc::clone(&taken),
            );
            tokio::spawn(async move {
                for round in 0..SERIAL_ROUNDS {
                    together.wait().await;
                    let counted = std::sync::Arc::clone(&attempts);
                    let claim = database.write(async move |connection| {
                        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let serial =
                            database::queries::outbox::Rooms::new(vec![room(ADDRESS, SERIAL)])
                                .unwrap();
                        database::queries::outbox::claim(connection, &serial).await
                    });
                    let claim = claim.await?;
                    taken.lock().unwrap()[round] += claim.messages.len();
                    together.wait().await;
                    for message in claim.messages {
                        let hold = message.hold();
                        let finished = database.write(async move |connection| {
                            database::queries::outbox::finish(connection, hold).await
                        });
                        assert!(finished.await?);
                    }
                    together.wait().await;
                }
                Ok::<_, Failed>(())
            })
        })
        .collect();
    for worker in workers {
        worker.await.unwrap().unwrap();
    }
    let attempts = attempts.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(*taken.lock().unwrap(), [1; SERIAL_ROUNDS], "{attempts} attempts");
    let claims = WORKERS * SERIAL_ROUNDS;
    assert!(attempts > claims, "no claim was made again: {attempts} attempts of {claims} claims");
    assert_eq!(setup.rows().await.unwrap(), []);
}

#[tokio::test]
async fn a_payload_past_what_a_notification_holds_is_claimed_whole() {
    let setup = Setup::new().await.unwrap();
    let mut listener = listening(&setup).await.unwrap();
    let large = serde_json::json!({"text": "x".repeat(20_000)});
    setup.send(ADDRESS, large.clone()).await.unwrap();
    tokio::time::timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    assert_eq!(**claimed.payload(), large);
}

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
    let notified = tokio::time::timeout(WAIT_MAX, listener.notified()).await.unwrap();
    let ended = notified.unwrap_err().to_string();
    assert!(ended.starts_with("the session that listened ended"), "{ended}");
}

fn kind(address: &str) -> &'static str {
    if address.is_empty() {
        "empty"
    } else if address.len() > database::queries::outbox::ADDRESS_SIZE_MAX {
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

#[test]
fn an_address_is_valid_exactly_when_the_domain_takes_it() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let select = "SELECT $1::text::outbox_address";

    let config = proptest::test_runner::Config {
        cases: 512,
        failure_persistence: None,
        ..proptest::test_runner::Config::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let seen = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let bytes = proptest::prop_oneof![
        4 => proptest::sample::select(b"az09-".to_vec()),
        1 => proptest::sample::select(b"AZ_ .`{/:".to_vec()),
    ];
    let short = proptest::collection::vec(bytes.clone(), 0..8);
    let long = proptest::collection::vec(
        proptest::prop_oneof![9 => proptest::strategy::Just(b'a'), 1 => bytes],
        60..70,
    );
    let addresses = proptest::prop_oneof![short, long]
        .prop_map(|bytes| bytes.into_iter().map(char::from).collect::<String>());
    runner
        .run(&addresses, |address| {
            seen.borrow_mut().insert(kind(&address));
            let taken = match runtime.block_on(setup.client.query_one(select, &[&address])) {
                Ok(_) => true,
                Err(error)
                    if error.code() == Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION) =>
                {
                    false
                },
                Err(error) => {
                    return Err(proptest::test_runner::TestCaseError::fail(error.to_string()));
                },
            };
            proptest::prop_assert_eq!(
                database::queries::outbox::Address::is_valid(&address),
                taken,
                "{:?}",
                address
            );
            Ok(())
        })
        .unwrap();

    let kinds = ["empty", "long", "a dash out of place", "words", "another byte"];
    assert_eq!(seen.into_inner(), kinds.into_iter().collect());
}

fn error() -> impl proptest::strategy::Strategy<Value = String> {
    let chars = proptest::sample::select(vec!['x', ' ', '\0', '\u{e9}', '\u{20ac}']);
    let short = proptest::collection::vec(chars.clone(), 0..8);
    let long = proptest::collection::vec(
        proptest::prop_oneof![9 => proptest::strategy::Just('x'), 1 => chars],
        1000..1100,
    );
    proptest::prop_oneof![short, long].prop_map(|chars| chars.into_iter().collect())
}

#[test]
fn a_cut_error_is_one_that_the_domain_takes_and_is_the_text_where_it_takes_that() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let select = "SELECT $1::text::outbox_error";
    let domain_takes = async |text: &str| match setup.client.query_one(select, &[&text]).await {
        Ok(_) => Ok(true),
        Err(error) => match error.code() {
            Some(
                &tokio_postgres::error::SqlState::CHECK_VIOLATION
                | &tokio_postgres::error::SqlState::CHARACTER_NOT_IN_REPERTOIRE,
            ) => Ok(false),
            _ => Err(error),
        },
    };

    let config = proptest::test_runner::Config {
        cases: 512,
        failure_persistence: None,
        ..proptest::test_runner::Config::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let (kept, changed) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    runner
        .run(&error(), |text| {
            let cut = database::queries::outbox::OutboxError::cut(&text);
            let as_is = runtime
                .block_on(domain_takes(&text))
                .map_err(|error| proptest::test_runner::TestCaseError::fail(error.to_string()))?;
            proptest::prop_assert!(runtime.block_on(domain_takes(&cut)).unwrap(), "{:?}", text);
            if as_is {
                kept.set(kept.get() + 1);
                proptest::prop_assert_eq!(&*cut, text.as_str());
            } else {
                changed.set(changed.get() + 1);
                proptest::prop_assert!(cut.len() <= database::queries::outbox::ERROR_SIZE_MAX);
            }
            Ok(())
        })
        .unwrap();

    assert!(kept.get() > 0 && changed.get() > 0, "{} {}", kept.get(), changed.get());
}

const SERIAL_UP: &str =
    include_str!("../../migrations/2026-11-12-150000-0000_outbox_incremental_id/up.sql");
const RULES_UP: &str = include_str!("../../migrations/2026-11-27-120000-0000_rules_in_rust/up.sql");
const RULES_DOWN: &str =
    include_str!("../../migrations/2026-11-27-120000-0000_rules_in_rust/down.sql");
const NO_SAMPLES_UP: &str =
    include_str!("../../migrations/2026-12-13-120000-0000_no_samples/up.sql");
const NO_SAMPLES_DOWN: &str =
    include_str!("../../migrations/2026-12-13-120000-0000_no_samples/down.sql");
const CONCURRENCY_UP: &str =
    include_str!("../../migrations/2026-11-28-140000-0000_outbox_concurrency/up.sql");
const CONCURRENCY_DOWN: &str =
    include_str!("../../migrations/2026-11-28-140000-0000_outbox_concurrency/down.sql");

const KIND_UP: &str = include_str!("../../migrations/2026-11-28-120000-0000_outbox_kind/up.sql");
const KIND_DOWN: &str =
    include_str!("../../migrations/2026-11-28-120000-0000_outbox_kind/down.sql");

const SERIAL_DOWN: &str =
    include_str!("../../migrations/2026-11-12-150000-0000_outbox_incremental_id/down.sql");

const NAMES_UP: &str = include_str!("../../migrations/2026-11-12-160000-0000_names_in_full/up.sql");
const NAMES_DOWN: &str =
    include_str!("../../migrations/2026-11-12-160000-0000_names_in_full/down.sql");

const EXPIRY_UP: &str =
    include_str!("../../migrations/2026-11-13-180000-0000_outbox_expiry/up.sql");
const EXPIRY_DOWN: &str =
    include_str!("../../migrations/2026-11-13-180000-0000_outbox_expiry/down.sql");

const POLICY_UP: &str =
    include_str!("../../migrations/2026-11-13-200000-0000_outbox_retry_policy/up.sql");
const POLICY_DOWN: &str =
    include_str!("../../migrations/2026-11-13-200000-0000_outbox_retry_policy/down.sql");

const ROWS_BUT_THE_ID: &str = "SELECT (to_jsonb(outbox) - 'id')::text FROM outbox ORDER BY id";

#[tokio::test]
async fn the_migration_numbers_the_messages_already_sent_in_the_order_that_they_were_sent() {
    let setup = Setup::new().await.unwrap();
    setup.client.batch_execute(NO_SAMPLES_DOWN).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_DOWN).await.unwrap();
    setup.client.batch_execute(KIND_DOWN).await.unwrap();
    setup.client.batch_execute(RULES_DOWN).await.unwrap();
    setup.client.batch_execute(POLICY_DOWN).await.unwrap();
    setup.client.batch_execute(EXPIRY_DOWN).await.unwrap();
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
    assert_eq!(
        payloads,
        [serde_json::json!(1), serde_json::json!(2), serde_json::json!(3), serde_json::json!(4)]
    );

    setup.client.batch_execute(SERIAL_UP).await.unwrap();
    setup.client.batch_execute(NAMES_UP).await.unwrap();
    let ids = setup.client.query("SELECT id FROM outbox ORDER BY id", &[]).await.unwrap();
    let ids: Vec<i64> = ids.iter().map(|row| row.get(0)).collect();
    assert_eq!(ids, [1, 2, 3, 4]);
    assert_eq!(rows(setup.client.query(ROWS_BUT_THE_ID, &[]).await.unwrap()), before);
    setup.client.batch_execute(EXPIRY_UP).await.unwrap();
    setup.client.batch_execute(POLICY_UP).await.unwrap();
    setup.client.batch_execute(RULES_UP).await.unwrap();
    setup.client.batch_execute(KIND_UP).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_UP).await.unwrap();
    setup.client.batch_execute(NO_SAMPLES_UP).await.unwrap();
    let next = setup.send(ADDRESS, serde_json::json!({"n": 5})).await.unwrap();
    assert_eq!(*next, 5);

    setup.client.batch_execute("DELETE FROM outbox WHERE id = 5").await.unwrap();
    setup.client.batch_execute(NO_SAMPLES_DOWN).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_DOWN).await.unwrap();
    setup.client.batch_execute(KIND_DOWN).await.unwrap();
    setup.client.batch_execute(RULES_DOWN).await.unwrap();
    setup.client.batch_execute(POLICY_DOWN).await.unwrap();
    setup.client.batch_execute(EXPIRY_DOWN).await.unwrap();
    setup.client.batch_execute(NAMES_DOWN).await.unwrap();
    setup.client.batch_execute(SERIAL_DOWN).await.unwrap();
    let by_payload = "SELECT (to_jsonb(outbox) - 'id')::text FROM outbox ORDER BY payload";
    assert_eq!(rows(setup.client.query(by_payload, &[]).await.unwrap()), before);
    let times = "SELECT count(*) FROM outbox
                  WHERE uuid_extract_timestamp(id) - created_at
                    BETWEEN INTERVAL '0' AND INTERVAL '1 second'";
    assert_eq!(setup.client.query_one(times, &[]).await.unwrap().get::<_, i64>(0), 4);
}

#[tokio::test]
async fn the_expiry_s_down_deletes_the_expired_and_keeps_the_rest_and_its_up_expires_none() {
    let mut setup = Setup::new().await.unwrap();
    let lasting = setup.send(ADDRESS, serde_json::json!("lasting")).await.unwrap();
    let expiring = setup
        .send_kind(ADDRESS, serde_json::json!("expiring"), EXPIRING_IN_A_SECOND)
        .await
        .unwrap();
    let stale =
        setup.send_kind(OTHER, serde_json::json!("stale"), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(setup.maintain(&[OTHER]).await.unwrap(), swept_expired(stale, OTHER));
    let all_but_the_expiry = "SELECT (to_jsonb(outbox) - 'expires_at' - 'expired_at')::text
                              FROM outbox WHERE id <> $1 ORDER BY id";
    let rows = |rows: Vec<tokio_postgres::Row>| -> Vec<serde_json::Value> {
        rows.iter().map(|row| serde_json::from_str(row.get(0)).unwrap()).collect()
    };
    setup.client.batch_execute(NO_SAMPLES_DOWN).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_DOWN).await.unwrap();
    setup.client.batch_execute(KIND_DOWN).await.unwrap();
    setup.client.batch_execute(RULES_DOWN).await.unwrap();
    setup.client.batch_execute(POLICY_DOWN).await.unwrap();
    let before = rows(setup.client.query(all_but_the_expiry, &[&*stale]).await.unwrap());

    setup.client.batch_execute(EXPIRY_DOWN).await.unwrap();
    let kept = "SELECT to_jsonb(outbox)::text FROM outbox WHERE id <> $1 ORDER BY id";
    assert_eq!(rows(setup.client.query(kept, &[&*stale]).await.unwrap()), before);
    let ids = setup.client.query("SELECT id FROM outbox ORDER BY id", &[]).await.unwrap();
    let ids: Vec<i64> = ids.iter().map(|row| row.get(0)).collect();
    assert_eq!(ids, [*lasting, *expiring]);

    setup.client.batch_execute(EXPIRY_UP).await.unwrap();
    setup.client.batch_execute(POLICY_UP).await.unwrap();
    setup.client.batch_execute(RULES_UP).await.unwrap();
    setup.client.batch_execute(KIND_UP).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_UP).await.unwrap();
    setup.client.batch_execute(NO_SAMPLES_UP).await.unwrap();
    setup.reconnect();
    let rows = setup.rows().await.unwrap();
    assert!(rows.iter().all(|row| row.expires_at.is_none() && row.expired_at.is_none()));
    let claim = setup.claim(&[ADDRESS]).await.unwrap();
    let mut claimed: Vec<_> =
        claim.messages.iter().map(database::queries::outbox::Claimed::id).collect();
    claimed.sort();
    assert_eq!(claimed, [lasting, expiring]);
    assert_eq!(setup.maintain(&[ADDRESS]).await.unwrap(), NOTHING_SWEPT);
}

#[tokio::test]
async fn the_policy_s_down_deletes_what_the_release_before_cannot_hold_and_its_up_keeps_the_rest() {
    let mut setup = Setup::new().await.unwrap();
    let dead_of_one_try = setup.dead_after_one_try(OTHER, "refused").await.unwrap();
    let revived = setup.dead_after_one_try(ADDRESS, "refused").await.unwrap();
    assert_eq!(
        setup.revive(revived, &[ADDRESS]).await.unwrap(),
        database::queries::outbox::Revival::Revived
    );
    let waiting = setup.send(ADDRESS, serde_json::json!("waiting")).await.unwrap();
    let past = "INSERT INTO outbox (
                  address, payload, created_at, attempts, available_at, last_error, dead_at,
                  tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency
                ) VALUES
                  ('a-message', '\"twelfth\"', now(), 12, now(), 'refused', NULL,
                   20, 1000, 600000, 0, 'lasting', 'concurrent'),
                  ('a-message', '\"thirteenth\"', now(), 13, now(), 'refused', now(),
                   13, 1000, 600000, 0, 'lasting', 'concurrent'),
                  ('a-message', '\"dead\"', now(), 12, now(), 'refused', now(),
                   12, 1000, 600000, 0, 'lasting', 'concurrent')";
    setup.client.batch_execute(past).await.unwrap();
    setup.client.batch_execute(NO_SAMPLES_DOWN).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_DOWN).await.unwrap();
    let all_but_the_policy = "SELECT (to_jsonb(outbox) - 'tries_max' - 'pause_first_ms'
                                - 'pause_max_ms' - 'revivals' - 'kind')::text
                              FROM outbox WHERE payload <> '\"twelfth\"'
                                AND payload <> '\"thirteenth\"' AND id <> $1
                              ORDER BY id";
    let rows = |rows: Vec<tokio_postgres::Row>| -> Vec<serde_json::Value> {
        rows.iter().map(|row| serde_json::from_str(row.get(0)).unwrap()).collect()
    };
    let before = rows(setup.client.query(all_but_the_policy, &[&*revived]).await.unwrap());
    assert_eq!(before.len(), 3);

    setup.client.batch_execute(KIND_DOWN).await.unwrap();
    setup.client.batch_execute(RULES_DOWN).await.unwrap();
    setup.client.batch_execute(POLICY_DOWN).await.unwrap();
    let kept = "SELECT to_jsonb(outbox)::text FROM outbox ORDER BY id";
    assert_eq!(rows(setup.client.query(kept, &[]).await.unwrap()), before);
    let ids = setup.client.query("SELECT id FROM outbox ORDER BY id LIMIT 2", &[]).await.unwrap();
    let ids: Vec<i64> = ids.iter().map(|row| row.get(0)).collect();
    assert_eq!(ids, [*dead_of_one_try, *waiting]);

    setup.client.batch_execute(POLICY_UP).await.unwrap();
    setup.client.batch_execute(RULES_UP).await.unwrap();
    setup.client.batch_execute(KIND_UP).await.unwrap();
    setup.client.batch_execute(CONCURRENCY_UP).await.unwrap();
    setup.client.batch_execute(NO_SAMPLES_UP).await.unwrap();
    setup.reconnect();
    let concurrencies =
        setup.client.query("SELECT DISTINCT concurrency::text FROM outbox", &[]).await.unwrap();
    let concurrencies: Vec<&str> = concurrencies.iter().map(|row| row.get(0)).collect();
    assert_eq!(concurrencies, ["concurrent"]);
    let policies = "SELECT DISTINCT tries_max::smallint, pause_first_ms::integer,
                      pause_max_ms::integer, revivals::integer
                    FROM outbox";
    let policies = setup.client.query(policies, &[]).await.unwrap();
    let policies: Vec<(i16, i32, i32, i32)> =
        policies.iter().map(|row| (row.get(0), row.get(1), row.get(2), row.get(3))).collect();
    assert_eq!(policies.len(), 2, "{policies:?}");
    assert!(policies.contains(&(12, 1_000, 600_000, 0)), "{policies:?}");
    assert!(policies.contains(&(1, 1_000, 600_000, 0)), "{policies:?}");
    let dead = setup.dead(Some(OTHER), None).await.unwrap();
    let tries = dead.messages.iter().map(|dead| (dead.id, dead.attempts)).collect::<Vec<_>>();
    assert_eq!(tries, [(dead_of_one_try, 1)]);
    assert_eq!(
        setup.revive(dead_of_one_try, &[OTHER]).await.unwrap(),
        database::queries::outbox::Revival::Revived
    );
    let claimed = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap();
    let default = database::queries::outbox::Policy::DEFAULT;
    assert_eq!((claimed.id(), claimed.tries().policy()), (waiting, default));
}

#[tokio::test]
async fn the_kind_s_up_names_each_message_by_its_expiry_and_its_down_keeps_the_rest() {
    let setup = Setup::new().await.unwrap();
    let dead = setup.dead_after_one_try(ADDRESS, "refused").await.unwrap();
    let lasting = setup.send(ADDRESS, serde_json::json!("lasting")).await.unwrap();
    let expiring = setup
        .send_kind(ADDRESS, serde_json::json!("expiring"), EXPIRING_IN_A_SECOND)
        .await
        .unwrap();
    let stale =
        setup.send_kind(OTHER, serde_json::json!("stale"), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(setup.maintain(&[OTHER]).await.unwrap(), swept_expired(stale, OTHER));
    let rows = |rows: Vec<tokio_postgres::Row>| -> Vec<serde_json::Value> {
        rows.iter().map(|row| serde_json::from_str(row.get(0)).unwrap()).collect()
    };
    let all_but_the_kind = "SELECT (to_jsonb(outbox) - 'kind')::text FROM outbox ORDER BY id";
    let before = rows(setup.client.query(all_but_the_kind, &[]).await.unwrap());
    let named = |id: database::queries::outbox::MessageId, kind: &str| (*id, kind.to_owned());
    let expected_kinds = [
        named(dead, "lasting"),
        named(lasting, "lasting"),
        named(expiring, "expiring"),
        named(stale, "expiring"),
    ];
    let kinds = async || -> Vec<(i64, String)> {
        let rows = setup.client.query("SELECT id, kind::text FROM outbox ORDER BY id", &[]);
        rows.await.unwrap().iter().map(|row| (row.get(0), row.get(1))).collect()
    };
    assert_eq!(kinds().await, expected_kinds);

    setup.client.batch_execute(KIND_DOWN).await.unwrap();
    let all = "SELECT to_jsonb(outbox)::text FROM outbox ORDER BY id";
    assert_eq!(rows(setup.client.query(all, &[]).await.unwrap()), before);

    setup.client.batch_execute(KIND_UP).await.unwrap();
    assert_eq!(rows(setup.client.query(all_but_the_kind, &[]).await.unwrap()), before);
    assert_eq!(kinds().await, expected_kinds);
}

#[tokio::test]
async fn a_fail_whose_row_s_kind_or_expiry_moved_under_it_writes_nothing() {
    let setup = Setup::new().await.unwrap();
    let one_try = policy(1, 1, 1);
    let dead_id =
        setup.send_under(ADDRESS, serde_json::json!("dead"), LASTING, one_try).await.unwrap();
    let dead_hold = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap().hold();
    setup
        .client
        .batch_execute(&format!(
            "UPDATE outbox SET kind = 'expiring', expires_at = created_at + INTERVAL '1 second'
             WHERE id = {}",
            *dead_id
        ))
        .await
        .unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(
        setup.fail(dead_hold, "refused").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert_eq!(setup.row(dead_id).await.unwrap().dead_at, None);

    setup.at(0);
    let expired_id = setup
        .send_under(OTHER, serde_json::json!("expired"), EXPIRING_IN_A_SECOND, one_try)
        .await
        .unwrap();
    let expired_hold = one(setup.claim(&[OTHER]).await.unwrap()).unwrap().hold();
    setup
        .client
        .batch_execute(&format!(
            "UPDATE outbox SET kind = 'lasting', expires_at = NULL WHERE id = {}",
            *expired_id
        ))
        .await
        .unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(
        setup.fail(expired_hold, "refused").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert_eq!(setup.row(expired_id).await.unwrap().expired_at, None);

    setup.at(0);
    let extended_last_id = setup
        .send_under(OTHER, serde_json::json!("extended-last"), EXPIRING_IN_A_SECOND, one_try)
        .await
        .unwrap();
    let extended_last_hold = one(setup.claim(&[OTHER]).await.unwrap()).unwrap().hold();
    setup
        .client
        .batch_execute(&format!(
            "UPDATE outbox SET expires_at = created_at + INTERVAL '10 seconds' WHERE id = {}",
            *extended_last_id
        ))
        .await
        .unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(
        setup.fail(extended_last_hold, "refused").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    let row = setup.row(extended_last_id).await.unwrap();
    assert_eq!((row.expired_at, row.claim.is_some()), (None, true));

    setup.at(0);
    let extended_retry_id = setup
        .send_kind(OTHER, serde_json::json!("extended-retry"), EXPIRING_IN_A_SECOND)
        .await
        .unwrap();
    let extended_retry_hold = one(setup.claim(&[OTHER]).await.unwrap()).unwrap().hold();
    setup
        .client
        .batch_execute(&format!(
            "UPDATE outbox SET expires_at = created_at + INTERVAL '10 seconds' WHERE id = {}",
            *extended_retry_id
        ))
        .await
        .unwrap();
    assert_eq!(
        setup.fail(extended_retry_hold, "refused").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    let row = setup.row(extended_retry_id).await.unwrap();
    assert_eq!((row.expired_at, row.claim.is_some()), (None, true));

    setup.at(0);
    let retry_id = setup.send(ADDRESS, serde_json::json!("retry")).await.unwrap();
    let retry_hold = one(setup.claim(&[ADDRESS]).await.unwrap()).unwrap().hold();
    setup
        .client
        .batch_execute(&format!(
            "UPDATE outbox SET kind = 'expiring', expires_at = created_at + INTERVAL '1 second'
             WHERE id = {}",
            *retry_id
        ))
        .await
        .unwrap();
    assert_eq!(
        setup.fail(retry_hold, "refused").await.unwrap(),
        database::queries::outbox::PutBack::Lost
    );
    assert!(setup.row(retry_id).await.unwrap().claim.is_some());
}

#[tokio::test]
async fn message_states_returns_states_for_empty_live_dead_expired_and_finished_ids() {
    let setup = Setup::new().await.unwrap();
    let empty = setup
        .database
        .read(async |connection| database::queries::outbox::message_states(connection, &[]).await)
        .await
        .unwrap();
    assert_eq!(empty, std::collections::BTreeMap::new());

    let live_id = setup.send(ADDRESS, serde_json::json!("live")).await.unwrap();
    let dead_id = setup.dead_after_one_try(ADDRESS, "failed").await.unwrap();
    let finished_id = setup.send(ADDRESS, serde_json::json!("finished")).await.unwrap();
    let finished_claim = setup.claim(&[ADDRESS]).await.unwrap();
    let finished_hold = finished_claim
        .messages
        .into_iter()
        .find(|claimed| claimed.id() == finished_id)
        .unwrap()
        .hold();
    assert!(setup.finish(finished_hold).await.unwrap());

    let expired_id =
        setup.send_kind(OTHER, serde_json::json!("expired"), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()));
    assert_eq!(setup.maintain(&[OTHER]).await.unwrap(), swept_expired(expired_id, OTHER));

    let ids = [live_id, dead_id, expired_id, finished_id];
    let states = setup
        .database
        .read(async |connection| database::queries::outbox::message_states(connection, &ids).await)
        .await
        .unwrap();
    let expected = std::collections::BTreeMap::from([
        (live_id, database::queries::outbox::MessageState::Live),
        (dead_id, database::queries::outbox::MessageState::Dead { revivals: 0 }),
        (expired_id, database::queries::outbox::MessageState::Expired),
        (finished_id, database::queries::outbox::MessageState::Finished),
    ]);
    assert_eq!(states, expected);
}

#[tokio::test]
async fn delete_dead_delete_inactive_and_delete_expired_before_respect_state_and_bounds() {
    let setup = Setup::new().await.unwrap();
    let live_id = setup.send(ADDRESS, serde_json::json!("live")).await.unwrap();
    let dead_a = setup.dead_after_one_try(ADDRESS, "failed-a").await.unwrap();
    let dead_b = setup.dead_after_one_try(ADDRESS, "failed-b").await.unwrap();

    let exp_1 =
        setup.send_kind(OTHER, serde_json::json!("exp-1"), EXPIRING_IN_A_SECOND).await.unwrap();
    let exp_2 =
        setup.send_kind(OTHER, serde_json::json!("exp-2"), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()));
    let expired_first = setup.maintain(&[OTHER]).await.unwrap();
    assert_eq!(expired_first.expired.len(), 2);

    let exp_3 =
        setup.send_kind(OTHER, serde_json::json!("exp-3"), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()) * 2);
    assert_eq!(setup.maintain(&[OTHER]).await.unwrap(), swept_expired(exp_3, OTHER));

    let exp_4 =
        setup.send_kind(OTHER, serde_json::json!("exp-4"), EXPIRING_IN_A_SECOND).await.unwrap();
    setup.at(microseconds(SECOND.get()) * 3);
    assert_eq!(setup.maintain(&[OTHER]).await.unwrap(), swept_expired(exp_4, OTHER));

    let dead_results = setup
        .database
        .write(async move |connection| {
            let live = database::queries::outbox::delete_dead(connection, live_id).await?;
            let expired = database::queries::outbox::delete_dead(connection, exp_4).await?;
            let dead = database::queries::outbox::delete_dead(connection, dead_a).await?;
            let again = database::queries::outbox::delete_dead(connection, dead_a).await?;
            Ok((live, expired, dead, again))
        })
        .await
        .unwrap();
    assert_eq!(dead_results, (false, false, true, false));

    let inactive_results = setup
        .database
        .write(async move |connection| {
            let live = database::queries::outbox::delete_inactive(connection, live_id).await?;
            let dead = database::queries::outbox::delete_inactive(connection, dead_b).await?;
            let expired = database::queries::outbox::delete_inactive(connection, exp_4).await?;
            Ok((live, dead, expired))
        })
        .await
        .unwrap();
    assert_eq!(inactive_results, (false, true, true));

    let cutoff = at(microseconds(SECOND.get()) * 2);
    let batch_one = std::num::NonZeroU16::new(1).unwrap();
    let first_pruned = setup
        .database
        .write(async move |connection| {
            database::queries::outbox::delete_expired_before(connection, cutoff, batch_one).await
        })
        .await
        .unwrap();
    assert_eq!(first_pruned, 1);

    let second_pruned = setup
        .database
        .write(async move |connection| {
            database::queries::outbox::delete_expired_before(
                connection,
                cutoff,
                std::num::NonZeroU16::new(10).unwrap(),
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(second_pruned, 1);

    let states = setup
        .database
        .read(async move |connection| {
            database::queries::outbox::message_states(
                connection,
                &[live_id, dead_a, dead_b, exp_1, exp_2, exp_3, exp_4],
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(states.get(&live_id), Some(&database::queries::outbox::MessageState::Live));
    assert_eq!(states.get(&dead_a), Some(&database::queries::outbox::MessageState::Finished));
    assert_eq!(states.get(&dead_b), Some(&database::queries::outbox::MessageState::Finished));
    assert_eq!(states.get(&exp_1), Some(&database::queries::outbox::MessageState::Finished));
    assert_eq!(states.get(&exp_2), Some(&database::queries::outbox::MessageState::Finished));
    assert_eq!(states.get(&exp_3), Some(&database::queries::outbox::MessageState::Expired));
    assert_eq!(states.get(&exp_4), Some(&database::queries::outbox::MessageState::Finished));
}
