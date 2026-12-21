#[derive(Clone)]
pub struct AppState {
    pub database: database::Pool,
    pub cipher: std::sync::Arc<seal::Cipher>,
    pub indexes: std::sync::Arc<blind_index::Indexes>,
    pub mint_keys: std::sync::Arc<features::keysets::MintKeys>,
    pub mint_version: &'static str,
    pub operator_info: std::sync::Arc<features::info::OperatorInfo>,
    pub operational_controls: features::operational_controls::ControlsCache,
    pub mint_limits: features::mint::MintLimits,
    pub melt_limits: features::melt::MeltLimits,
    pub unix_seconds_now: fn() -> u64,
    pub mint_quote_watch: features::watch::Hub<features::mint::MintQuoteWatch>,
    pub melt_quote_watch: features::watch::Hub<features::melt::MeltQuoteWatch>,
    pub proof_state_watch: features::watch::Hub<features::swap::ProofStateWatch>,
    pub lightning_node_info: features::melt::LightningNodeInfo,
    pub trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
}

#[cfg(test)]
pub(crate) fn test_node_info() -> features::melt::LightningNodeInfo {
    features::melt::LightningNodeInfo {
        network: features::melt::LightningNetwork::Regtest,
        identity_pubkey: features::melt::NodePubkey::from_hex(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap(),
    }
}
