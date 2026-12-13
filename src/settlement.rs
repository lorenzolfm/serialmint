use tracing::Instrument as _;

pub const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub const RETRY_AFTER_MIN: std::time::Duration = std::time::Duration::from_millis(1);

pub const RETRY_AFTER_MAX: std::time::Duration = std::time::Duration::from_mins(5);

pub const OPEN_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

pub const OPEN_WAIT_MIN: std::time::Duration = std::time::Duration::from_millis(1);

const _: () = assert!(!RETRY_AFTER.is_zero());
const _: () = assert!(RETRY_AFTER_MIN.as_nanos() <= RETRY_AFTER.as_nanos());
const _: () = assert!(RETRY_AFTER.as_nanos() <= RETRY_AFTER_MAX.as_nanos());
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
    let mut subscribing = Subscribing { subscriber, database, lightning, session };
    loop {
        if stop.is_closed() {
            return Ok(());
        }
        subscribing.subscribe(&stop).await;
        if stop.is_closed() {
            return Ok(());
        }
        let wake = match subscribing.session {
            Session::Paused { until } => Some(until),
            Session::Listening(_) => None,
        };
        let next = async {
            match &mut subscribing.session {
                Session::Listening(stream) => stream.next().await,
                Session::Paused { .. } => std::future::pending().await,
            }
        };
        let woken = async {
            match wake {
                Some(until) => tokio::time::sleep_until(until).await,
                None => std::future::pending().await,
            }
        };
        let first = tokio::select! {
            biased;
            () = stop.closed() => return Ok(()),
            first = next => first,
            () = woken => continue,
        };
        let invoice = match first {
            Ok(invoice) => invoice,
            Err(ended) => {
                subscribing.listen_again(&ended);
                continue;
            },
        };
        let mut batch = Vec::with_capacity(features::mint::SETTLED_BATCH_MAX);
        batch.push(invoice);
        let ended = match &mut subscribing.session {
            Session::Listening(stream) => drain(stream, &mut batch),
            Session::Paused { .. } => None,
        };
        assert_ne!(batch.len(), 0);
        assert!(batch.len() <= features::mint::SETTLED_BATCH_MAX);
        assert!(batch.windows(2).all(|pair| *pair[0].settle_index < *pair[1].settle_index));
        if let Some(
            ended @ crate::lightning::StreamEnded::Error(
                crate::lightning::LightningError::InvalidResponse(_),
            ),
        ) = ended
        {
            subscribing.listen_again(&ended);
            continue;
        }
        match subscribing.credit(batch, &stop).await {
            Credit::Credited => {
                if let Some(ended) = ended {
                    subscribing.listen_again(&ended);
                }
            },
            Credit::Failed => subscribing.pause(),
            Credit::Stopped => return Ok(()),
        }
    }
}

struct Subscribing {
    subscriber: Subscriber,
    database: database_runtime::Database,
    lightning: std::sync::Arc<dyn crate::lightning::Lightning>,
    session: Session,
}

enum Session {
    Listening(crate::lightning::SettledStream),
    Paused { until: tokio::time::Instant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Credit {
    Credited,
    Failed,
    Stopped,
}

impl Subscribing {
    async fn subscribe(&mut self, stop: &stop::Stop) {
        let Session::Paused { until } = self.session else {
            return;
        };
        if !pause_ended(until, tokio::time::Instant::now()) {
            return;
        }
        let span = tracing::info_span!("mint settlement");
        async {
            let pool = self.database.pool();
            let cursor = tokio::select! {
                biased;
                () = stop.closed() => return,
                cursor = database::within(
                    database::Budget::of(1),
                    features::mint::read_cursor(&pool),
                ) => cursor,
            };
            let cursor = match cursor {
                Ok(cursor) => cursor,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "the settlement subscriber couldn't read the cursor, and tries again"
                    );
                    self.pause();
                    return;
                },
            };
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
                    self.session = Session::Listening(stream);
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

    async fn credit(
        &self,
        batch: Vec<features::mint::SettledInvoice>,
        stop: &stop::Stop,
    ) -> Credit {
        let max_settle_index = batch.last().map_or_else(
            || unreachable!("credit batch is non-empty"),
            |invoice| {
                u64::try_from(*invoice.settle_index)
                    .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"))
            },
        );
        let span = tracing::info_span!("mint settlement");
        async {
            let pool = self.database.pool();
            let outcome = tokio::select! {
                biased;
                () = stop.closed() => return Credit::Stopped,
                outcome = database::within(
                    database::Budget::of(1),
                    features::mint::paid(&pool, batch),
                ) => outcome,
            };
            match outcome {
                Ok(outcome) => {
                    if let Some(new_cursor) = outcome.cursor {
                        assert!(new_cursor >= max_settle_index, "lightning cursor moved backwards");
                    }
                    match outcome.credited {
                        0 => {
                            tracing::debug!(
                                cursor = ?outcome.cursor,
                                "advanced lightning cursor with no matching unpaid quotes"
                            );
                        },
                        credited => {
                            tracing::info!(
                                credited,
                                cursor = ?outcome.cursor,
                                "settled mint invoices"
                            );
                        },
                    }
                    Credit::Credited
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
    batch: &mut Vec<features::mint::SettledInvoice>,
) -> Option<crate::lightning::StreamEnded> {
    while batch.len() < features::mint::SETTLED_BATCH_MAX {
        let next = stream.try_next()?;
        match next {
            Ok(invoice) => batch.push(invoice),
            Err(ended) => return Some(ended),
        }
    }
    None
}

#[cfg(test)]
mod tests;
