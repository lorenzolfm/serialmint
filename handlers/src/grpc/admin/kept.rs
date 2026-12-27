use prost::Message as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PersonalData {
    Kept,
    Masked,
}

impl PersonalData {
    pub(crate) const fn from_redact(redact: Option<bool>) -> Self {
        match redact {
            Some(true) => Self::Masked,
            Some(false) | None => Self::Kept,
        }
    }

    pub(crate) fn email(self, email: &str) -> String {
        match self {
            Self::Kept => email.to_owned(),
            Self::Masked => features::admins::masked_email(email),
        }
    }

    fn passkey_material<T: Clone + Default>(self, material: &T) -> T {
        match self {
            Self::Kept => material.clone(),
            Self::Masked => T::default(),
        }
    }
}

pub(crate) trait Kept: prost::Message + crate::grpc::admin::Called + Sized {
    fn kept_with(&self, personal: PersonalData) -> Self;

    fn kept(&self) -> Self {
        self.kept_with(PersonalData::Kept)
    }
}

fn blank<T>(_: &T) -> String {
    String::new()
}

trait KeptSecondFactor {
    fn kept(&self) -> Self;
}

macro_rules! kept_second_factor {
    ($($factor:ty),+ $(,)?) => {
        $(
            impl KeptSecondFactor for $factor {
                fn kept(&self) -> Self {
                    match self {
                        Self::TotpCode(code) => Self::TotpCode(blank(code)),
                        Self::RecoveryCode(code) => Self::RecoveryCode(blank(code)),
                        Self::None(()) => Self::None(()),
                    }
                }
            }
        )+
    };
}

kept_second_factor!(
    crate::proto::admin::password_proof::SecondFactor,
    crate::proto::admin::sign_in_request::SecondFactor,
    crate::proto::admin::change_password_request::SecondFactor,
);

fn kept_proof(
    proof: &crate::proto::admin::StepUpProof,
    personal: PersonalData,
) -> crate::proto::admin::StepUpProof {
    let crate::proto::admin::StepUpProof { by } = proof;
    let by = by.as_ref().map(|by| match by {
        crate::proto::admin::step_up_proof::By::Password(proof) => {
            let crate::proto::admin::PasswordProof { password, second_factor } = proof;
            let second_factor = second_factor.as_ref().map(KeptSecondFactor::kept);
            crate::proto::admin::step_up_proof::By::Password(crate::proto::admin::PasswordProof {
                password: blank(password),
                second_factor,
            })
        },
        crate::proto::admin::step_up_proof::By::Passkey(passkey) => {
            crate::proto::admin::step_up_proof::By::Passkey(personal.passkey_material(passkey))
        },
    });
    crate::proto::admin::StepUpProof { by }
}

impl Kept for crate::proto::admin::SignInRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { email, password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(KeptSecondFactor::kept);
        Self { email: personal.email(email), password: blank(password), second_factor }
    }
}

impl Kept for crate::proto::admin::SignOutRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::ChangePasswordRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { current_password, new_password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(KeptSecondFactor::kept);
        Self {
            current_password: blank(current_password),
            new_password: blank(new_password),
            second_factor,
        }
    }
}

impl Kept for crate::proto::admin::WhoAmIRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::EnrolTotpRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::ConfirmTotpRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { password, totp_code } = self;
        Self { password: blank(password), totp_code: blank(totp_code) }
    }
}

impl Kept for crate::proto::admin::RemoveTotpRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { proof } = self;
        Self { proof: proof.as_ref().map(|proof| kept_proof(proof, personal)) }
    }
}

impl Kept for crate::proto::admin::GrantPermissionRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { public_id, method, expiry, proof } = self;
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self { public_id: public_id.clone(), method: method.clone(), expiry: *expiry, proof }
    }
}

impl Kept for crate::proto::admin::RevokePermissionRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { public_id, method, proof } = self;
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self { public_id: public_id.clone(), method: method.clone(), proof }
    }
}

impl Kept for crate::proto::admin::ListPermissionsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { public_id, after, status } = self;
        Self { public_id: public_id.clone(), after: *after, status: *status }
    }
}

impl Kept for crate::proto::admin::SetCronEnabledRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { key, switch } = self;
        Self { key: key.clone(), switch: *switch }
    }
}

impl Kept for crate::proto::admin::ListCronsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::CreateMcpTokenRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { name, expires_at, proof } = self;
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self { name: name.clone(), expires_at: *expires_at, proof }
    }
}

impl Kept for crate::proto::admin::ListMcpTokensRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { after } = self;
        Self { after: after.clone() }
    }
}

impl Kept for crate::proto::admin::RevokeMcpTokenRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { public_id } = self;
        Self { public_id: public_id.clone() }
    }
}

impl Kept for crate::proto::admin::ListMcpCallsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { after, page_size, before, order, token_public_id, tools, outcomes, from, to } =
            self;
        Self {
            after: *after,
            page_size: *page_size,
            before: *before,
            order: *order,
            token_public_id: token_public_id.clone(),
            tools: tools.clone(),
            outcomes: outcomes.clone(),
            from: *from,
            to: *to,
        }
    }
}

impl Kept for crate::proto::admin::BeginAddPasskeyRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::FinishAddPasskeyRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { name, challenge, client_data_json, attestation_object, proof } = self;
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self {
            name: name.clone(),
            challenge: personal.passkey_material(challenge),
            client_data_json: personal.passkey_material(client_data_json),
            attestation_object: personal.passkey_material(attestation_object),
            proof,
        }
    }
}

impl Kept for crate::proto::admin::ListPasskeysRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::RemovePasskeyRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { credential_id, proof } = self;
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self { credential_id: credential_id.clone(), proof }
    }
}

impl Kept for crate::proto::admin::BeginPasskeySignInRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::FinishPasskeySignInRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { assertion } = self;
        Self { assertion: assertion.as_ref().map(|given| personal.passkey_material(given)) }
    }
}

impl Kept for crate::proto::admin::BeginPasskeyStepUpRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::RotateKeysetRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { unit, input_fee, expected_active_keyset_id, proof } = self;
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self {
            unit: *unit,
            input_fee: *input_fee,
            expected_active_keyset_id: expected_active_keyset_id.clone(),
            proof,
        }
    }
}

impl Kept for crate::proto::admin::ListPendingMeltsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { after } = self;
        Self { after: *after }
    }
}

fn kept_settlement(
    settle: &crate::proto::admin::SettleStuckMelt,
) -> crate::proto::admin::SettleStuckMelt {
    let crate::proto::admin::SettleStuckMelt { preimage, fee_paid_satoshis } = settle;
    crate::proto::admin::SettleStuckMelt {
        preimage: blank(preimage),
        fee_paid_satoshis: *fee_paid_satoshis,
    }
}

impl Kept for crate::proto::admin::ReconcileStuckMeltRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { id, expected_pay_message_id, expected_payment_hash, reason, resolution, proof } =
            self;
        let resolution = resolution.as_ref().map(|choice| match choice {
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(settle) => {
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                    kept_settlement(settle),
                )
            },
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(_)
            | crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailExpired(())
            | crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()) => {
                choice.clone()
            },
        });
        let proof = proof.as_ref().map(|proof| kept_proof(proof, personal));
        Self {
            id: *id,
            expected_pay_message_id: *expected_pay_message_id,
            expected_payment_hash: expected_payment_hash.clone(),
            reason: reason.clone(),
            resolution,
            proof,
        }
    }
}

impl Kept for crate::proto::admin::ListDeadMessagesRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { address, after } = self;
        Self { address: address.clone(), after: *after }
    }
}

impl Kept for crate::proto::admin::ReviveMessageRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { id } = self;
        Self { id: *id }
    }
}

impl Kept for crate::proto::admin::ListKeysetsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::ListAdminLogsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {
            after,
            page_size,
            before,
            order,
            methods,
            admin_public_id,
            response_codes,
            from,
            to,
            mutations_only,
            redact_personal_data,
        } = self;
        Self {
            after: *after,
            page_size: *page_size,
            before: *before,
            order: *order,
            methods: methods.clone(),
            admin_public_id: admin_public_id.clone(),
            response_codes: response_codes.clone(),
            from: *from,
            to: *to,
            mutations_only: *mutations_only,
            redact_personal_data: *redact_personal_data,
        }
    }
}

impl Kept for crate::proto::admin::ListAdminsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { after, active_only, redact_personal_data } = self;
        Self {
            after: *after,
            active_only: *active_only,
            redact_personal_data: *redact_personal_data,
        }
    }
}

impl Kept for crate::proto::admin::GetSolvencyRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::DismissMessageRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self { id, reason } = self;
        Self { id: *id, reason: reason.clone() }
    }
}

impl Kept for crate::proto::admin::GetControlsRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::SetControlsRequest {
    fn kept_with(&self, personal: PersonalData) -> Self {
        let Self { mint_disabled, melt_disabled, motd_update, proof } = self;
        Self {
            mint_disabled: *mint_disabled,
            melt_disabled: *melt_disabled,
            motd_update: motd_update.clone(),
            proof: proof.as_ref().map(|proof| kept_proof(proof, personal)),
        }
    }
}

impl Kept for crate::proto::admin::GetActivityRequest {
    fn kept_with(&self, _: PersonalData) -> Self {
        let Self {} = self;
        Self {}
    }
}

fn redact_message<M: Kept + Default>(body: &[u8], personal: PersonalData) -> Option<Vec<u8>> {
    M::decode(body).ok().map(|message| message.kept_with(personal).encode_to_vec())
}

fn contains_bearer_token(body: &[u8]) -> bool {
    let needle = crate::grpc::admin::BEARER.as_bytes();
    body.windows(needle.len()).any(|window| window.eq_ignore_ascii_case(needle))
}

fn redact_retired_resolve_pending_melt(body: &[u8], personal: PersonalData) -> Option<Vec<u8>> {
    type Request = crate::grpc::admin::retired::ResolvePendingMeltRequest;
    type Resolution = crate::grpc::admin::retired::ResolvePendingMeltResolution;
    let Request { quote_digest, expected_state_version, resolution, proof, reason } =
        Request::decode(body).ok()?;
    let resolution = resolution.map(|choice| match choice {
        Resolution::Settle(settle) => Resolution::Settle(kept_settlement(&settle)),
        Resolution::FailDeadRevivals(_)
        | Resolution::FailExpired(())
        | Resolution::FailFinished(()) => choice,
    });
    let proof = proof.map(|proof| kept_proof(&proof, personal));
    let kept = Request { quote_digest, expected_state_version, resolution, proof, reason };
    Some(kept.encode_to_vec())
}

pub(crate) fn redact_logged_body(
    method: &database::queries::admin_logs::StoredMethod,
    body: &[u8],
    personal: PersonalData,
) -> Vec<u8> {
    if body.is_empty() {
        return Vec::new();
    }
    let name = method.name();
    let redacted = match database::queries::admin_user_permissions::RetiredMethod::named(name) {
        Some(database::queries::admin_user_permissions::RetiredMethod::ResolvePendingMelt) => {
            redact_retired_resolve_pending_melt(body, personal)
        },
        None => features::admin_permissions::Rpc::named(name)
            .and_then(|rpc| redact_request(rpc, body, personal)),
    };
    match redacted {
        Some(bytes) if !contains_bearer_token(&bytes) => bytes,
        Some(_) | None => Vec::new(),
    }
}

fn redact_request(
    rpc: features::admin_permissions::Rpc,
    body: &[u8],
    personal: PersonalData,
) -> Option<Vec<u8>> {
    match rpc {
        features::admin_permissions::Rpc::SignIn => {
            redact_message::<crate::proto::admin::SignInRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ChangePassword => {
            redact_message::<crate::proto::admin::ChangePasswordRequest>(body, personal)
        },
        features::admin_permissions::Rpc::RemoveTotp => {
            redact_message::<crate::proto::admin::RemoveTotpRequest>(body, personal)
        },
        features::admin_permissions::Rpc::FinishAddPasskey => {
            redact_message::<crate::proto::admin::FinishAddPasskeyRequest>(body, personal)
        },
        features::admin_permissions::Rpc::RemovePasskey => {
            redact_message::<crate::proto::admin::RemovePasskeyRequest>(body, personal)
        },
        features::admin_permissions::Rpc::FinishPasskeySignIn => {
            redact_message::<crate::proto::admin::FinishPasskeySignInRequest>(body, personal)
        },
        features::admin_permissions::Rpc::GrantPermission => {
            redact_message::<crate::proto::admin::GrantPermissionRequest>(body, personal)
        },
        features::admin_permissions::Rpc::RevokePermission => {
            redact_message::<crate::proto::admin::RevokePermissionRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListPermissions => {
            redact_message::<crate::proto::admin::ListPermissionsRequest>(body, personal)
        },
        features::admin_permissions::Rpc::SetCronEnabled => {
            redact_message::<crate::proto::admin::SetCronEnabledRequest>(body, personal)
        },
        features::admin_permissions::Rpc::RotateKeyset => {
            redact_message::<crate::proto::admin::RotateKeysetRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListPendingMelts => {
            redact_message::<crate::proto::admin::ListPendingMeltsRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ReconcileStuckMelt => {
            redact_message::<crate::proto::admin::ReconcileStuckMeltRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListDeadMessages => {
            redact_message::<crate::proto::admin::ListDeadMessagesRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ReviveMessage => {
            redact_message::<crate::proto::admin::ReviveMessageRequest>(body, personal)
        },
        features::admin_permissions::Rpc::DismissMessage => {
            redact_message::<crate::proto::admin::DismissMessageRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListAdminLogs => {
            redact_message::<crate::proto::admin::ListAdminLogsRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListAdmins => {
            redact_message::<crate::proto::admin::ListAdminsRequest>(body, personal)
        },
        features::admin_permissions::Rpc::SetControls => {
            redact_message::<crate::proto::admin::SetControlsRequest>(body, personal)
        },
        features::admin_permissions::Rpc::CreateMcpToken => {
            redact_message::<crate::proto::admin::CreateMcpTokenRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListMcpTokens => {
            redact_message::<crate::proto::admin::ListMcpTokensRequest>(body, personal)
        },
        features::admin_permissions::Rpc::RevokeMcpToken => {
            redact_message::<crate::proto::admin::RevokeMcpTokenRequest>(body, personal)
        },
        features::admin_permissions::Rpc::ListMcpCalls => {
            redact_message::<crate::proto::admin::ListMcpCallsRequest>(body, personal)
        },
        features::admin_permissions::Rpc::SignOut
        | features::admin_permissions::Rpc::WhoAmI
        | features::admin_permissions::Rpc::EnrolTotp
        | features::admin_permissions::Rpc::ConfirmTotp
        | features::admin_permissions::Rpc::ListCrons
        | features::admin_permissions::Rpc::BeginAddPasskey
        | features::admin_permissions::Rpc::ListPasskeys
        | features::admin_permissions::Rpc::BeginPasskeySignIn
        | features::admin_permissions::Rpc::BeginPasskeyStepUp
        | features::admin_permissions::Rpc::ListKeysets
        | features::admin_permissions::Rpc::GetSolvency
        | features::admin_permissions::Rpc::GetControls
        | features::admin_permissions::Rpc::GetActivity => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::grpc::admin::kept::Kept as _;
    use prost::Message as _;

    const SECRETS: [&str; 5] =
        ["hunter2!", "correct horse battery staple", "123456", "ABCD-EFGH-IJKL-MNOP", "654321"];

    fn holds_no_secret(name: &str, kept: &[u8]) {
        for secret in SECRETS {
            let found = kept.windows(secret.len()).any(|window| window == secret.as_bytes());
            assert!(!found, "{name}: {secret} in {kept:?}");
        }
    }

    #[test]
    fn a_kept_passkey_sign_in_or_step_up_holds_its_assertion_whole() {
        let assertion = crate::proto::admin::PasskeyAssertion {
            challenge: vec![7; 32],
            credential_id: vec![9; 16],
            client_data_json: b"{\"type\":\"webauthn.get\"}".to_vec(),
            authenticator_data: vec![1; 37],
            signature: vec![2; 70],
            user_handle: Some(vec![3; 16]),
        };
        let proof = Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Passkey(assertion.clone())),
        });
        let begin = crate::proto::admin::BeginPasskeySignInRequest {};
        assert!(begin.kept() == begin, "a sign-in's begin asks nothing");
        let finish = crate::proto::admin::FinishPasskeySignInRequest { assertion: Some(assertion) };
        assert!(finish.kept() == finish, "a finish keeps its assertion");
        let step_up = crate::proto::admin::BeginPasskeyStepUpRequest {};
        assert!(step_up.kept() == step_up, "a step-up's begin asks nothing");
        let remove_totp = crate::proto::admin::RemoveTotpRequest { proof: proof.clone() };
        assert!(remove_totp.kept() == remove_totp, "RemoveTotp keeps the assertion");
        let grant = crate::proto::admin::GrantPermissionRequest {
            public_id: "01900000-0000-7000-8000-000000000000".to_owned(),
            method: "/serialmint.admin.v1.AdminService/ListPermissions".to_owned(),
            expiry: None,
            proof: proof.clone(),
        };
        assert!(grant.kept() == grant, "GrantPermission keeps the assertion");
        let revoke = crate::proto::admin::RevokePermissionRequest {
            public_id: "01900000-0000-7000-8000-000000000000".to_owned(),
            method: "/serialmint.admin.v1.AdminService/ListPermissions".to_owned(),
            proof: proof.clone(),
        };
        assert!(revoke.kept() == revoke, "RevokePermission keeps the assertion");
        let create = crate::proto::admin::CreateMcpTokenRequest {
            name: "laptop".to_owned(),
            expires_at: Some(prost_types::Timestamp { seconds: 1, nanos: 0 }),
            proof: proof.clone(),
        };
        assert!(create.kept() == create, "CreateMcpToken keeps the assertion");
        let list = crate::proto::admin::ListMcpTokensRequest { after: Some("after".to_owned()) };
        assert!(list.kept() == list, "ListMcpTokens keeps where its page starts");
        let revoke = crate::proto::admin::RevokeMcpTokenRequest { public_id: "id".to_owned() };
        assert!(revoke.kept() == revoke, "RevokeMcpToken keeps the token's public_id");
        let add = crate::proto::admin::FinishAddPasskeyRequest {
            name: "Phone".to_owned(),
            challenge: vec![8; 32],
            client_data_json: b"{\"type\":\"webauthn.create\"}".to_vec(),
            attestation_object: vec![0xa3],
            proof: proof.clone(),
        };
        assert!(add.kept() == add, "FinishAddPasskey keeps the assertion");
        let remove = crate::proto::admin::RemovePasskeyRequest {
            credential_id: vec![9; 16],
            proof: proof.clone(),
        };
        assert!(remove.kept() == remove, "RemovePasskey keeps the assertion");
        let rotate = crate::proto::admin::RotateKeysetRequest {
            unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
            input_fee: Some(
                crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(100),
            ),
            expected_active_keyset_id:
                "01aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            proof: proof.clone(),
        };
        assert!(rotate.kept() == rotate, "RotateKeyset keeps the assertion");
        let reconcile = crate::proto::admin::ReconcileStuckMeltRequest {
            expected_pay_message_id: 17,
            id: 42,
            expected_payment_hash: "aa".repeat(32),
            reason: "verified on LND".to_owned(),
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
            ),
            proof,
        };
        assert!(reconcile.kept() == reconcile, "ReconcileStuckMelt keeps the assertion");
    }

    #[test]
    fn a_kept_sign_in_holds_its_email_and_which_factor_was_given_and_no_secret() {
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::sign_in_request::SecondFactor::None(())),
                Some(crate::proto::admin::sign_in_request::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let request = crate::proto::admin::SignInRequest {
                email: "admin@example.com".to_owned(),
                password: "hunter2!".to_owned(),
                second_factor,
            };

            let kept = request.kept();

            let expected = crate::proto::admin::SignInRequest {
                email: "admin@example.com".to_owned(),
                password: String::new(),
                second_factor: kept_factor,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("SignIn", &kept.encode_to_vec());
        }
    }

    #[test]
    fn a_kept_password_change_holds_which_factor_was_given_and_no_password_or_code() {
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::change_password_request::SecondFactor::None(())),
                Some(crate::proto::admin::change_password_request::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::change_password_request::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::change_password_request::SecondFactor::TotpCode(
                    String::new(),
                )),
            ),
            (
                Some(crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let request = crate::proto::admin::ChangePasswordRequest {
                current_password: "hunter2!".to_owned(),
                new_password: "correct horse battery staple".to_owned(),
                second_factor,
            };

            let kept = request.kept();

            let expected = crate::proto::admin::ChangePasswordRequest {
                current_password: String::new(),
                new_password: String::new(),
                second_factor: kept_factor,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("ChangePassword", &kept.encode_to_vec());
        }
    }

    #[test]
    fn a_kept_confirmation_or_removal_holds_no_password_or_code() {
        let confirm = crate::proto::admin::ConfirmTotpRequest {
            password: "hunter2!".to_owned(),
            totp_code: "123456".to_owned(),
        };
        assert!(confirm.kept() == crate::proto::admin::ConfirmTotpRequest::default());
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "654321".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let remove = crate::proto::admin::RemoveTotpRequest {
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
            };

            let kept = remove.kept();

            let expected = crate::proto::admin::RemoveTotpRequest {
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("RemoveTotp", &kept.encode_to_vec());
        }
    }

    #[test]
    fn a_kept_grant_or_revoke_holds_what_was_asked_and_no_password_or_code() {
        let expiry = Some(crate::proto::admin::grant_permission_request::Expiry::ExpiresAt(
            prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 },
        ));
        let path = "/serialmint.admin.v1.AdminService/ListPermissions";
        let public_id = "01900000-0000-7000-8000-000000000000";
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let grant = crate::proto::admin::GrantPermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
                expiry,
            };

            let kept = grant.kept();

            let expected = crate::proto::admin::GrantPermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
                expiry,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("GrantPermission", &kept.encode_to_vec());
        }
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "654321".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let revoke = crate::proto::admin::RevokePermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
            };

            let kept = revoke.kept();

            let expected = crate::proto::admin::RevokePermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("RevokePermission", &kept.encode_to_vec());
        }
        for status in [
            None,
            Some(crate::proto::admin::PermissionStatus {
                kind: Some(crate::proto::admin::permission_status::Kind::All(())),
            }),
            Some(crate::proto::admin::PermissionStatus {
                kind: Some(crate::proto::admin::permission_status::Kind::Live(())),
            }),
            Some(crate::proto::admin::PermissionStatus {
                kind: Some(crate::proto::admin::permission_status::Kind::Past(())),
            }),
        ] {
            let list = crate::proto::admin::ListPermissionsRequest {
                public_id: public_id.to_owned(),
                after: Some(7),
                status,
            };
            assert!(list.kept() == list, "a list asks nothing secret");
        }
    }

    #[test]
    fn a_kept_cron_switch_holds_its_key_and_which_way_it_switches() {
        let on = crate::proto::admin::set_cron_enabled_request::Switch::On(());
        let off = crate::proto::admin::set_cron_enabled_request::Switch::Off(());
        for (way, switch) in [("on", Some(on)), ("off", Some(off)), ("unset", None)] {
            let set = crate::proto::admin::SetCronEnabledRequest {
                key: "prune-cron-runs".to_owned(),
                switch,
            };
            assert!(set.kept() == set, "{way}: a switch asks nothing secret");
        }
        let list = crate::proto::admin::ListCronsRequest {};
        assert!(list.kept() == list, "a list asks nothing");
    }

    #[test]
    fn a_kept_passkey_addition_or_removal_holds_what_was_asked_and_no_password_or_code() {
        let begin = crate::proto::admin::BeginAddPasskeyRequest {};
        assert!(begin.kept() == begin, "a begin asks nothing secret");
        let list = crate::proto::admin::ListPasskeysRequest {};
        assert!(list.kept() == list, "a list asks nothing secret");
        let (challenge, client_data_json, attestation_object) =
            (vec![7; 32], b"{\"type\":\"webauthn.create\"}".to_vec(), vec![0xa3, 1, 2]);
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let finish = crate::proto::admin::FinishAddPasskeyRequest {
                name: "Laptop".to_owned(),
                challenge: challenge.clone(),
                client_data_json: client_data_json.clone(),
                attestation_object: attestation_object.clone(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
            };

            let kept = finish.kept();

            let expected = crate::proto::admin::FinishAddPasskeyRequest {
                name: "Laptop".to_owned(),
                challenge: challenge.clone(),
                client_data_json: client_data_json.clone(),
                attestation_object: attestation_object.clone(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("FinishAddPasskey", &kept.encode_to_vec());
        }
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "654321".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let remove = crate::proto::admin::RemovePasskeyRequest {
                credential_id: vec![9; 16],
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
            };

            let kept = remove.kept();

            let expected = crate::proto::admin::RemovePasskeyRequest {
                credential_id: vec![9; 16],
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("RemovePasskey", &kept.encode_to_vec());
        }
    }

    #[test]
    fn a_kept_keyset_rotation_holds_unit_and_fee_and_no_password_or_code() {
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let rotate = crate::proto::admin::RotateKeysetRequest {
                unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
                input_fee: Some(
                    crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(100),
                ),
                expected_active_keyset_id:
                    "01aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
            };
            let kept = rotate.kept();
            let expected = crate::proto::admin::RotateKeysetRequest {
                unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
                input_fee: Some(
                    crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(100),
                ),
                expected_active_keyset_id:
                    "01aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("RotateKeyset", &kept.encode_to_vec());
        }
    }

    #[test]
    fn melt_and_outbox_admin_requests_keep_their_fields_and_hold_no_secret() {
        let pending_request = crate::proto::admin::ListPendingMeltsRequest {
            after: Some(crate::proto::admin::PendingMeltCursor {
                pending_at: Some(prost_types::Timestamp { seconds: 1_900_000_000, nanos: 0 }),
                id: 7,
            }),
        };
        assert!(pending_request.kept() == pending_request);
        holds_no_secret("ListPendingMelts", &pending_request.kept().encode_to_vec());

        let dead_request = crate::proto::admin::ListDeadMessagesRequest {
            address: Some("melt-pay-requested".to_owned()),
            after: Some(12),
        };
        assert!(dead_request.kept() == dead_request);
        holds_no_secret("ListDeadMessages", &dead_request.kept().encode_to_vec());

        let revive_request = crate::proto::admin::ReviveMessageRequest { id: 12 };
        assert!(revive_request.kept() == revive_request);
        holds_no_secret("ReviveMessage", &revive_request.kept().encode_to_vec());

        let dismiss_request = crate::proto::admin::DismissMessageRequest {
            id: 42,
            reason: "OPS-42 historical dead message".to_owned(),
        };
        assert!(dismiss_request.kept() == dismiss_request);
        holds_no_secret("DismissMessage", &dismiss_request.kept().encode_to_vec());

        let list_keysets = crate::proto::admin::ListKeysetsRequest {};
        assert!(list_keysets.kept() == list_keysets);
        holds_no_secret("ListKeysets", &list_keysets.kept().encode_to_vec());

        let list_logs = crate::proto::admin::ListAdminLogsRequest {
            after: None,
            page_size: Some(25),
            before: Some(50),
            order: Some(crate::proto::admin::AdminLogOrder {
                direction: Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
            }),
            methods: vec!["SetCronEnabled".to_owned()],
            admin_public_id: Some("01900000-0000-7000-8000-000000000000".to_owned()),
            response_codes: vec![0, 7],
            from: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
            to: Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 }),
            mutations_only: Some(true),
            redact_personal_data: Some(true),
        };
        assert!(list_logs.kept() == list_logs);
        holds_no_secret("ListAdminLogs", &list_logs.kept().encode_to_vec());

        let list_mcp_calls = crate::proto::admin::ListMcpCallsRequest {
            after: None,
            page_size: Some(25),
            before: Some(50),
            order: Some(crate::proto::admin::AdminLogOrder {
                direction: Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
            }),
            token_public_id: Some("01900000-0000-7000-8000-000000000000".to_owned()),
            tools: vec!["get_solvency".to_owned()],
            outcomes: vec![crate::proto::admin::McpCallOutcome {
                kind: Some(crate::proto::admin::mcp_call_outcome::Kind::Forbidden(())),
            }],
            from: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
            to: Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 }),
        };
        assert!(list_mcp_calls.kept() == list_mcp_calls);
        holds_no_secret("ListMcpCalls", &list_mcp_calls.kept().encode_to_vec());

        let solvency = crate::proto::admin::GetSolvencyRequest {};
        assert!(solvency.kept() == solvency);
        holds_no_secret("GetSolvency", &solvency.kept().encode_to_vec());

        let get_controls = crate::proto::admin::GetControlsRequest {};
        assert!(get_controls.kept() == get_controls);
        holds_no_secret("GetControls", &get_controls.kept().encode_to_vec());

        let set_controls = crate::proto::admin::SetControlsRequest {
            mint_disabled: Some(true),
            melt_disabled: Some(false),
            motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                "Maintenance".to_owned(),
            )),
            proof: None,
        };
        assert!(set_controls.kept() == set_controls);
        holds_no_secret("SetControls", &set_controls.kept().encode_to_vec());

        let get_activity = crate::proto::admin::GetActivityRequest {};
        assert!(get_activity.kept() == get_activity);
        holds_no_secret("GetActivity", &get_activity.kept().encode_to_vec());
    }

    #[test]
    fn a_logged_resolve_pending_melt_is_still_readable_and_holds_no_password_or_code() {
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                Some(crate::proto::admin::password_proof::SecondFactor::None(())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new())),
            ),
            (
                Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(
                    crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new()),
                ),
            ),
        ] {
            let resolution =
                Some(crate::grpc::admin::retired::ResolvePendingMeltResolution::Settle(
                    crate::proto::admin::SettleStuckMelt {
                        preimage: "11".repeat(32),
                        fee_paid_satoshis: Some(3),
                    },
                ));
            let resolve = crate::grpc::admin::retired::ResolvePendingMeltRequest {
                reason: "verified on LND".to_owned(),
                quote_digest: "22".repeat(32),
                expected_state_version: 4,
                resolution,
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor,
                        },
                    )),
                }),
            };
            let resolution =
                Some(crate::grpc::admin::retired::ResolvePendingMeltResolution::Settle(
                    crate::proto::admin::SettleStuckMelt {
                        preimage: String::new(),
                        fee_paid_satoshis: Some(3),
                    },
                ));
            let expected = crate::grpc::admin::retired::ResolvePendingMeltRequest {
                reason: "verified on LND".to_owned(),
                quote_digest: "22".repeat(32),
                expected_state_version: 4,
                resolution,
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: String::new(),
                            second_factor: kept_factor,
                        },
                    )),
                }),
            };
            for service in [
                database::queries::admin_logs::SERVICE,
                database::queries::admin_logs::LEGACY_SERVICE,
            ] {
                let path = format!("/{service}/ResolvePendingMelt");
                let kept = crate::grpc::admin::kept::redact_logged_body(
                    &database::queries::admin_logs::StoredMethod::parse(&path).unwrap(),
                    &resolve.encode_to_vec(),
                    crate::grpc::admin::kept::PersonalData::Kept,
                );
                assert_eq!(kept, expected.encode_to_vec(), "{path}");
                holds_no_secret("ResolvePendingMelt", &kept);
            }
        }
    }

    #[test]
    fn a_kept_stuck_melt_reconciliation_holds_its_fields_and_no_password_or_code() {
        let resolutions = [
            None,
            Some(crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(())),
            Some(crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                crate::proto::admin::SettleStuckMelt {
                    preimage: "cc".repeat(32),
                    fee_paid_satoshis: Some(3),
                },
            )),
        ];
        for resolution in resolutions {
            for (second_factor, kept_factor) in [
                (None, None),
                (
                    Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                    Some(crate::proto::admin::password_proof::SecondFactor::None(())),
                ),
                (
                    Some(crate::proto::admin::password_proof::SecondFactor::TotpCode(
                        "123456".to_owned(),
                    )),
                    Some(
                        crate::proto::admin::password_proof::SecondFactor::TotpCode(String::new()),
                    ),
                ),
                (
                    Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                        "ABCD-EFGH-IJKL-MNOP".to_owned(),
                    )),
                    Some(crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                        String::new(),
                    )),
                ),
            ] {
                let reconcile = crate::proto::admin::ReconcileStuckMeltRequest {
                    expected_pay_message_id: 17,
                    id: 99,
                    expected_payment_hash: "aa".repeat(32),
                    reason: "checked LND lookup".to_owned(),
                    resolution: resolution.clone(),
                    proof: Some(crate::proto::admin::StepUpProof {
                        by: Some(crate::proto::admin::step_up_proof::By::Password(
                            crate::proto::admin::PasswordProof {
                                password: "hunter2!".to_owned(),
                                second_factor,
                            },
                        )),
                    }),
                };
                let kept = reconcile.kept();
                let expected_resolution = match &resolution {
                    Some(
                        crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(_),
                    ) => {
                        Some(crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                            crate::proto::admin::SettleStuckMelt {
                                preimage: String::new(),
                                fee_paid_satoshis: Some(3),
                            },
                        ))
                    },
                    other => other.clone(),
                };
                let expected = crate::proto::admin::ReconcileStuckMeltRequest {
                    expected_pay_message_id: 17,
                    id: 99,
                    expected_payment_hash: "aa".repeat(32),
                    reason: "checked LND lookup".to_owned(),
                    resolution: expected_resolution,
                    proof: Some(crate::proto::admin::StepUpProof {
                        by: Some(crate::proto::admin::step_up_proof::By::Password(
                            crate::proto::admin::PasswordProof {
                                password: String::new(),
                                second_factor: kept_factor,
                            },
                        )),
                    }),
                };
                assert!(kept == expected, "the kept request is the one expected");
                holds_no_secret("ReconcileStuckMelt", &kept.encode_to_vec());
            }
        }
    }

    #[test]
    fn read_time_redaction_strips_secrets_and_preserves_kept_fields_for_all_methods() {
        fn parsed_method(name: &str) -> database::queries::admin_logs::StoredMethod {
            let path = format!("/serialmint.admin.v1.AdminService/{name}");
            database::queries::admin_logs::StoredMethod::parse(&path).unwrap()
        }

        fn check<M: crate::grpc::admin::kept::Kept + Default + PartialEq>(name: &str, message: &M) {
            let method = parsed_method(name);
            let redacted = crate::grpc::admin::kept::redact_logged_body(
                &method,
                &message.encode_to_vec(),
                crate::grpc::admin::kept::PersonalData::Kept,
            );
            let expected = message.kept().encode_to_vec();
            assert!(!expected.is_empty(), "{name}: test fixture must encode non-empty kept body");
            assert_eq!(redacted, expected, "{name}");
            holds_no_secret(name, &redacted);
        }

        let proof = Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(
                crate::proto::admin::PasswordProof {
                    password: "hunter2!".to_owned(),
                    second_factor: Some(
                        crate::proto::admin::password_proof::SecondFactor::TotpCode(
                            "654321".to_owned(),
                        ),
                    ),
                },
            )),
        });
        let assertion = crate::proto::admin::PasskeyAssertion {
            challenge: vec![7; 32],
            credential_id: vec![9; 16],
            client_data_json: b"{\"type\":\"webauthn.get\"}".to_vec(),
            authenticator_data: vec![1; 37],
            signature: vec![2; 70],
            user_handle: Some(vec![3; 16]),
        };

        check(
            "SignIn",
            &crate::proto::admin::SignInRequest {
                email: "admin@example.com".to_owned(),
                password: "hunter2!".to_owned(),
                second_factor: Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
            },
        );
        check(
            "ChangePassword",
            &crate::proto::admin::ChangePasswordRequest {
                current_password: "hunter2!".to_owned(),
                new_password: "correct horse battery staple".to_owned(),
                second_factor: Some(
                    crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(
                        "ABCD-EFGH-IJKL-MNOP".to_owned(),
                    ),
                ),
            },
        );
        check("RemoveTotp", &crate::proto::admin::RemoveTotpRequest { proof: proof.clone() });
        check(
            "FinishAddPasskey",
            &crate::proto::admin::FinishAddPasskeyRequest {
                name: "Phone".to_owned(),
                challenge: vec![8; 32],
                client_data_json: b"{\"type\":\"webauthn.create\"}".to_vec(),
                attestation_object: vec![0xa3],
                proof: proof.clone(),
            },
        );
        check(
            "RemovePasskey",
            &crate::proto::admin::RemovePasskeyRequest {
                credential_id: vec![9; 16],
                proof: proof.clone(),
            },
        );
        check(
            "FinishPasskeySignIn",
            &crate::proto::admin::FinishPasskeySignInRequest { assertion: Some(assertion) },
        );
        check(
            "GrantPermission",
            &crate::proto::admin::GrantPermissionRequest {
                public_id: "01900000-0000-7000-8000-000000000000".to_owned(),
                method: "/serialmint.admin.v1.AdminService/ListKeysets".to_owned(),
                expiry: None,
                proof: proof.clone(),
            },
        );
        check(
            "RevokePermission",
            &crate::proto::admin::RevokePermissionRequest {
                public_id: "01900000-0000-7000-8000-000000000000".to_owned(),
                method: "/serialmint.admin.v1.AdminService/ListKeysets".to_owned(),
                proof: proof.clone(),
            },
        );
        check(
            "ListPermissions",
            &crate::proto::admin::ListPermissionsRequest {
                public_id: "01900000-0000-7000-8000-000000000000".to_owned(),
                after: Some(3),
                status: Some(crate::proto::admin::PermissionStatus {
                    kind: Some(crate::proto::admin::permission_status::Kind::Live(())),
                }),
            },
        );
        check(
            "SetCronEnabled",
            &crate::proto::admin::SetCronEnabledRequest {
                key: "melt_reaper".to_owned(),
                switch: Some(crate::proto::admin::set_cron_enabled_request::Switch::On(())),
            },
        );
        check(
            "RotateKeyset",
            &crate::proto::admin::RotateKeysetRequest {
                unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
                input_fee: Some(crate::proto::admin::rotate_keyset_request::InputFee::Zero(())),
                expected_active_keyset_id: "01aa".to_owned(),
                proof: proof.clone(),
            },
        );
        check(
            "ListPendingMelts",
            &crate::proto::admin::ListPendingMeltsRequest {
                after: Some(crate::proto::admin::PendingMeltCursor {
                    pending_at: Some(prost_types::Timestamp { seconds: 1_900_000_000, nanos: 0 }),
                    id: 7,
                }),
            },
        );
        check(
            "ReconcileStuckMelt",
            &crate::proto::admin::ReconcileStuckMeltRequest {
                expected_pay_message_id: 17,
                id: 7,
                expected_payment_hash: "aa".repeat(32),
                reason: "verified failed on LND".to_owned(),
                resolution: Some(
                    crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
                ),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor: Some(
                                crate::proto::admin::password_proof::SecondFactor::TotpCode(
                                    "123456".to_owned(),
                                ),
                            ),
                        },
                    )),
                }),
            },
        );
        check(
            "ReconcileStuckMelt",
            &crate::proto::admin::ReconcileStuckMeltRequest {
                expected_pay_message_id: 17,
                id: 8,
                expected_payment_hash: "bb".repeat(32),
                reason: "verified paid on LND".to_owned(),
                resolution: Some(
                    crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                        crate::proto::admin::SettleStuckMelt {
                            preimage: "cc".repeat(32),
                            fee_paid_satoshis: Some(3),
                        },
                    ),
                ),
                proof: Some(crate::proto::admin::StepUpProof {
                    by: Some(crate::proto::admin::step_up_proof::By::Password(
                        crate::proto::admin::PasswordProof {
                            password: "hunter2!".to_owned(),
                            second_factor: Some(
                                crate::proto::admin::password_proof::SecondFactor::None(()),
                            ),
                        },
                    )),
                }),
            },
        );
        check(
            "ListDeadMessages",
            &crate::proto::admin::ListDeadMessagesRequest {
                address: Some("melt-pay-requested".to_owned()),
                after: Some(12),
            },
        );
        check("ReviveMessage", &crate::proto::admin::ReviveMessageRequest { id: 12 });
        check(
            "DismissMessage",
            &crate::proto::admin::DismissMessageRequest {
                id: 12,
                reason: "OPS-12 historical dead message".to_owned(),
            },
        );
        check(
            "ListAdminLogs",
            &crate::proto::admin::ListAdminLogsRequest {
                after: Some(5),
                page_size: Some(25),
                before: None,
                order: Some(crate::proto::admin::AdminLogOrder {
                    direction: Some(crate::proto::admin::admin_log_order::Direction::Asc(())),
                }),
                methods: vec!["SetCronEnabled".to_owned()],
                admin_public_id: Some("01900000-0000-7000-8000-000000000000".to_owned()),
                response_codes: vec![0],
                from: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
                to: Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 }),
                mutations_only: Some(true),
                redact_personal_data: Some(true),
            },
        );
        check(
            "ListMcpCalls",
            &crate::proto::admin::ListMcpCallsRequest {
                after: Some(5),
                page_size: Some(25),
                before: None,
                order: Some(crate::proto::admin::AdminLogOrder {
                    direction: Some(crate::proto::admin::admin_log_order::Direction::Asc(())),
                }),
                token_public_id: Some("01900000-0000-7000-8000-000000000000".to_owned()),
                tools: vec!["get_solvency".to_owned()],
                outcomes: vec![crate::proto::admin::McpCallOutcome {
                    kind: Some(crate::proto::admin::mcp_call_outcome::Kind::Answered(())),
                }],
                from: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
                to: Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 }),
            },
        );
        check(
            "ListAdmins",
            &crate::proto::admin::ListAdminsRequest {
                after: Some(4),
                active_only: Some(true),
                redact_personal_data: Some(true),
            },
        );
        check(
            "SetControls",
            &crate::proto::admin::SetControlsRequest {
                mint_disabled: Some(true),
                melt_disabled: Some(false),
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                    "maintenance".to_owned(),
                )),
                proof,
            },
        );

        assert_eq!(
            crate::grpc::admin::kept::redact_logged_body(
                &parsed_method("SignIn"),
                &[],
                crate::grpc::admin::kept::PersonalData::Kept,
            ),
            Vec::<u8>::new(),
        );
        assert_eq!(
            crate::grpc::admin::kept::redact_logged_body(
                &parsed_method("SignIn"),
                &[0xff, 0xff, 0xff],
                crate::grpc::admin::kept::PersonalData::Kept,
            ),
            Vec::<u8>::new(),
        );
        assert_eq!(
            crate::grpc::admin::kept::redact_logged_body(
                &parsed_method("UnknownLegacy"),
                b"payload",
                crate::grpc::admin::kept::PersonalData::Kept,
            ),
            Vec::<u8>::new(),
        );
        assert_eq!(
            crate::grpc::admin::kept::redact_logged_body(
                &parsed_method("EnrolTotp"),
                b"unexpected-bytes",
                crate::grpc::admin::kept::PersonalData::Kept,
            ),
            Vec::<u8>::new(),
        );
        for bearer in ["Bearer secret-session-token-value", "bearer secret-session-token-value"] {
            let bearer_email = crate::proto::admin::SignInRequest {
                email: bearer.to_owned(),
                password: "hunter2!".to_owned(),
                second_factor: None,
            };
            assert_eq!(
                crate::grpc::admin::kept::redact_logged_body(
                    &parsed_method("SignIn"),
                    &bearer_email.encode_to_vec(),
                    crate::grpc::admin::kept::PersonalData::Kept,
                ),
                Vec::<u8>::new(),
            );
        }
    }

    #[test]
    fn personal_data_is_masked_only_when_the_caller_asks_for_it() {
        for (redact, personal) in [
            (None, crate::grpc::admin::kept::PersonalData::Kept),
            (Some(false), crate::grpc::admin::kept::PersonalData::Kept),
            (Some(true), crate::grpc::admin::kept::PersonalData::Masked),
        ] {
            assert_eq!(crate::grpc::admin::kept::PersonalData::from_redact(redact), personal);
        }
    }

    fn masked<M: prost::Message + Default>(name: &str, message: &M) -> M {
        let path = format!("/serialmint.admin.v1.AdminService/{name}");
        let method = database::queries::admin_logs::StoredMethod::parse(&path).unwrap();
        let body = crate::grpc::admin::kept::redact_logged_body(
            &method,
            &message.encode_to_vec(),
            crate::grpc::admin::kept::PersonalData::Masked,
        );
        holds_no_secret(name, &body);
        M::decode(body.as_slice()).unwrap()
    }

    #[test]
    fn a_masked_sign_in_body_holds_only_the_start_and_the_domain_of_its_email() {
        let sign_in = |email: &str| crate::proto::admin::SignInRequest {
            email: email.to_owned(),
            password: "hunter2!".to_owned(),
            second_factor: None,
        };
        assert_eq!(masked("SignIn", &sign_in("admin@example.com")).email, "a***@example.com");
        assert_eq!(masked("SignIn", &sign_in("not an email")).email, "***");
        assert_eq!(masked("SignIn", &sign_in("")).email, "***");
    }

    #[test]
    fn a_masked_body_holds_which_proof_was_given_and_no_passkey_material() {
        let assertion = crate::proto::admin::PasskeyAssertion {
            challenge: vec![7; 32],
            credential_id: vec![9; 16],
            client_data_json: b"{\"type\":\"webauthn.get\"}".to_vec(),
            authenticator_data: vec![1; 37],
            signature: vec![2; 70],
            user_handle: Some(vec![3; 16]),
        };
        let proof_of = |assertion| {
            Some(crate::proto::admin::StepUpProof {
                by: Some(crate::proto::admin::step_up_proof::By::Passkey(assertion)),
            })
        };
        let blank = crate::proto::admin::PasskeyAssertion::default();

        let passkey_sign_in = masked(
            "FinishPasskeySignIn",
            &crate::proto::admin::FinishPasskeySignInRequest { assertion: Some(assertion.clone()) },
        );
        assert!(passkey_sign_in.assertion == Some(blank.clone()));

        let set_controls = |proof| crate::proto::admin::SetControlsRequest {
            mint_disabled: Some(true),
            melt_disabled: None,
            motd_update: None,
            proof,
        };
        let kept = masked("SetControls", &set_controls(proof_of(assertion.clone())));
        assert!(kept == set_controls(proof_of(blank.clone())));

        let kept = masked(
            "FinishAddPasskey",
            &crate::proto::admin::FinishAddPasskeyRequest {
                name: "Phone".to_owned(),
                challenge: vec![8; 32],
                client_data_json: b"{\"type\":\"webauthn.create\"}".to_vec(),
                attestation_object: vec![0xa3],
                proof: proof_of(assertion),
            },
        );
        let expected = crate::proto::admin::FinishAddPasskeyRequest {
            name: "Phone".to_owned(),
            proof: proof_of(blank),
            ..crate::proto::admin::FinishAddPasskeyRequest::default()
        };
        assert!(kept == expected);
    }
}
