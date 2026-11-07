// The tables that one query may name together. `diesel.toml` turns off diesel's default, that any
// table can join any other, so that a join someone didn't mean to allow fails to compile.
//
// There are no tables yet. A join gets lines like these:
//
// use crate::schema::{authors, notes};
//
// diesel::allow_tables_to_appear_in_same_query!(authors, notes);
