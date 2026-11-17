pub(crate) trait Kept: prost::Message + crate::grpc::admin::Called + Sized {
    fn kept(&self) -> Self;
}

fn blank<T>(_: &T) -> String {
    String::new()
}

impl Kept for crate::proto::admin::SignInRequest {
    fn kept(&self) -> Self {
        let Self { email, password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(|given| match given {
            crate::proto::admin::sign_in_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::sign_in_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(blank(code))
            },
        });
        Self { email: email.clone(), password: blank(password), second_factor }
    }
}

impl Kept for crate::proto::admin::SignOutRequest {
    fn kept(&self) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::ChangePasswordRequest {
    fn kept(&self) -> Self {
        let Self { current_password, new_password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(|given| match given {
            crate::proto::admin::change_password_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::change_password_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(blank(
                    code,
                ))
            },
        });
        Self {
            current_password: blank(current_password),
            new_password: blank(new_password),
            second_factor,
        }
    }
}

impl Kept for crate::proto::admin::WhoAmIRequest {
    fn kept(&self) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::EnrolTotpRequest {
    fn kept(&self) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::ConfirmTotpRequest {
    fn kept(&self) -> Self {
        let Self { password, totp_code } = self;
        Self { password: blank(password), totp_code: blank(totp_code) }
    }
}

impl Kept for crate::proto::admin::RemoveTotpRequest {
    fn kept(&self) -> Self {
        let Self { password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(|given| match given {
            crate::proto::admin::remove_totp_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::remove_totp_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(blank(code))
            },
        });
        Self { password: blank(password), second_factor }
    }
}

impl Kept for crate::proto::admin::GrantPermissionRequest {
    fn kept(&self) -> Self {
        let Self { public_id, method, password, expiry, second_factor } = self;
        let second_factor = second_factor.as_ref().map(|given| match given {
            crate::proto::admin::grant_permission_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::grant_permission_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::grant_permission_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::grant_permission_request::SecondFactor::RecoveryCode(blank(
                    code,
                ))
            },
        });
        Self {
            public_id: public_id.clone(),
            method: method.clone(),
            password: blank(password),
            expiry: *expiry,
            second_factor,
        }
    }
}

impl Kept for crate::proto::admin::RevokePermissionRequest {
    fn kept(&self) -> Self {
        let Self { public_id, method, password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(|given| match given {
            crate::proto::admin::revoke_permission_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::revoke_permission_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::revoke_permission_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::revoke_permission_request::SecondFactor::RecoveryCode(blank(
                    code,
                ))
            },
        });
        Self {
            public_id: public_id.clone(),
            method: method.clone(),
            password: blank(password),
            second_factor,
        }
    }
}

impl Kept for crate::proto::admin::ListPermissionsRequest {
    fn kept(&self) -> Self {
        let Self { public_id, after } = self;
        Self { public_id: public_id.clone(), after: *after }
    }
}

impl Kept for crate::proto::admin::BeginAddPasskeyRequest {
    fn kept(&self) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::FinishAddPasskeyRequest {
    fn kept(&self) -> Self {
        let Self {
            name,
            challenge,
            client_data_json,
            attestation_object,
            password,
            second_factor: given,
        } = self;
        let second_factor = given.as_ref().map(|given| match given {
            crate::proto::admin::finish_add_passkey_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::finish_add_passkey_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::finish_add_passkey_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::finish_add_passkey_request::SecondFactor::RecoveryCode(blank(
                    code,
                ))
            },
        });
        Self {
            name: name.clone(),
            challenge: challenge.clone(),
            client_data_json: client_data_json.clone(),
            attestation_object: attestation_object.clone(),
            password: blank(password),
            second_factor,
        }
    }
}

impl Kept for crate::proto::admin::ListPasskeysRequest {
    fn kept(&self) -> Self {
        let Self {} = self;
        Self {}
    }
}

impl Kept for crate::proto::admin::RemovePasskeyRequest {
    fn kept(&self) -> Self {
        let Self { credential_id, password, second_factor } = self;
        let second_factor = second_factor.as_ref().map(|given| match given {
            crate::proto::admin::remove_passkey_request::SecondFactor::TotpCode(code) => {
                crate::proto::admin::remove_passkey_request::SecondFactor::TotpCode(blank(code))
            },
            crate::proto::admin::remove_passkey_request::SecondFactor::RecoveryCode(code) => {
                crate::proto::admin::remove_passkey_request::SecondFactor::RecoveryCode(blank(code))
            },
        });
        Self { credential_id: credential_id.clone(), password: blank(password), second_factor }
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
    fn a_kept_sign_in_holds_its_email_and_which_factor_was_given_and_no_secret() {
        for (second_factor, kept_factor) in [
            (None, None),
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
                Some(crate::proto::admin::remove_totp_request::SecondFactor::TotpCode(
                    "654321".to_owned(),
                )),
                Some(crate::proto::admin::remove_totp_request::SecondFactor::TotpCode(
                    String::new(),
                )),
            ),
            (
                Some(crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let remove = crate::proto::admin::RemoveTotpRequest {
                password: "hunter2!".to_owned(),
                second_factor,
            };

            let kept = remove.kept();

            let expected = crate::proto::admin::RemoveTotpRequest {
                password: String::new(),
                second_factor: kept_factor,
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
        let path = "/scaffold.admin.v1.AdminService/ListPermissions";
        let public_id = "01900000-0000-7000-8000-000000000000";
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::grant_permission_request::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::grant_permission_request::SecondFactor::TotpCode(
                    String::new(),
                )),
            ),
            (
                Some(crate::proto::admin::grant_permission_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::grant_permission_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let grant = crate::proto::admin::GrantPermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                password: "hunter2!".to_owned(),
                expiry,
                second_factor,
            };

            let kept = grant.kept();

            let expected = crate::proto::admin::GrantPermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                password: String::new(),
                expiry,
                second_factor: kept_factor,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("GrantPermission", &kept.encode_to_vec());
        }
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::revoke_permission_request::SecondFactor::TotpCode(
                    "654321".to_owned(),
                )),
                Some(crate::proto::admin::revoke_permission_request::SecondFactor::TotpCode(
                    String::new(),
                )),
            ),
            (
                Some(crate::proto::admin::revoke_permission_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::revoke_permission_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let revoke = crate::proto::admin::RevokePermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                password: "hunter2!".to_owned(),
                second_factor,
            };

            let kept = revoke.kept();

            let expected = crate::proto::admin::RevokePermissionRequest {
                public_id: public_id.to_owned(),
                method: path.to_owned(),
                password: String::new(),
                second_factor: kept_factor,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("RevokePermission", &kept.encode_to_vec());
        }
        let list = crate::proto::admin::ListPermissionsRequest {
            public_id: public_id.to_owned(),
            after: Some(7),
        };
        assert!(list.kept() == list, "a list asks nothing secret");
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
                Some(crate::proto::admin::finish_add_passkey_request::SecondFactor::TotpCode(
                    "123456".to_owned(),
                )),
                Some(crate::proto::admin::finish_add_passkey_request::SecondFactor::TotpCode(
                    String::new(),
                )),
            ),
            (
                Some(crate::proto::admin::finish_add_passkey_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::finish_add_passkey_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let finish = crate::proto::admin::FinishAddPasskeyRequest {
                name: "Laptop".to_owned(),
                challenge: challenge.clone(),
                client_data_json: client_data_json.clone(),
                attestation_object: attestation_object.clone(),
                password: "hunter2!".to_owned(),
                second_factor,
            };

            let kept = finish.kept();

            let expected = crate::proto::admin::FinishAddPasskeyRequest {
                name: "Laptop".to_owned(),
                challenge: challenge.clone(),
                client_data_json: client_data_json.clone(),
                attestation_object: attestation_object.clone(),
                password: String::new(),
                second_factor: kept_factor,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("FinishAddPasskey", &kept.encode_to_vec());
        }
        for (second_factor, kept_factor) in [
            (None, None),
            (
                Some(crate::proto::admin::remove_passkey_request::SecondFactor::TotpCode(
                    "654321".to_owned(),
                )),
                Some(crate::proto::admin::remove_passkey_request::SecondFactor::TotpCode(
                    String::new(),
                )),
            ),
            (
                Some(crate::proto::admin::remove_passkey_request::SecondFactor::RecoveryCode(
                    "ABCD-EFGH-IJKL-MNOP".to_owned(),
                )),
                Some(crate::proto::admin::remove_passkey_request::SecondFactor::RecoveryCode(
                    String::new(),
                )),
            ),
        ] {
            let remove = crate::proto::admin::RemovePasskeyRequest {
                credential_id: vec![9; 16],
                password: "hunter2!".to_owned(),
                second_factor,
            };

            let kept = remove.kept();

            let expected = crate::proto::admin::RemovePasskeyRequest {
                credential_id: vec![9; 16],
                password: String::new(),
                second_factor: kept_factor,
            };
            assert!(kept == expected, "the kept request is the one expected");
            holds_no_secret("RemovePasskey", &kept.encode_to_vec());
        }
    }
}
