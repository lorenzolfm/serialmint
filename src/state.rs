use std::sync::Arc;

use blind_index::Indexes;
use database::Database;
use scaffold::{features::samples::Archival, watch::Hub};
use seal::Cipher;

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) database: Database,
    pub(crate) cipher: Arc<Cipher>,
    pub(crate) indexes: Arc<Indexes>,
    pub(crate) sample_watch: Hub<Archival>,
}
