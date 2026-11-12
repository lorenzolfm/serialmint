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

// diesel-async's `RunQueryDsl`, on the connection that `database` runs on.

#[expect(clippy::disallowed_methods, reason = "the canary of diesel_async::RunQueryDsl::execute")]
async fn async_execute(
    connection: &mut diesel_async::AsyncPgConnection,
) -> diesel::QueryResult<usize> {
    diesel_async::RunQueryDsl::execute(diesel::delete(canaries::table), connection).await
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel_async::RunQueryDsl::load")]
async fn async_load(
    connection: &mut diesel_async::AsyncPgConnection,
) -> diesel::QueryResult<Vec<i32>> {
    diesel_async::RunQueryDsl::load(
        diesel::QueryDsl::select(canaries::table, canaries::id),
        connection,
    )
    .await
}

#[expect(
    clippy::disallowed_methods,
    reason = "the canary of diesel_async::RunQueryDsl::load_stream"
)]
async fn async_load_stream(
    connection: &mut diesel_async::AsyncPgConnection,
) -> diesel::QueryResult<()> {
    let query = diesel::QueryDsl::select(canaries::table, canaries::id);
    diesel_async::RunQueryDsl::load_stream::<i32>(query, connection).await.map(drop)
}

#[expect(
    clippy::disallowed_methods,
    reason = "the canary of diesel_async::RunQueryDsl::get_result"
)]
async fn async_get_result(
    connection: &mut diesel_async::AsyncPgConnection,
) -> diesel::QueryResult<i32> {
    let query = diesel::QueryDsl::select(canaries::table, canaries::id);
    diesel_async::RunQueryDsl::get_result(query, connection).await
}

#[expect(
    clippy::disallowed_methods,
    reason = "the canary of diesel_async::RunQueryDsl::get_results"
)]
async fn async_get_results(
    connection: &mut diesel_async::AsyncPgConnection,
) -> diesel::QueryResult<Vec<i32>> {
    let query = diesel::QueryDsl::select(canaries::table, canaries::id);
    diesel_async::RunQueryDsl::get_results(query, connection).await
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel_async::RunQueryDsl::first")]
async fn async_first(connection: &mut diesel_async::AsyncPgConnection) -> diesel::QueryResult<i32> {
    let query = diesel::QueryDsl::select(canaries::table, canaries::id);
    diesel_async::RunQueryDsl::first(query, connection).await
}

// diesel's own `RunQueryDsl`, over any connection to Postgres, as `database` builds none of
// diesel's.

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::RunQueryDsl::execute")]
fn execute<C>(connection: &mut C) -> diesel::QueryResult<usize>
where
    C: diesel::Connection<Backend = diesel::pg::Pg>,
{
    diesel::RunQueryDsl::execute(diesel::delete(canaries::table), connection)
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::RunQueryDsl::load")]
fn load<C>(connection: &mut C) -> diesel::QueryResult<Vec<i32>>
where
    C: diesel::connection::LoadConnection<Backend = diesel::pg::Pg>,
{
    diesel::RunQueryDsl::load(diesel::QueryDsl::select(canaries::table, canaries::id), connection)
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::RunQueryDsl::load_iter")]
fn load_iter<C>(connection: &mut C) -> diesel::QueryResult<usize>
where
    C: diesel::connection::LoadConnection<Backend = diesel::pg::Pg>,
{
    let query = diesel::QueryDsl::select(canaries::table, canaries::id);
    diesel::RunQueryDsl::load_iter::<i32, diesel::connection::DefaultLoadingMode>(query, connection)
        .map(Iterator::count)
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::RunQueryDsl::get_result")]
fn get_result<C>(connection: &mut C) -> diesel::QueryResult<i32>
where
    C: diesel::connection::LoadConnection<Backend = diesel::pg::Pg>,
{
    diesel::RunQueryDsl::get_result(
        diesel::QueryDsl::select(canaries::table, canaries::id),
        connection,
    )
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::RunQueryDsl::get_results")]
fn get_results<C>(connection: &mut C) -> diesel::QueryResult<Vec<i32>>
where
    C: diesel::connection::LoadConnection<Backend = diesel::pg::Pg>,
{
    diesel::RunQueryDsl::get_results(
        diesel::QueryDsl::select(canaries::table, canaries::id),
        connection,
    )
}

#[expect(clippy::disallowed_methods, reason = "the canary of diesel::RunQueryDsl::first")]
fn first<C>(connection: &mut C) -> diesel::QueryResult<i32>
where
    C: diesel::connection::LoadConnection<Backend = diesel::pg::Pg>,
{
    diesel::RunQueryDsl::first(diesel::QueryDsl::select(canaries::table, canaries::id), connection)
}

#[expect(clippy::disallowed_methods, reason = "the canary of std::env::var")]
fn env_var() -> Result<String, std::env::VarError> {
    std::env::var("CANARY")
}

#[expect(clippy::disallowed_methods, reason = "the canary of std::env::var_os")]
fn env_var_os() -> Option<std::ffi::OsString> {
    std::env::var_os("CANARY")
}

#[expect(clippy::disallowed_methods, reason = "the canary of std::env::vars")]
fn env_vars() -> std::env::Vars {
    std::env::vars()
}

#[expect(clippy::disallowed_methods, reason = "the canary of std::env::vars_os")]
fn env_vars_os() -> std::env::VarsOs {
    std::env::vars_os()
}

// Not entries of `clippy.toml` but lints of `Cargo.toml`'s, which a lower priority or an `allow`
// beside them would turn off with no word. Every crate of the workspace takes them, this one too.

#[expect(clippy::print_stdout, reason = "the canary of print_stdout")]
fn print_stdout() {
    println!("canary");
}

#[expect(clippy::print_stderr, reason = "the canary of print_stderr")]
fn print_stderr() {
    eprintln!("canary");
}
