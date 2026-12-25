use prost::Message as _;

pub(super) fn decode(
    parts: &mut Vec<String>,
    method: database::queries::admin_user_permissions::RetiredMethod,
    body: &[u8],
) -> Result<(), prost::DecodeError> {
    match method {
        database::queries::admin_user_permissions::RetiredMethod::ResolvePendingMelt => {
            let request = handlers::grpc::admin::retired::ResolvePendingMeltRequest::decode(body)?;
            resolve_pending_melt(parts, &request);
        },
    }
    Ok(())
}

fn resolve_pending_melt(
    parts: &mut Vec<String>,
    request: &handlers::grpc::admin::retired::ResolvePendingMeltRequest,
) {
    type Resolution = handlers::grpc::admin::retired::ResolvePendingMeltResolution;
    if !request.quote_digest.is_empty() {
        parts.push(format!("quote_digest={}", super::log_value(&request.quote_digest)));
    }
    parts.push(format!("expected_state_version={}", request.expected_state_version));
    match &request.resolution {
        Some(Resolution::Settle(settle)) => {
            super::push_settle_resolution(parts, settle.fee_paid_satoshis);
        },
        Some(Resolution::FailDeadRevivals(revivals)) => {
            parts.push(format!("resolution=fail_dead_revivals={revivals}"));
        },
        Some(Resolution::FailExpired(())) => parts.push("resolution=fail_expired".to_owned()),
        Some(Resolution::FailFinished(())) => parts.push("resolution=fail_finished".to_owned()),
        None => {},
    }
    match request.proof.as_ref().and_then(|proof| proof.by.as_ref()) {
        Some(handlers::proto::admin::step_up_proof::By::Password(_)) => {
            parts.push("proof=password".to_owned());
        },
        Some(handlers::proto::admin::step_up_proof::By::Passkey(_)) => {
            parts.push("proof=passkey".to_owned());
        },
        None => {},
    }
    super::push_reason(parts, &request.reason);
}

#[cfg(test)]
mod tests {
    use prost::Message as _;

    type Request = handlers::grpc::admin::retired::ResolvePendingMeltRequest;
    type Resolution = handlers::grpc::admin::retired::ResolvePendingMeltResolution;

    fn proof(by: handlers::proto::admin::step_up_proof::By) -> handlers::proto::admin::StepUpProof {
        handlers::proto::admin::StepUpProof { by: Some(by) }
    }

    fn password() -> handlers::proto::admin::step_up_proof::By {
        handlers::proto::admin::step_up_proof::By::Password(handlers::proto::admin::PasswordProof {
            password: "step-up-secret".to_owned(),
            second_factor: None,
        })
    }

    fn decoded(request: &Request) -> String {
        crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ResolvePendingMelt",
            &request.encode_to_vec(),
        )
    }

    #[test]
    fn a_logged_resolve_pending_melt_still_shows_its_resolution_and_reason_and_no_secret() {
        let settle = Request {
            quote_digest: "dd".repeat(4),
            expected_state_version: 4,
            resolution: Some(Resolution::Settle(handlers::proto::admin::SettleStuckMelt {
                preimage: "resolve-secret-preimage".to_owned(),
                fee_paid_satoshis: Some(5),
            })),
            proof: Some(proof(password())),
            reason: "paid on node".to_owned(),
        };
        assert_eq!(
            decoded(&settle),
            "quote_digest=dddddddd expected_state_version=4 resolution=settle \
             fee_paid_satoshis=5 proof=password reason=paid\\u{20}on\\u{20}node",
        );

        let passkey = || {
            handlers::proto::admin::step_up_proof::By::Passkey(
                handlers::proto::admin::PasskeyAssertion::default(),
            )
        };
        for (resolution, expected) in [
            (Resolution::FailDeadRevivals(2), "resolution=fail_dead_revivals=2"),
            (Resolution::FailExpired(()), "resolution=fail_expired"),
            (Resolution::FailFinished(()), "resolution=fail_finished"),
        ] {
            let failed = Request {
                quote_digest: "ee".repeat(4),
                expected_state_version: 2,
                resolution: Some(resolution),
                proof: Some(proof(passkey())),
                reason: "failed".to_owned(),
            };
            assert_eq!(
                decoded(&failed),
                format!(
                    "quote_digest=eeeeeeee expected_state_version=2 {expected} proof=passkey \
                     reason=failed"
                ),
            );
        }

        let long = Request { reason: "word ".repeat(204), ..settle };
        let summary = decoded(&long);
        assert!(summary.len() <= crate::admin_cli::LOG_SUMMARY_BYTES_MAX, "{summary}");
        assert!(summary.ends_with("..."), "{summary}");
        let method = "/serialmint.admin.v1.AdminService/ResolvePendingMelt";
        assert_eq!(
            crate::admin_cli::decode_request_body(method, &[0xff, 0xff, 0xff]),
            "body_bytes=3",
        );
    }
}
