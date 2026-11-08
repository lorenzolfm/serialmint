//! The statements, one module for each table, each shaped by what its callers need and named by
//! what it looks up. Each takes a [`crate::ReadConn`] or a [`crate::WriteConn`], so it runs inside
//! the caller's transaction.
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
//! use db::prelude::*;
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
//! async fn body(conn: &mut db::ReadConn<'_>, id: i32) -> Result<Body, db::Error> {
//!     notes::table.find(id).select(Body::as_select()).get_one(conn).await
//! }
//!
//! async fn count(conn: &mut db::ReadConn<'_>, author: String) -> Result<i64, db::Error> {
//!     notes::table.filter(notes::author.eq(author)).count().get_one(conn).await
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
//! # use db::prelude::*;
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
//! async fn note(conn: &mut db::ReadConn<'_>, id: i32) -> Result<Note, db::Error> {
//!     notes::table.find(id).get_one(conn).await
//! }
//! ```
//!
//! a tuple select:
//!
//! ```compile_fail,E0277
//! # use db::prelude::*;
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
//! async fn notes(conn: &mut db::ReadConn<'_>) -> Result<Vec<Note>, db::Error> {
//!     notes::table.select((notes::id, notes::body)).load(conn).await
//! }
//! ```
//!
//! and a tuple `RETURNING`:
//!
//! ```compile_fail,E0277
//! # use db::prelude::*;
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
//! async fn create(conn: &mut db::WriteConn<'_>, body: String) -> Result<Note, db::Error> {
//!     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
//!     insert.returning((notes::id, notes::body)).get_returned(conn).await
//! }
//! ```
//!
//! Each compiles with the struct's `as_select()` or `as_returning()` in place of the tuple, so the
//! error is about the shape and not something else:
//!
//! ```
//! # use db::prelude::*;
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
//! async fn note(conn: &mut db::ReadConn<'_>, id: i32) -> Result<Note, db::Error> {
//!     notes::table.find(id).select(Note::as_select()).get_one(conn).await
//! }
//!
//! async fn notes(conn: &mut db::ReadConn<'_>) -> Result<Vec<Note>, db::Error> {
//!     notes::table.select(Note::as_select()).load(conn).await
//! }
//!
//! async fn create(conn: &mut db::WriteConn<'_>, body: String) -> Result<Note, db::Error> {
//!     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
//!     insert.returning(Note::as_returning()).get_returned(conn).await
//! }
//! ```
//!
//! A value of a type that `db::Run` doesn't know, such as a domain added since, fails to compile
//! in the same way, until `shape.rs` lists it.
//!
//! # What the bound doesn't check
//!
//! That a struct is the caller's, and no wider. A struct can name every column of its table, as
//! [`samples::Sample`] does, and rightly so where each caller shows all of it. The compiler can't
//! tell whether a caller needed all of them, and `dead_code` doesn't fire on a `pub` field that
//! nothing reads. That is for review: a struct that a second caller reads only part of is two
//! structs, one for each.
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

pub mod samples;
