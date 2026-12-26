pub(crate) const REQUESTS_MAX: usize = 60;

pub(crate) const WINDOW: std::time::Duration = std::time::Duration::from_mins(1);

const TOKENS_MAX: usize = 1024;

const _: () = {
    assert!(REQUESTS_MAX > 0);
    assert!(TOKENS_MAX > 0);
};

pub(crate) struct Rates<Token>(
    std::sync::Mutex<
        std::collections::BTreeMap<Token, std::collections::VecDeque<tokio::time::Instant>>,
    >,
);

impl<Token> Default for Rates<Token> {
    fn default() -> Self {
        Self(std::sync::Mutex::default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RetryAfter {
    pub(crate) seconds: u64,
}

fn retry_after(oldest: tokio::time::Instant, now: tokio::time::Instant) -> RetryAfter {
    let left = (oldest + WINDOW).saturating_duration_since(now);
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    assert!(seconds <= WINDOW.as_secs(), "{seconds}: a window's oldest request leaves in one");
    RetryAfter { seconds: seconds.max(1) }
}

fn leave_out_the_old(
    asked: &mut std::collections::VecDeque<tokio::time::Instant>,
    now: tokio::time::Instant,
) {
    asked.retain(|at| now.saturating_duration_since(*at) < WINDOW);
}

impl<Token: Copy + Ord> Rates<Token> {
    pub(crate) fn ask(&self, token: Token) -> Result<(), RetryAfter> {
        let now = tokio::time::Instant::now();
        let mut tokens = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if tokens.len() >= TOKENS_MAX && !tokens.contains_key(&token) {
            tokens.retain(|_, asked| {
                leave_out_the_old(asked, now);
                !asked.is_empty()
            });
            if tokens.len() >= TOKENS_MAX {
                let first = tokens.values().filter_map(|asked| asked.back()).min();
                return Err(retry_after(first.copied().unwrap_or(now), now));
            }
        }
        let asked = tokens.entry(token).or_default();
        leave_out_the_old(asked, now);
        if asked.len() >= REQUESTS_MAX
            && let Some(oldest) = asked.front()
        {
            return Err(retry_after(*oldest, now));
        }
        asked.push_back(now);
        assert!(asked.len() <= REQUESTS_MAX, "{}: a window's requests", asked.len());
        assert!(tokens.len() <= TOKENS_MAX, "{}: tokens held", tokens.len());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    const SECOND: std::time::Duration = std::time::Duration::from_secs(1);

    #[tokio::test(start_paused = true)]
    async fn a_token_asks_60_times_in_any_minute() {
        let rates = crate::mcp::rate::Rates::default();
        for _ in 0..30 {
            assert_eq!(rates.ask(1), Ok(()));
        }
        tokio::time::advance(20 * SECOND).await;
        for _ in 0..30 {
            assert_eq!(rates.ask(1), Ok(()));
        }
        assert_eq!(rates.ask(1), Err(crate::mcp::rate::RetryAfter { seconds: 40 }));
        assert_eq!(rates.ask(2), Ok(()));
        tokio::time::advance(std::time::Duration::from_millis(38_500)).await;
        assert_eq!(rates.ask(1), Err(crate::mcp::rate::RetryAfter { seconds: 2 }));
        tokio::time::advance(std::time::Duration::from_millis(1_499)).await;
        assert_eq!(rates.ask(1), Err(crate::mcp::rate::RetryAfter { seconds: 1 }));
        tokio::time::advance(std::time::Duration::from_millis(1)).await;
        for _ in 0..30 {
            assert_eq!(rates.ask(1), Ok(()));
        }
        assert_eq!(rates.ask(1), Err(crate::mcp::rate::RetryAfter { seconds: 20 }));
    }

    #[tokio::test(start_paused = true)]
    async fn no_more_than_1024_tokens_are_held_and_one_quiet_for_a_minute_is_let_go() {
        let rates = crate::mcp::rate::Rates::default();
        assert_eq!(rates.ask(0), Ok(()));
        tokio::time::advance(10 * SECOND).await;
        for token in 1..crate::mcp::rate::TOKENS_MAX {
            assert_eq!(rates.ask(token), Ok(()));
        }
        let another = crate::mcp::rate::TOKENS_MAX;
        assert_eq!(rates.ask(another), Err(crate::mcp::rate::RetryAfter { seconds: 50 }));
        assert_eq!(rates.ask(1), Ok(()));
        tokio::time::advance(50 * SECOND).await;
        assert_eq!(rates.ask(another), Ok(()));
        assert_eq!(rates.ask(0), Err(crate::mcp::rate::RetryAfter { seconds: 10 }));
        assert_eq!(rates.0.lock().unwrap().len(), crate::mcp::rate::TOKENS_MAX);
        tokio::time::advance(10 * SECOND).await;
        assert_eq!(rates.ask(0), Ok(()));
        assert_eq!(rates.0.lock().unwrap().len(), 2);
    }
}
