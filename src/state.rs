#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) database: database::Database,
    pub(crate) cipher: std::sync::Arc<seal::Cipher>,
    pub(crate) indexes: std::sync::Arc<blind_index::Indexes>,
    pub(crate) sample_watch: scaffold::watch::Hub<scaffold::features::samples::Archival>,
}
