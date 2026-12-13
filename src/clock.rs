#[must_use]
pub fn unix_seconds() -> u64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "the time /v1/info shows, which takes no transaction, for a wallet to check its \
                  own clock against"
    )]
    let now = std::time::SystemTime::now();
    now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_unix_seconds_are_past_the_time_this_was_written() {
        assert!(crate::clock::unix_seconds() > 1_765_584_000);
    }
}
