//! Whether the service answers.

/// The answer to a ping.
#[must_use]
pub const fn ping() -> &'static str {
    "pong"
}
