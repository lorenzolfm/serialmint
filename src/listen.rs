pub(crate) const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

const _: () = assert!(!RETRY_AFTER.is_zero());
const _: () = assert!(!WAIT_MAX.is_zero());

pub(crate) struct ListenSession {
    channel: database::listen::Channel,
    state: State,
}

#[expect(
    clippy::large_enum_variant,
    reason = "one for the process, so what a paused one leaves unused is held once, and not boxed"
)]
enum State {
    Listening(database_runtime::listen::Listener),
    Paused { until: tokio::time::Instant },
}

impl ListenSession {
    pub(crate) fn new(channel: database::listen::Channel) -> Self {
        Self { channel, state: State::Paused { until: tokio::time::Instant::now() } }
    }

    pub(crate) async fn ensure_listening(
        &mut self,
        sessions: &database_runtime::Sessions,
        stop: &stop::Stop,
    ) -> bool {
        let State::Paused { until } = self.state else {
            return false;
        };
        if !pause_ended(until, tokio::time::Instant::now()) {
            return false;
        }
        let made = tokio::select! {
            biased;
            () = stop.closed() => return false,
            made = tokio::time::timeout(WAIT_MAX, sessions.listen(self.channel)) => made,
        };
        let error = match made {
            Ok(Ok(listener)) => {
                self.state = State::Listening(listener);
                return true;
            },
            Ok(Err(error)) => error.to_string(),
            Err(_elapsed) => format!("no session within {WAIT_MAX:?}"),
        };
        tracing::warn!(error, "{} isn't listening, and tries again", worker(self.channel));
        self.state = State::Paused { until: tokio::time::Instant::now() + RETRY_AFTER };
        false
    }

    pub(crate) const fn paused_until(&self) -> Option<tokio::time::Instant> {
        match self.state {
            State::Listening(_) => None,
            State::Paused { until } => Some(until),
        }
    }

    pub(crate) const fn listener_mut(&mut self) -> Option<&mut database_runtime::listen::Listener> {
        match &mut self.state {
            State::Listening(listener) => Some(listener),
            State::Paused { .. } => None,
        }
    }

    pub(crate) fn listen_again(&mut self, ended: &database_runtime::listen::Ended) {
        assert!(matches!(self.state, State::Listening(_)), "only a listener ends");
        self.state = State::Paused { until: tokio::time::Instant::now() };
        tracing::warn!(error = %ended, "{} listens again", worker(self.channel));
    }
}

const fn worker(channel: database::listen::Channel) -> &'static str {
    match channel {
        database::listen::Channel::Outbox => "the outbox's worker",
        database::listen::Channel::Watch => "the watches' listener",
    }
}

fn pause_ended(until: tokio::time::Instant, now: tokio::time::Instant) -> bool {
    until <= now
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pause_ends_at_its_instant() {
        let now = tokio::time::Instant::now();
        let later = now + std::time::Duration::from_nanos(1);
        assert!(crate::listen::pause_ended(now, now));
        assert!(crate::listen::pause_ended(now, later));
        assert!(!crate::listen::pause_ended(later, now));
    }

    #[test]
    fn each_channel_logs_under_the_name_of_its_own_worker() {
        let outbox = crate::listen::worker(database::listen::Channel::Outbox);
        let watch = crate::listen::worker(database::listen::Channel::Watch);
        assert_eq!(outbox, "the outbox's worker");
        assert_eq!(watch, "the watches' listener");
    }
}
