pub use features::watch::{
    Builder, End, EndWithoutIdle, Hub, IDLE_MAX, Opened, Permit, READ_KEYS_MAX, ReadOutcome,
    Refused, STREAMS_PER_HUB_MAX, SUBSCRIBER_STREAMS_PER_HUB_MAX, TOPIC_SIZE_MAX, Topic, Values,
    Version, Versioned, Watch, Watcher, Watches, changed,
};

const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub async fn run(
    watches: features::watch::Watches,
    controls: features::operational_controls::ControlsCache,
    database: database_runtime::Database,
    sessions: database_runtime::Sessions,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    run_with_intervals(
        watches,
        controls,
        database,
        sessions,
        stop,
        features::operational_controls::REFRESH_INTERVAL,
        RETRY_AFTER,
    )
    .await
}

async fn run_with_intervals(
    watches: features::watch::Watches,
    controls: features::operational_controls::ControlsCache,
    database: database_runtime::Database,
    sessions: database_runtime::Sessions,
    stop: stop::Stop,
    controls_refresh_interval: std::time::Duration,
    retry_after: std::time::Duration,
) -> Result<(), stop::Error> {
    let session = crate::listen::ListenSession::new(database::listen::Channel::Watch);
    let mut listening = Listening { watches, controls, database, sessions, session };
    let mut read_at = tokio::time::Instant::now();
    let mut controls_dirty = false;
    let mut controls_read_at = tokio::time::Instant::now();
    let mut controls_refresh_at = tokio::time::Instant::now();
    loop {
        if stop.is_closed() {
            return Ok(());
        }
        if listening.listen(&stop).await {
            controls_dirty = true;
        }
        if stop.is_closed() {
            return Ok(());
        }
        let mut wake: Option<tokio::time::Instant> = None;
        let now = tokio::time::Instant::now();
        if controls_dirty || now >= controls_refresh_at {
            if controls_read_at <= now {
                let mut ended = None;
                let mut notified = false;
                let Listening { watches, controls, database, sessions: _, session } =
                    &mut listening;
                let pool = database.pool();
                let read = {
                    let read = tracing::Instrument::instrument(
                        async {
                            match database::within(
                                database::Budget::of(1),
                                features::operational_controls::refresh(&pool, controls),
                            )
                            .await
                            {
                                Ok(()) => Read::Succeeded,
                                Err(error) => {
                                    tracing::warn!(%error, "operational controls refresh failed");
                                    Read::Failed
                                },
                            }
                        },
                        tracing::info_span!("operational controls"),
                    );
                    let hearing = async {
                        if let Some(listener) = session.listener_mut() {
                            ended = Some(loop {
                                match listener.next().await {
                                    Ok(payload) => {
                                        if heard_payload(watches, &payload) {
                                            notified = true;
                                        }
                                    },
                                    Err(ended) => break ended,
                                }
                            });
                        }
                        std::future::pending::<std::convert::Infallible>().await
                    };
                    tokio::select! {
                        biased;
                        () = stop.closed() => Read::Stopped,
                        read = read => read,
                        never = hearing => match never {},
                    }
                };
                if let Some(ended) = ended {
                    listening.session.listen_again(&ended);
                }
                match read {
                    Read::Succeeded => {
                        controls_dirty = notified;
                        controls_refresh_at =
                            tokio::time::Instant::now() + controls_refresh_interval;
                    },
                    Read::Failed => {
                        controls_dirty = true;
                        controls_read_at = tokio::time::Instant::now() + retry_after;
                    },
                    Read::Stopped => return Ok(()),
                }
                continue;
            }
            wake = Some(controls_read_at);
        }
        if listening.watches.has_changed() {
            if read_at <= tokio::time::Instant::now() {
                let mut ended = None;
                let Listening { watches, controls: _, database, sessions: _, session } =
                    &mut listening;
                let pool = database.pool();
                let read = {
                    let read = async {
                        match watches.read_changed(&pool).await {
                            features::watch::ReadOutcome::Succeeded => Read::Succeeded,
                            features::watch::ReadOutcome::Failed => Read::Failed,
                        }
                    };
                    let hearing = async {
                        if let Some(listener) = session.listener_mut() {
                            ended = Some(loop {
                                match listener.next().await {
                                    Ok(payload) => {
                                        if heard_payload(watches, &payload) {
                                            controls_dirty = true;
                                        }
                                    },
                                    Err(ended) => break ended,
                                }
                            });
                        }
                        std::future::pending::<std::convert::Infallible>().await
                    };
                    tokio::select! {
                        biased;
                        () = stop.closed() => Read::Stopped,
                        read = read => read,
                        never = hearing => match never {},
                    }
                };
                if let Some(ended) = ended {
                    listening.session.listen_again(&ended);
                }
                match read {
                    Read::Succeeded => {},
                    Read::Failed => read_at = tokio::time::Instant::now() + retry_after,
                    Read::Stopped => return Ok(()),
                }
                continue;
            }
            wake = Some(wake.map_or(read_at, |wake| wake.min(read_at)));
        }
        wake = Some(wake.map_or(controls_refresh_at, |wake| wake.min(controls_refresh_at)));
        if let Some(until) = listening.session.paused_until() {
            wake = Some(wake.map_or(until, |wake| wake.min(until)));
        }
        let next = async {
            match listening.session.listener_mut() {
                Some(listener) => listener.next().await,
                None => std::future::pending().await,
            }
        };
        let woken = async {
            match wake {
                Some(wake) => tokio::time::sleep_until(wake).await,
                None => std::future::pending().await,
            }
        };
        let next = tokio::select! {
            biased;
            () = stop.closed() => return Ok(()),
            next = next => next,
            () = woken => continue,
        };
        let ended = match next {
            Ok(payload) => {
                if heard_payload(&listening.watches, &payload) {
                    controls_dirty = true;
                }
                listening.session.listener_mut().and_then(|listener| {
                    drain(listener, &listening.watches, &mut controls_dirty).err()
                })
            },
            Err(ended) => Some(ended),
        };
        if let Some(ended) = ended {
            listening.session.listen_again(&ended);
        }
    }
}

struct Listening {
    watches: features::watch::Watches,
    controls: features::operational_controls::ControlsCache,
    database: database_runtime::Database,
    sessions: database_runtime::Sessions,
    session: crate::listen::ListenSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    Succeeded,
    Failed,
    Stopped,
}

impl Listening {
    async fn listen(&mut self, stop: &stop::Stop) -> bool {
        if self.session.ensure_listening(&self.sessions, stop).await {
            self.watches.mark_all();
            true
        } else {
            false
        }
    }
}

fn heard_payload(watches: &features::watch::Watches, payload: &str) -> bool {
    if payload == features::operational_controls::NOTIFY_PAYLOAD {
        true
    } else {
        watches.heard(payload);
        false
    }
}

fn drain(
    listener: &mut database_runtime::listen::Listener,
    watches: &features::watch::Watches,
    controls_dirty: &mut bool,
) -> Result<(), database_runtime::listen::Ended> {
    for _ in 0..database_runtime::listen::DRAIN_MAX {
        let Some(next) = listener.try_next() else {
            return Ok(());
        };
        if heard_payload(watches, &next?) {
            *controls_dirty = true;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
