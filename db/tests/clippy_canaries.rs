//! Each entry in `clippy.toml`, broken once under an `#[expect]` of its own. An entry that clippy
//! can't resolve turns its lint off: it only warns of one that names nothing or an item of another
//! kind, and says nothing of one whose crate it hasn't loaded. Here that entry's `#[expect]` goes
//! unfulfilled, which `-D warnings` makes an error, whatever clippy said or didn't. One `#[expect]`
//! for each entry, as one over two would be fulfilled by either.
//!
//! A crate of its own, as clippy reports `diesel::AsChangeset` of the `#[allow]` that the derive
//! writes into its impl, and at the root of the crate, which is the only place an `#[expect]` of
//! that reaches. Here the root holds the canaries alone, so that `#[expect]` hides no real use.
//!
//! `cfg(clippy)` is on under clippy alone, so this is linted, and built as a test with none in it.

#![cfg(clippy)]
#![expect(dead_code, reason = "linted, never called")]
#![expect(clippy::disallowed_macros, reason = "the canary of diesel::AsChangeset")]

diesel::table! {
    canaries (id) {
        id -> Int4,
        body -> Text,
    }
}

#[expect(clippy::disallowed_types, reason = "the canary of diesel::dsl::now")]
const fn now() -> diesel::dsl::now {
    diesel::dsl::now
}

#[expect(clippy::disallowed_types, reason = "the canary of diesel::dsl::today")]
const fn today() -> diesel::dsl::today {
    diesel::dsl::today
}

#[expect(clippy::disallowed_macros, reason = "the canary of diesel::Insertable")]
#[derive(diesel::Insertable)]
#[diesel(table_name = canaries)]
struct New {
    body: String,
}

// Its `#[expect]` is at the root, as the crate's doc says.
#[derive(diesel::AsChangeset)]
#[diesel(table_name = canaries)]
struct Changes {
    body: String,
}

#[expect(clippy::disallowed_macros, reason = "the canary of diesel::HasQuery")]
#[derive(diesel::HasQuery)]
#[diesel(table_name = canaries)]
struct Row {
    id: i32,
    body: String,
}

#[expect(clippy::disallowed_methods, reason = "the canary of time::OffsetDateTime::now_utc")]
fn offset_date_time_now_utc() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc()
}

#[expect(clippy::disallowed_methods, reason = "the canary of time::UtcDateTime::now")]
fn utc_date_time_now() -> time::UtcDateTime {
    time::UtcDateTime::now()
}

#[expect(clippy::disallowed_methods, reason = "the canary of time::Timestamp::now")]
fn timestamp_now() -> time::Timestamp {
    time::Timestamp::now()
}

#[expect(clippy::disallowed_methods, reason = "the canary of std::time::SystemTime::now")]
fn system_time_now() -> std::time::SystemTime {
    std::time::SystemTime::now()
}

#[expect(clippy::disallowed_methods, reason = "the canary of std::time::SystemTime::elapsed")]
fn system_time_elapsed(
    time: std::time::SystemTime,
) -> Result<std::time::Duration, std::time::SystemTimeError> {
    time.elapsed()
}

#[expect(clippy::disallowed_methods, reason = "the canary of uuid::Uuid::now_v7")]
fn uuid_now_v7() -> uuid::Uuid {
    uuid::Uuid::now_v7()
}

#[expect(clippy::disallowed_methods, reason = "the canary of uuid::Timestamp::now")]
fn uuid_timestamp_now() -> uuid::Timestamp {
    uuid::Timestamp::now(uuid::NoContext)
}

// `time::OffsetDateTime::now_local` has none: it is behind `time`'s `local-offset`, which no crate
// turns on, so there is nothing here to call. `clippy.toml` says how to check its entry by hand.

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::dsl::sql")]
fn sql() -> diesel::expression::SqlLiteral<diesel::sql_types::Integer> {
    diesel::dsl::sql("1")
}
