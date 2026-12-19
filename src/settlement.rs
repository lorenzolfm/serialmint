use tracing::Instrument as _;

pub const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub const RETRY_AFTER_MIN: std::time::Duration = std::time::Duration::from_millis(1);

pub const RETRY_AFTER_MAX: std::time::Duration = std::time::Duration::from_mins(5);

pub const OPEN_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

pub const OPEN_WAIT_MIN: std::time::Duration = std::time::Duration::from_millis(1);

const IDLE_SYNC_DELAY: std::time::Duration = crate::lightning::STREAM_IDLE_TIMEOUT;

const _: () = assert!(!RETRY_AFTER_MIN.is_zero());
const _: () = assert!(!RETRY_AFTER.is_zero());
const _: () = assert!(RETRY_AFTER_MIN.as_nanos() <= RETRY_AFTER.as_nanos());
const _: () = assert!(RETRY_AFTER.as_nanos() <= RETRY_AFTER_MAX.as_nanos());
const _: () = assert!(!OPEN_WAIT_MIN.is_zero());
const _: () = assert!(OPEN_WAIT_MIN.as_nanos() <= OPEN_WAIT_MAX.as_nanos());
const _: () =
    assert!(crate::lightning::SUBSCRIBE_OPEN_TIMEOUT_MAX.as_nanos() < OPEN_WAIT_MAX.as_nanos());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subscriber {
    retry_after: std::time::Duration,
    open_wait_max: std::time::Duration,
}

impl Default for Subscriber {
    fn default() -> Self {
        Self::new()
    }
}

impl Subscriber {
    #[must_use]
    pub const fn new() -> Self {
        Self { retry_after: RETRY_AFTER, open_wait_max: OPEN_WAIT_MAX }
    }

    #[must_use]
    pub const fn retry_after(self, after: std::time::Duration) -> Self {
        assert!(after.as_nanos() >= RETRY_AFTER_MIN.as_nanos(), "a retry pause of 1ms at least");
        assert!(
            after.as_nanos() <= RETRY_AFTER_MAX.as_nanos(),
            "a retry pause of 5 minutes at most"
        );
        Self { retry_after: after, ..self }
    }

    #[must_use]
    pub const fn open_wait_max(self, wait: std::time::Duration) -> Self {
        assert!(
            wait.as_nanos() >= OPEN_WAIT_MIN.as_nanos(),
            "a stream-open timeout of 1ms at least"
        );
        assert!(
            wait.as_nanos() <= OPEN_WAIT_MAX.as_nanos(),
            "a stream-open timeout of OPEN_WAIT_MAX at most"
        );
        Self { open_wait_max: wait, ..self }
    }
}

pub async fn run(
    subscriber: Subscriber,
    database: database_runtime::Database,
    lightning: std::sync::Arc<dyn crate::lightning::Lightning>,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    let session = Session::Paused { until: tokio::time::Instant::now() };
    let gauge = ListeningGauge::new();
    let mut subscribing = Subscribing { subscriber, database, lightning, session, gauge };
    loop {
        if stop.is_closed() {
            return Ok(());
        }
        match &mut subscribing.session {
            Session::Paused { until } => {
                let until = *until;
                if !pause_ended(until, tokio::time::Instant::now()) {
                    tokio::select! {
                        biased;
                        () = stop.closed() => return Ok(()),
                        () = tokio::time::sleep_until(until) => {},
                    }
                }
                if stop.is_closed() {
                    return Ok(());
                }
                subscribing.subscribe(&stop).await;
            },
            Session::Listening { stream, sync_pending, .. } => {
                let first = if let Some(at) = *sync_pending {
                    enum NextEvent {
                        Stopped,
                        Idle,
                        Message(
                            Result<features::mint::SettledInvoice, crate::lightning::StreamEnded>,
                        ),
                    }
                    let event = tokio::select! {
                        biased;
                        () = stop.closed() => NextEvent::Stopped,
                        first = stream.next() => NextEvent::Message(first),
                        () = tokio::time::sleep(IDLE_SYNC_DELAY) => NextEvent::Idle,
                    };
                    match event {
                        NextEvent::Stopped => return Ok(()),
                        NextEvent::Idle => {
                            match subscribing.record_sync(at, &stop).await {
                                SyncRecorded::Recorded => {
                                    let Session::Listening { sync_pending, .. } =
                                        &mut subscribing.session
                                    else {
                                        unreachable!(
                                            "record_sync leaves the listening session active"
                                        );
                                    };
                                    *sync_pending = None;
                                },
                                SyncRecorded::Failed => subscribing.pause(),
                                SyncRecorded::Stopped => return Ok(()),
                            }
                            continue;
                        },
                        NextEvent::Message(first) => first,
                    }
                } else {
                    tokio::select! {
                        biased;
                        () = stop.closed() => return Ok(()),
                        first = stream.next() => first,
                    }
                };
                let invoice = match first {
                    Ok(invoice) => invoice,
                    Err(ended) => {
                        subscribing.listen_again(&ended);
                        continue;
                    },
                };
                let mut batch = SettledBatch::new(invoice);
                let ended = drain(stream, &mut batch);
                if let Some(ended @ crate::lightning::StreamEnded::InvalidResponse(_)) = ended {
                    subscribing.listen_again(&ended);
                    continue;
                }
                match subscribing.credit(batch, &stop).await {
                    Credit::Credited { committed_at } => {
                        if let Some(ended) = ended {
                            subscribing.listen_again(&ended);
                        } else {
                            let Session::Listening { sync_pending, .. } = &mut subscribing.session
                            else {
                                unreachable!("credit leaves the listening session active");
                            };
                            *sync_pending = Some(committed_at);
                        }
                    },
                    Credit::Failed => match ended {
                        Some(ended) => subscribing.listen_again(&ended),
                        None => subscribing.pause(),
                    },
                    Credit::Stopped => return Ok(()),
                }
            },
        }
    }
}

struct SettledBatch {
    invoices: Vec<features::mint::SettledInvoice>,
    max_settle_index: u64,
}

impl SettledBatch {
    fn new(first: features::mint::SettledInvoice) -> Self {
        let max_settle_index = u64::try_from(*first.settle_index)
            .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let mut invoices = Vec::with_capacity(features::mint::SETTLED_BATCH_MAX);
        invoices.push(first);
        assert_eq!(invoices.len(), 1);
        assert!(max_settle_index > 0);
        Self { invoices, max_settle_index }
    }

    const fn len(&self) -> usize {
        self.invoices.len()
    }

    const fn max_settle_index(&self) -> u64 {
        self.max_settle_index
    }

    fn push(&mut self, invoice: features::mint::SettledInvoice) {
        assert!(self.invoices.len() < features::mint::SETTLED_BATCH_MAX);
        let settle_index = u64::try_from(*invoice.settle_index)
            .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        assert!(settle_index > self.max_settle_index);
        self.invoices.push(invoice);
        self.max_settle_index = settle_index;
    }

    fn into_non_empty(
        self,
    ) -> database::queries::NonEmptyBatch<
        features::mint::SettledInvoice,
        { features::mint::SETTLED_BATCH_MAX },
    > {
        database::queries::NonEmptyBatch::try_from_vec(self.invoices)
            .unwrap_or_else(|_| unreachable!("SettledBatch holds 1..=SETTLED_BATCH_MAX invoices"))
    }
}

struct Subscribing {
    subscriber: Subscriber,
    database: database_runtime::Database,
    lightning: std::sync::Arc<dyn crate::lightning::Lightning>,
    session: Session,
    gauge: ListeningGauge,
}

struct ListeningGauge(opentelemetry::metrics::Gauge<u64>);

impl ListeningGauge {
    fn new() -> Self {
        let gauge = opentelemetry::global::meter(env!("CARGO_PKG_NAME"))
            .u64_gauge("serialmint.settlement.listening")
            .with_description(
                "1 while the settlement subscriber has a stream of LND's, else 0, from the \
                 leader alone",
            )
            .build();
        gauge.record(0, &[]);
        Self(gauge)
    }

    fn listening(&self) -> Listening {
        self.0.record(1, &[]);
        Listening(self.0.clone())
    }
}

struct Listening(opentelemetry::metrics::Gauge<u64>);

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.record(0, &[]);
    }
}

enum Session {
    Listening {
        stream: crate::lightning::SettledStream,
        sync_pending: Option<time::OffsetDateTime>,
        _listening: Listening,
    },
    Paused {
        until: tokio::time::Instant,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Credit {
    Credited { committed_at: time::OffsetDateTime },
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncRecorded {
    Recorded,
    Failed,
    Stopped,
}

impl Subscribing {
    async fn subscribe(&mut self, stop: &stop::Stop) {
        assert!(matches!(self.session, Session::Paused { .. }));
        let span = tracing::info_span!("mint settlement");
        async {
            let pool = self.database.pool();
            let snapshot = tokio::select! {
                biased;
                () = stop.closed() => return,
                snapshot = database::within(
                    database::Budget::of(1),
                    features::mint::read_cursor(&pool),
                ) => snapshot,
            };
            let snapshot = match snapshot {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "the settlement subscriber couldn't read the cursor, and tries again"
                    );
                    self.pause();
                    return;
                },
            };
            let cursor = snapshot.settle_index;
            let opened = tokio::select! {
                biased;
                () = stop.closed() => return,
                opened = tokio::time::timeout(
                    self.subscriber.open_wait_max,
                    self.lightning.subscribe_settled(cursor),
                ) => opened,
            };
            let error = match opened {
                Ok(Ok(stream)) => {
                    assert_eq!(stream.last_settle_index(), cursor);
                    self.session = Session::Listening {
                        stream,
                        sync_pending: Some(snapshot.read_at),
                        _listening: self.gauge.listening(),
                    };
                    return;
                },
                Ok(Err(error)) => error.to_string(),
                Err(_elapsed) => format!("no stream within {:?}", self.subscriber.open_wait_max),
            };
            tracing::warn!(
                cursor,
                error,
                "the settlement subscriber isn't listening, and tries again"
            );
            self.pause();
        }
        .instrument(span)
        .await;
    }

    async fn record_sync(
        &mut self,
        synced_at: time::OffsetDateTime,
        stop: &stop::Stop,
    ) -> SyncRecorded {
        assert!(matches!(self.session, Session::Listening { .. }));
        let span = tracing::info_span!("mint settlement");
        async {
            let pool = self.database.pool();
            let recorded = tokio::select! {
                biased;
                () = stop.closed() => return SyncRecorded::Stopped,
                recorded = database::within(
                    database::Budget::of(1),
                    features::mint::record_settlement_sync(&pool, synced_at),
                ) => recorded,
            };
            match recorded {
                Ok(recorded_at) => {
                    assert!(recorded_at >= synced_at);
                    SyncRecorded::Recorded
                },
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "the settlement subscriber couldn't record its sync watermark, and tries \
                         again"
                    );
                    SyncRecorded::Failed
                },
            }
        }
        .instrument(span)
        .await
    }

    async fn credit(&mut self, batch: SettledBatch, stop: &stop::Stop) -> Credit {
        let batch_len = batch.len();
        let max_settle_index = batch.max_settle_index();
        assert!(batch_len >= 1);
        assert!(batch_len <= features::mint::SETTLED_BATCH_MAX);
        let span = tracing::info_span!("mint settlement");
        async {
            let pool = self.database.pool();
            let outcome = tokio::select! {
                biased;
                () = stop.closed() => return Credit::Stopped,
                outcome = database::within(
                    database::Budget::of(1),
                    features::mint::paid_batch(&pool, batch.into_non_empty(), None),
                ) => outcome,
            };
            match outcome {
                Ok(outcome) => {
                    let new_cursor = outcome.cursor.get();
                    assert!(new_cursor >= max_settle_index, "lightning cursor moved backwards");
                    assert!(
                        outcome.credited <= batch_len,
                        "credited {} quotes from a batch of {batch_len} invoices",
                        outcome.credited
                    );
                    match outcome.credited {
                        0 => {
                            tracing::debug!(
                                cursor = new_cursor,
                                "advanced lightning cursor with no matching unpaid quotes"
                            );
                        },
                        credited => {
                            tracing::info!(credited, cursor = new_cursor, "settled mint invoices");
                        },
                    }
                    Credit::Credited { committed_at: outcome.committed_at }
                },
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "the settlement subscriber couldn't credit settled invoices, and tries \
                         again"
                    );
                    Credit::Failed
                },
            }
        }
        .instrument(span)
        .await
    }

    fn pause(&mut self) {
        self.session =
            Session::Paused { until: tokio::time::Instant::now() + self.subscriber.retry_after };
    }

    fn listen_again(&mut self, ended: &crate::lightning::StreamEnded) {
        self.pause();
        let span = tracing::info_span!("mint settlement");
        span.in_scope(|| {
            tracing::warn!(error = %ended, "the settlement subscriber listens again");
        });
    }
}

fn pause_ended(until: tokio::time::Instant, now: tokio::time::Instant) -> bool {
    until <= now
}

fn drain(
    stream: &mut crate::lightning::SettledStream,
    batch: &mut SettledBatch,
) -> Option<crate::lightning::StreamEnded> {
    assert!(batch.len() >= 1);
    while batch.len() < features::mint::SETTLED_BATCH_MAX {
        let next = stream.try_next()?;
        match next {
            Ok(invoice) => batch.push(invoice),
            Err(ended) => return Some(ended),
        }
    }
    assert_eq!(batch.len(), features::mint::SETTLED_BATCH_MAX);
    None
}

#[cfg(test)]
mod tests;
