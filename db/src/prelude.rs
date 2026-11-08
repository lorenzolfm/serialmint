//! What a query needs, glob imported: diesel's DSL, and [`Run`] in place of its `RunQueryDsl`.
//!
//! diesel's own prelude, less what runs a statement or opens a connection: `RunQueryDsl`,
//! `SaveChangesDsl`, `ExecuteCopyFromDsl` and `Connection`. Less the results of those too:
//! `QueryResult` and `OptionalExtension` are for diesel's errors, where a statement here gives a
//! [`crate::Error`]. Less `table!` and the macros like it, which the schema names by their path,
//! but with `declare_sql_function`, as a query declares a function of SQL with it. Less what writes
//! the columns of a struct's fields, as a write here names each column it sets: `Insertable` and
//! `AsChangeset`, which `clippy.toml` refuses however they are named. Less `HasQuery` too, which
//! makes the whole query from a struct, table and all. With `Selectable` and `SelectableHelper`, as
//! what a statement gives rows of is a struct selected with `as_select()` or `as_returning()`, or
//! one value, as [`crate::queries`] says.

pub use diesel::{
    expression::IntoSql as _,
    expression_methods::*,
    prelude::{
        AppearsOnTable, Associations, BelongingToDsl, BoxableExpression, Column, CombineDsl,
        DecoratableTarget, Expression, GroupedBy, Identifiable, IntoSql, JoinOnDsl, JoinTo,
        QueryDsl, QuerySource, Queryable, QueryableByName, Selectable, SelectableExpression,
        SelectableHelper, Table, declare_sql_function,
    },
    query_source::SizeRestrictedColumn as _,
};

pub use crate::{Optional, Run};
