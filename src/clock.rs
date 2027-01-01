#[must_use]
pub fn now_utc() -> time::OffsetDateTime {
    #[expect(
        clippy::disallowed_methods,
        reason = "wall-clock time outside a database transaction, for computing an LND invoice \
                  expiry against a quote's expires_at right before AddInvoice"
    )]
    time::OffsetDateTime::now_utc()
}

#[must_use]
pub fn unix_seconds() -> u64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "wall-clock time outside a transaction for /v1/info and the invoice expiry \
                  check immediately before SendToRouteV2"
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
