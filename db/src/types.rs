//! The values that a column limits, each a type that holds its rule, so that nothing else compiles
//! against the column.
//!
//! A rule is a Postgres domain, and the column's type is that domain, in the schema as in the
//! database. `diesel.toml` prints every domain as a SQL type of its own, in `schema::sql_types`.
//! So `samples::non_empty_text` is a `sql_types::NonEmptyText` column, which takes a
//! [`NonEmptyText`] and no `&str`, where a `TEXT` column would take any text at all. The rule is
//! written twice, once here for the compiler and once in the domain for the database, and a test
//! holds the two together.
//!
//! Each type has the name that diesel prints for its domain:
//!
//! - [`NonEmptyText`], `non_empty_text`: at least one character, and no NUL.
//! - [`NonEmptyBytea`], `non_empty_bytea`: at least one byte, of any value.
//! - [`SealedBytea`], `sealed_sensitive` and `sealed_regular`, each a `sealed_bytea` of one class:
//!   what a `seal::Ciphertext` of that class holds, more than 30 bytes, and its class's id first.
//!   One type for each class's domain, named for the `sealed_bytea` under both, with the class as
//!   its parameter.
//! - [`Bidx`], `bidx`: what a `bidx::Tag` holds, exactly 32 bytes.
//! - [`PosSmallint`], [`PosInt`] and [`PosBigint`], `pos_smallint`, `pos_int` and `pos_bigint`:
//!   above zero.
//! - [`NonNegSmallint`], [`NonNegInt`] and [`NonNegBigint`], `non_neg_smallint`, `non_neg_int` and
//!   `non_neg_bigint`: zero or above.
//! - [`Tautology`], `tautology`: `true`, and nothing else.
//! - [`Uuidv7`], `uuidv7`: a uuid of version 7.
//!
//! Two domains are one table's, and their types are beside its queries, where the scheduler that
//! makes them takes them from: `cron_key`, `queries::cron_runs::Key`, and `cron_error`,
//! `queries::cron_runs::CronError`. Each is written only, so has no `FromSql`, and the tests of
//! each against its domain are in `tests/cron_runs.rs`. So are two of the outbox's, as the worker
//! takes them: `outbox_address`, `queries::outbox::Address`, and `outbox_error`,
//! `queries::outbox::OutboxError`, whose tests are in `tests/outbox.rs`.
//!
//! An id is no domain, and no rule takes it from a value: [`SampleId`] is only ever read from a
//! row, so holding one says that a sample was stored with it. `ids.rs` says how.
//!
//! `samples` has a column of each, and the typed value of each compiles against its column:
//!
//! ```
//! use db::{prelude::*, schema::samples, types::*};
//!
//! let v7 = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
//! // A class's id, then as many bytes as the fewest that hold a value sealed.
//! let sealed = |id: u8| [vec![0, id], vec![0; 29]].concat();
//! let _ = (
//!     samples::non_empty_text.eq(NonEmptyText::try_from("a".to_owned()).unwrap()),
//!     samples::non_empty_bytea.eq(NonEmptyBytea::try_from(vec![0]).unwrap()),
//!     samples::secret.eq(SealedBytea::<seal::Sensitive>::try_from(sealed(1)).unwrap()),
//!     samples::note.eq(SealedBytea::<seal::Regular>::try_from(sealed(2)).unwrap()),
//!     samples::secret_bidx.eq(Bidx::try_from(vec![0; 32]).unwrap()),
//!     samples::pos_smallint.eq(PosSmallint::try_from(1).unwrap()),
//!     samples::pos_int.eq(PosInt::try_from(1).unwrap()),
//!     samples::pos_bigint.eq(PosBigint::try_from(1).unwrap()),
//!     samples::non_neg_smallint.eq(NonNegSmallint::try_from(0).unwrap()),
//!     samples::non_neg_int.eq(NonNegInt::try_from(0).unwrap()),
//!     samples::non_neg_bigint.eq(NonNegBigint::try_from(0).unwrap()),
//!     samples::tautology.eq(Tautology),
//!     samples::uuidv7.eq(Uuidv7::try_from(v7).unwrap()),
//! );
//! ```
//!
//! so the `compile_fail` example on each type is about the raw value, and not something else.
//!
//! To add another domain:
//!
//! 1. A migration with `CREATE DOMAIN`, its `CHECK` under a name of its own, and a column of it.
//!    The column says `NOT NULL`, as a domain lets NULL through, and that is also what makes diesel
//!    print it as not nullable. No `DEFAULT`, on the domain or the column, as the migrations check
//!    refuses one.
//! 2. `dev schema`, which prints the domain into `schema::sql_types`, and the column as of that
//!    type. None of it is written by hand.
//! 3. A type here, under the name that diesel printed, with a private field, `AsExpression` and
//!    `FromSqlRow` for that SQL type, and `TryFrom` the base type's Rust value as the only way in.
//!    It refuses what the domain refuses, and what Postgres can't store, which would otherwise come
//!    back as an internal error and not as a refusal. An error type of its own, so that a caller
//!    matches on its cases and no other's. A type of one value, as [`Tautology`], has no field to
//!    hide.
//! 4. `ToSql` writes the value as the base type. `FromSql` reads the base type and parses it again
//!    through `TryFrom`, as a row can outlive the code that wrote it.
//! 5. The tests, as in `tests/domains.rs`: a proptest that `TryFrom` takes a value exactly when
//!    `SELECT $1::base::domain` does, that value's case in the test that a row breaking each rule
//!    fails on read, the domain's refusals in the list of SQL that the schema refuses, and a
//!    `compile_fail` doctest each for the raw value against the column and for the private field.
//! 6. The transport parses the wire's value before anything else, and its `Err` is the client's
//!    error, naming the field. For gRPC, that is an impl of `FromWire` in `src/grpc/parse.rs`, and
//!    `parse!(field)?` in the handler, for the field and for an `Option` of it alike. Where the
//!    wire has no type for the base, as protobuf has no 16-bit integer and no uuid, the impl first
//!    makes the base type's value, and refuses what doesn't fit it, then `TryFrom` makes the
//!    domain's.

mod bytea;
mod ids;
mod integer;
mod tautology;
mod text;
mod uuidv7;

pub use self::{
    bytea::{Bidx, BidxError, NonEmptyBytea, NonEmptyByteaError, SealedBytea, SealedByteaError},
    ids::SampleId,
    integer::{
        Negative, NonNegBigint, NonNegInt, NonNegSmallint, NotPositive, PosBigint, PosInt,
        PosSmallint,
    },
    tautology::{NotTrue, Tautology},
    text::{NonEmptyText, NonEmptyTextError},
    uuidv7::{NotUuidv7, Uuidv7},
};
