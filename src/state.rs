//! What the transports share: what a feature takes, held once, so that a handler of either one
//! takes what its feature needs and neither transport owns it.

use std::sync::Arc;

use blind_index::Indexes;
use database::Database;
use seal::Cipher;

/// Cheap to clone, as each field is, and each server holds a clone.
#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) database: Database,
    /// One for the process, as it holds every key.
    pub(crate) cipher: Arc<Cipher>,
    /// One for the process, as it holds the key of every index.
    pub(crate) indexes: Arc<Indexes>,
}
