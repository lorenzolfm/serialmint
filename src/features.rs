//! The domain logic, which knows no transport.
//!
//! Features live in the lib, and `grpc` and `proto` in the bin, so a feature can't name them:
//!
//! ```compile_fail,E0432
//! use scaffold::grpc;
//! ```

pub mod ping;
pub mod samples;
