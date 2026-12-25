#[derive(Clone, PartialEq, prost::Message)]
#[prost(skip_debug)]
pub struct ResolvePendingMeltRequest {
    #[prost(string, tag = "1")]
    pub quote_digest: String,
    #[prost(uint32, tag = "2")]
    pub expected_state_version: u32,
    #[prost(oneof = "ResolvePendingMeltResolution", tags = "3, 6, 7, 8")]
    pub resolution: Option<ResolvePendingMeltResolution>,
    #[prost(message, optional, tag = "5")]
    pub proof: Option<crate::proto::admin::StepUpProof>,
    #[prost(string, tag = "9")]
    pub reason: String,
}

#[derive(Clone, PartialEq, prost::Oneof)]
#[prost(skip_debug)]
pub enum ResolvePendingMeltResolution {
    #[prost(message, tag = "3")]
    Settle(crate::proto::admin::SettleStuckMelt),
    #[prost(uint32, tag = "6")]
    FailDeadRevivals(u32),
    #[prost(message, tag = "7")]
    FailExpired(()),
    #[prost(message, tag = "8")]
    FailFinished(()),
}
