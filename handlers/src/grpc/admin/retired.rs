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

#[cfg(test)]
mod tests {
    use prost::Message as _;

    type Request = crate::grpc::admin::retired::ResolvePendingMeltRequest;
    type Resolution = crate::grpc::admin::retired::ResolvePendingMeltResolution;

    #[test]
    fn a_request_encoded_by_the_retired_protocol_decodes_field_by_field() {
        let before_resolution = b"\x0a\x02dd\x10\x04\x2a\x02\x0a\x00\x4a\x04paid";
        let settle = crate::proto::admin::SettleStuckMelt {
            preimage: String::new(),
            fee_paid_satoshis: Some(5),
        };
        for (encoded, resolution) in [
            (&b"\x1a\x02\x10\x05"[..], Resolution::Settle(settle)),
            (b"\x30\x02", Resolution::FailDeadRevivals(2)),
            (b"\x3a\x00", Resolution::FailExpired(())),
            (b"\x42\x00", Resolution::FailFinished(())),
        ] {
            let body = [&before_resolution[..], encoded].concat();
            let expected = Request {
                quote_digest: "dd".to_owned(),
                expected_state_version: 4,
                resolution: Some(resolution),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof::default(),
                    )),
                }),
                reason: "paid".to_owned(),
            };
            assert!(Request::decode(body.as_slice()).unwrap() == expected, "{encoded:?}");
        }
    }
}
