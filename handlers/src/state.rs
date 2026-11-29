#[derive(Clone)]
pub struct AppState {
    pub database: database::Pool,
    pub cipher: std::sync::Arc<seal::Cipher>,
    pub indexes: std::sync::Arc<blind_index::Indexes>,
    pub mint_keys: std::sync::Arc<features::keysets::MintKeys>,
    pub mint_version: &'static str,
    pub sample_watch: features::watch::Hub<features::samples::Archival>,
    pub mint_quote_watch: features::watch::Hub<features::mint::MintQuoteWatch>,
    pub melt_quote_watch: features::watch::Hub<features::melt::MeltQuoteWatch>,
    pub proof_state_watch: features::watch::Hub<features::swap::ProofStateWatch>,
}
