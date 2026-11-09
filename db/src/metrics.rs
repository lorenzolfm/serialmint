//! What the pool and the transactions record, through the OpenTelemetry API, which records nothing
//! until the process installs a provider, so that neither a test nor a copy with no exporter needs
//! any setup. The pool's are the semantic conventions' for a database client's pool, by the
//! database's name. The transactions' have no convention to follow, and count a mode each.

use std::sync::{Arc, OnceLock};

use diesel_async::{AsyncPgConnection, pooled_connection::deadpool::Pool};
use opentelemetry::{
    KeyValue, global,
    metrics::{Counter, Histogram, ObservableUpDownCounter},
};

use crate::tx::Mode;

/// The buckets, in seconds, of the wait for a connection: the request layer's, as the conventions
/// give none for this.
const WAIT_BUCKETS: [f64; 14] =
    [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0];

/// What the pool and the transactions record to: the [`Metrics`], made on first use, from the
/// meter that the process has by then, as a pool is built before the process sets one up, and
/// instruments made before would record nothing for good.
#[derive(Clone)]
pub(crate) struct Recorder {
    made: Arc<OnceLock<Metrics>>,
    pool: Pool<AsyncPgConnection>,
    pool_name: KeyValue,
}

impl Recorder {
    /// For `pool`, named `pool_name`, which is never empty, as a series with no name can't be
    /// told from one that lost its name.
    pub(crate) fn new(pool: Pool<AsyncPgConnection>, pool_name: &str) -> Self {
        assert!(!pool_name.is_empty(), "a pool with no name");
        let pool_name = KeyValue::new("db.client.connection.pool.name", pool_name.to_owned());
        Self { made: Arc::new(OnceLock::new()), pool, pool_name }
    }

    pub(crate) fn get(&self) -> &Metrics {
        self.made.get_or_init(|| Metrics::new(&self.pool, &self.pool_name))
    }
}

pub(crate) struct Metrics {
    /// Attempts that the server couldn't serialize, the last of a transaction's included.
    serialization_failures: Counter<u64>,
    /// Transactions whose every attempt failed to serialize, so that they gave up.
    exhausted: Counter<u64>,
    /// How long taking a connection from the pool took, whether it got one or not.
    wait_time: Histogram<f64>,
    /// The connections that the pool holds, used and idle, read as each export asks. Held, as the
    /// count is the pool's for as long as the process holds the meter.
    _connections: ObservableUpDownCounter<i64>,
    pool_name: KeyValue,
}

impl Metrics {
    fn new(pool: &Pool<AsyncPgConnection>, pool_name: &KeyValue) -> Self {
        let meter = global::meter("db");
        let serialization_failures = meter
            .u64_counter("db.transaction.serialization_failures")
            .with_description("Attempts at a transaction that the server couldn't serialize")
            .with_unit("{attempt}")
            .build();
        let exhausted = meter
            .u64_counter("db.transaction.exhausted")
            .with_description(
                "Transactions that gave up after their last attempt failed to serialize",
            )
            .with_unit("{transaction}")
            .build();
        let wait_time = meter
            .f64_histogram("db.client.connection.wait_time")
            .with_description("How long taking a connection from the pool took")
            .with_unit("s")
            .with_boundaries(WAIT_BUCKETS.to_vec())
            .build();
        let observed = pool.clone();
        let named = pool_name.clone();
        let connections = meter
            .i64_observable_up_down_counter("db.client.connection.count")
            .with_description("The connections that the pool holds, by whether each is in use")
            .with_unit("{connection}")
            .with_callback(move |observer| {
                // deadpool reads both counts under one lock, and takes the idle ones out of the
                // size, and nothing resizes the pool.
                let status = observed.status();
                assert!(status.size <= status.max_size, "{status:?}");
                assert!(status.available <= status.size, "{status:?}");
                let idle = status.available;
                let used = status.size - idle;
                for (state, count) in [("used", used), ("idle", idle)] {
                    #[expect(clippy::expect_used, reason = "at most the pool's size, a few dozen")]
                    let count = i64::try_from(count).expect("a pool's connections fit an i64");
                    let state = KeyValue::new("db.client.connection.state", state);
                    observer.observe(count, &[state, named.clone()]);
                }
            })
            .build();
        Self {
            serialization_failures,
            exhausted,
            wait_time,
            _connections: connections,
            pool_name: pool_name.clone(),
        }
    }

    /// An attempt of a transaction of `M` that failed to serialize.
    pub(crate) fn serialization_failure<M: Mode>(&self) {
        self.serialization_failures.add(1, &[mode_attribute::<M>()]);
    }

    /// A transaction of `M` that gave up.
    pub(crate) fn exhausted<M: Mode>(&self) {
        self.exhausted.add(1, &[mode_attribute::<M>()]);
    }

    /// A wait for a connection that took `seconds`.
    pub(crate) fn waited(&self, seconds: f64) {
        self.wait_time.record(seconds, std::slice::from_ref(&self.pool_name));
    }
}

/// `M` by its name, so that the mode is one of the two that there are.
fn mode_attribute<M: Mode>() -> KeyValue {
    KeyValue::new("db.transaction.mode", M::NAME)
}
