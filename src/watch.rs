pub use features::watch::{
    Builder, End, EndWithoutIdle, Hub, IDLE_MAX, Opened, Permit, READ_KEYS_MAX, ReadOutcome,
    Refused, STREAMS_PER_HUB_MAX, SUBSCRIBER_STREAMS_PER_HUB_MAX, TOPIC_SIZE_MAX, Topic, Values,
    Version, Versioned, Watch, Watcher, Watches, changed,
};

const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub async fn run(
    watches: features::watch::Watches,
    database: database_runtime::Database,
    sessions: database_runtime::Sessions,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    let session = crate::listen::ListenSession::new(database::listen::Channel::Watch);
    let mut listening = Listening { watches, database, sessions, session };
    let mut read_at = tokio::time::Instant::now();
    loop {
        if stop.is_closed() {
            return Ok(());
        }
        listening.listen(&stop).await;
        if stop.is_closed() {
            return Ok(());
        }
        let mut wake = None;
        if listening.watches.has_changed() {
            if read_at <= tokio::time::Instant::now() {
                let mut ended = None;
                let Listening { watches, database, sessions: _, session } = &mut listening;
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
                                    Ok(payload) => watches.heard(&payload),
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
                    Read::Failed => read_at = tokio::time::Instant::now() + RETRY_AFTER,
                    Read::Stopped => return Ok(()),
                }
                continue;
            }
            wake = Some(read_at);
        }
        if let Some(until) = listening.session.paused_until() {
            wake = Some(wake.map_or(until, |wake: tokio::time::Instant| wake.min(until)));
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
                listening.watches.heard(&payload);
                listening
                    .session
                    .listener_mut()
                    .and_then(|listener| drain(listener, &listening.watches).err())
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
    async fn listen(&mut self, stop: &stop::Stop) {
        if self.session.ensure_listening(&self.sessions, stop).await {
            self.watches.mark_all();
        }
    }
}

fn drain(
    listener: &mut database_runtime::listen::Listener,
    watches: &features::watch::Watches,
) -> Result<(), database_runtime::listen::Ended> {
    for _ in 0..database_runtime::listen::DRAIN_MAX {
        let Some(next) = listener.try_next() else {
            return Ok(());
        };
        watches.heard(&next?);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
