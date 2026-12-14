pub(crate) const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) struct ListenSession {
    channel: database::listen::Channel,
    worker: &'static str,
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
    pub(crate) fn new(channel: database::listen::Channel, worker: &'static str) -> Self {
        Self { channel, worker, state: State::Paused { until: tokio::time::Instant::now() } }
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
        tracing::warn!(error, "{} isn't listening, and tries again", self.worker);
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
        self.state = State::Paused { until: tokio::time::Instant::now() };
        tracing::warn!(error = %ended, "{} listens again", self.worker);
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
}
