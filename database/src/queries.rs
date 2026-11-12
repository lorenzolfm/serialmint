//! The statements, one module for each table, each shaped by what its callers need and named by
//! what it looks up. Each takes a [`crate::ReadConnection`] or a [`crate::WriteConnection`], so it
//! runs inside the caller's transaction.
//!
//! # A query says how many rows it takes
//!
//! Each says how many rows it reads, returns or touches, by the method of [`crate::Run`] that runs
//! it, so a `WHERE` that matches other rows fails where it runs, and a write that does can't
//! commit:
//!
//! - A lookup by a unique key is [`crate::Run::load_at_most_one`], and one of a row that the caller
//!   knows is there, such as one it read earlier in the transaction, [`crate::Run::load_one`].
//! - A read of a known number of rows, such as one for each id a caller holds, is
//!   [`crate::Run::load_exact`], and one with a bound but no known count
//!   [`crate::Run::load_at_most`].
//! - A page is [`crate::Run::load_page`], which orders its rows: its query matches more than the
//!   page holds whenever there is a next one, so it gives back whether there is, and checks no
//!   count.
//! - A write that gives back what it wrote is the `get_*` of its count, such as
//!   [`crate::Run::get_one`] for an insert of one row, and one that doesn't the `execute_*`.
//! - [`crate::Run::execute_any`] checks nothing, for a sweep that has no bound, such as a delete of
//!   what expired. A write that has a bound says so, with [`crate::Run::execute_at_most`]. No
//!   `get_*` reads every row back, so a sweep that wants its rows takes them in batches, with
//!   [`crate::Run::get_at_most`] over a `WHERE id IN (SELECT ... LIMIT n)`.
//!
//! Zero rows where one is taken is an error like any other count, so where none is an outcome, the
//! query says so with an `_at_most_one` and gives an `Option`.
//!
//! # A query is shaped by its caller
//!
//! A query selects what its caller reads, and nothing more. Less crosses the wire and less is
//! decoded, and where the columns it filters on and selects are all in one index, its key or its
//! `INCLUDE`, Postgres can answer from the index alone.
//!
//! So what [`crate::Run`] gives rows of is a struct for that caller, selected with `as_select()`,
//! or given back by a write with `as_returning()`, or one value, such as a count or an id. The
//! struct derives `Queryable` and `Selectable`, with `check_for_backend`, so that each field is
//! checked against its column, and its fields name the columns that the query selects:
//!
//! ```
//! use database::prelude::*;
//!
//! diesel::table! {
//!     notes (id) {
//!         id -> Int4,
//!         body -> Text,
//!         author -> Text,
//!     }
//! }
//!
//! #[derive(Queryable, Selectable)]
//! #[diesel(table_name = notes, check_for_backend(diesel::pg::Pg))]
//! pub struct Body {
//!     pub id: i32,
//!     pub body: String,
//! }
//!
//! async fn body(
//!     connection: &mut database::ReadConnection<'_>,
//!     id: i32,
//! ) -> Result<Body, database::Error> {
//!     notes::table.find(id).select(Body::as_select()).load_one(connection).await
//! }
//!
//! async fn count(
//!     connection: &mut database::ReadConnection<'_>,
//!     author: String,
//! ) -> Result<i64, database::Error> {
//!     notes::table.filter(notes::author.eq(author)).count().load_one(connection).await
//! }
//! ```
//!
//! A tuple of columns doesn't compile, and neither does the default select, which is a tuple of
//! every column. `Queryable` reads a tuple by position, so two columns of one type, swapped in the
//! select or in the struct, would each read into the other's field. `as_select()` makes the select
//! from the fields, so the two can't drift apart. A query that wants two values and no struct, such
//! as `(author, count)` from a `GROUP BY`, has a struct of two fields.
//!
//! The default select, of a statement that names no columns:
//!
//! ```compile_fail,E0277
//! # use database::prelude::*;
//! #
//! # diesel::table! {
//! #     notes (id) {
//! #         id -> Int4,
//! #         body -> Text,
//! #     }
//! # }
//! #
//! # #[derive(Queryable, Selectable)]
//! # #[diesel(table_name = notes, check_for_backend(diesel::pg::Pg))]
//! # pub struct Note {
//! #     pub id: i32,
//! #     pub body: String,
//! # }
//! #
//! async fn note(
//!     connection: &mut database::ReadConnection<'_>,
//!     id: i32,
//! ) -> Result<Note, database::Error> {
//!     notes::table.find(id).load_one(connection).await
//! }
//! ```
//!
//! a tuple select:
//!
//! ```compile_fail,E0277
//! # use database::prelude::*;
//! #
//! # diesel::table! {
//! #     notes (id) {
//! #         id -> Int4,
//! #         body -> Text,
//! #     }
//! # }
//! #
//! # #[derive(Queryable, Selectable)]
//! # #[diesel(table_name = notes, check_for_backend(diesel::pg::Pg))]
//! # pub struct Note {
//! #     pub id: i32,
//! #     pub body: String,
//! # }
//! #
//! async fn notes(
//!     connection: &mut database::ReadConnection<'_>,
//! ) -> Result<Vec<Note>, database::Error> {
//!     notes::table.select((notes::id, notes::body)).load_at_most(connection, 100).await
//! }
//! ```
//!
//! and a tuple `RETURNING`:
//!
//! ```compile_fail,E0277
//! # use database::prelude::*;
//! #
//! # diesel::table! {
//! #     notes (id) {
//! #         id -> Int4,
//! #         body -> Text,
//! #     }
//! # }
//! #
//! # #[derive(Queryable, Selectable)]
//! # #[diesel(table_name = notes, check_for_backend(diesel::pg::Pg))]
//! # pub struct Note {
//! #     pub id: i32,
//! #     pub body: String,
//! # }
//! #
//! async fn create(
//!     connection: &mut database::WriteConnection<'_>,
//!     body: String,
//! ) -> Result<Note, database::Error> {
//!     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
//!     insert.returning((notes::id, notes::body)).get_one(connection).await
//! }
//! ```
//!
//! Each compiles with the struct's `as_select()` or `as_returning()` in place of the tuple, so the
//! error is about the shape and not something else:
//!
//! ```
//! # use database::prelude::*;
//! #
//! # diesel::table! {
//! #     notes (id) {
//! #         id -> Int4,
//! #         body -> Text,
//! #     }
//! # }
//! #
//! # #[derive(Queryable, Selectable)]
//! # #[diesel(table_name = notes, check_for_backend(diesel::pg::Pg))]
//! # pub struct Note {
//! #     pub id: i32,
//! #     pub body: String,
//! # }
//! #
//! async fn note(
//!     connection: &mut database::ReadConnection<'_>,
//!     id: i32,
//! ) -> Result<Note, database::Error> {
//!     notes::table.find(id).select(Note::as_select()).load_one(connection).await
//! }
//!
//! async fn notes(
//!     connection: &mut database::ReadConnection<'_>,
//! ) -> Result<Vec<Note>, database::Error> {
//!     notes::table.select(Note::as_select()).load_at_most(connection, 100).await
//! }
//!
//! async fn create(
//!     connection: &mut database::WriteConnection<'_>,
//!     body: String,
//! ) -> Result<Note, database::Error> {
//!     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
//!     insert.returning(Note::as_returning()).get_one(connection).await
//! }
//! ```
//!
//! A value of a type that `database::Run` doesn't know, such as a domain added since, fails to
//! compile in the same way, until `shape.rs` lists it.
//!
//! # What the bound doesn't check
//!
//! That a struct is the caller's, and no wider. A struct can name every column of its table, and
//! rightly so where each caller shows all of it. The compiler can't tell whether a caller needed
//! all of them, and `dead_code` doesn't fire on a `pub` field that nothing reads. That is for
//! review: a struct that a second caller reads only part of is two structs, one for each.
//!
//! Neither does it see `WHERE` and `ORDER BY`, which can name any column, or what a single value
//! is: `select(notes::body)` is one value, and a caller that only wanted the id still reads it.
//!
//! Nor does it see inside a struct. A field's `select_expression` is one value: a tuple of columns
//! there, into a field that is a tuple, compiles and is read by position, as a tuple select is. Two
//! values are two fields. The flake's `selectExpressionsAreOneValue` check refuses a select
//! expression that opens with a parenthesis, which is how a tuple is written, though not one that a
//! function or a constant gives.
//!
//! Nor inside SQL written out. `diesel::dsl::sql::<Integer>("b, a")` is one value to the compiler,
//! and diesel reads the first column of the row and drops the rest, so it gives `b` and says
//! nothing of `a`. `clippy.toml` refuses `sql` for that, and outside a test a function of SQL is
//! declared with `declare_sql_function`, which gives one value.
//!
//! # A query that only tests use
//!
//! Such a query is behind `#[cfg(feature = "testing")]`, as `database::testing` is, so that the
//! build which ships holds none of it. Not `#[cfg(test)]`, which is set only where this crate's own
//! source is under test: its tests in `tests/` are crates of their own, which build it as another
//! crate's tests do, without `cfg(test)` and with the feature.
//!
//! `dead_code` can't tell, as an item here is `pub`, and its callers are in other crates. The
//! flake's `testOnlyQueries` check can: it fails on a `pub` item here that no library or binary of
//! the workspace uses, and isn't behind the feature, and on one that only such an item uses.

pub mod cron_runs;
pub mod key_checks;
pub mod outbox;
pub mod samples;

/// Whether `text` is lowercase words joined by `-`, of `size_max` bytes at most: one word or more,
/// each of `a` to `z` and `0` to `9`, and a `-` between each two. The rule of a name that code
/// declares, a cron's key and a message's address, each of which its domain holds the table to.
const fn is_words(text: &str, size_max: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if bytes.len() > size_max {
        return false;
    }
    // Whether the byte before is a `-`, or there is none, so a word starts here.
    let mut word_starts = true;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'a'..=b'z' | b'0'..=b'9' => word_starts = false,
            b'-' if !word_starts => word_starts = true,
            _ => return false,
        }
        index += 1;
    }
    // Not after a `-`, which would end the text with no word.
    !word_starts
}

/// `text` as a column of errors takes it, one whose domain is `non_empty_text` of `size_max` bytes
/// at most: each NUL, which Postgres can't store, as U+FFFD, cut at a character to `size_max` bytes
/// at most, and something where it is empty. So a failure's record is never refused for its error.
fn cut(text: &str, size_max: usize) -> String {
    const NO_MESSAGE: &str = "an error with no message";
    assert!(size_max >= NO_MESSAGE.len(), "{size_max}: no room for what an empty error says");
    let text = text.replace('\0', "\u{FFFD}");
    let cut = text.len().min(size_max);
    let mut end = cut;
    // Back to the start of the character that the cut is in, of 4 bytes at most.
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    assert!(cut - end < 4);
    let text = if end == 0 { NO_MESSAGE } else { &text[..end] };
    assert!(text.len() <= size_max);
    assert!(!text.contains('\0'));
    text.to_owned()
}
