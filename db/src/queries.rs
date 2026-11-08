//! The statements, one module for each table, each shaped by what its callers need and named by
//! what it looks up. Each takes a [`crate::ReadConn`] or a [`crate::WriteConn`], so it runs inside
//! the caller's transaction.

pub mod samples;
