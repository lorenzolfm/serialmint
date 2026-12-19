pub mod clock;
pub mod cron;
pub mod crons;
pub mod lightning;
pub mod lightning_calls;
pub mod messages;
pub mod outbox;
pub mod quotes;
pub mod settlement;
pub mod watch;

#[cfg(doctest)]
mod doctests;
mod listen;
mod panics;

#[cfg(test)]
mod tests {
    #[test]
    fn the_service_name_matches_the_package_name() {
        assert_eq!(features::SERVICE_NAME, env!("CARGO_PKG_NAME"));
    }
}
