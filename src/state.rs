//! What the transports share: what a feature takes, held once, so that a handler of either one
//! takes what its feature needs and neither transport owns it.

use db::Db;

/// Cheap to clone, as each field is, and each server holds a clone.
#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) db: Db,
}
