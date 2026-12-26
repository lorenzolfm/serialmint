pub const DOMAIN: &str = database::queries::admin_logs::SERVICE;

const INVALID_FIELD: &str = "INVALID_FIELD";

const FORBIDDEN: &str = "FORBIDDEN";

const NOT_AN_OUTBOX_ADDRESS: &str = "NOT_AN_OUTBOX_ADDRESS";

const FIELD: &str = "field";

const PERMISSION: &str = "permission";

const OUTBOX_ADDRESSES: &str = "outbox_addresses";

const OUTBOX_ADDRESSES_SEPARATOR: &str = ",";

const ADDRESS_FIELD: &str = "address";

macro_rules! refusals {
    ($($refusal:ident, $reason:literal, $code:ident, $field:expr, $message:ident;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Refusal {
            $($refusal,)+
        }

        impl Refusal {
            const ALL: &[Self] = &[$(Self::$refusal,)+];

            const fn reason(self) -> &'static str {
                match self {
                    $(Self::$refusal => $reason,)+
                }
            }

            const fn code(self) -> tonic::Code {
                match self {
                    $(Self::$refusal => tonic::Code::$code,)+
                }
            }

            const fn field(self) -> Option<&'static str> {
                match self {
                    $(Self::$refusal => $field,)+
                }
            }

            const fn message(self) -> &'static str {
                match self {
                    $(Self::$refusal => crate::grpc::admin::$message,)+
                }
            }
        }
    };
}

refusals! {
    NoSession, "NO_SESSION", Unauthenticated, None, NO_SESSION;
    MustChangePassword, "MUST_CHANGE_PASSWORD", PermissionDenied, None, MUST_CHANGE;
    LockedOut, "LOCKED_OUT", PermissionDenied, None, LOCKED_OUT;
    ChangedMeanwhile, "CHANGED_MEANWHILE", Aborted, None, CHANGED_MEANWHILE;
    TotpOn, "TOTP_ON", FailedPrecondition, None, TOTP_ON;
    TotpOff, "TOTP_OFF", FailedPrecondition, None, TOTP_OFF;
    NoTotpEnrolment, "NO_TOTP_ENROLMENT", FailedPrecondition, None, NO_ENROLMENT;
    TotpEnrolmentExpired, "TOTP_ENROLMENT_EXPIRED", FailedPrecondition, None, EXPIRED;
    NoAdmin, "NO_ADMIN", NotFound, Some("public_id"), NO_ADMIN;
    NoActiveAdmin, "NO_ACTIVE_ADMIN", NotFound, Some("public_id"), NO_ACTIVE_ADMIN;
    GrantToOneself, "GRANT_TO_ONESELF", InvalidArgument, Some("public_id"), TO_ONESELF;
    RevokeOfOneself, "REVOKE_OF_ONESELF", InvalidArgument, Some("public_id"), OF_ONESELF;
    AlreadyGranted, "ALREADY_GRANTED", AlreadyExists, None, ALREADY_GRANTED;
    NoLiveGrant, "NO_LIVE_GRANT", NotFound, None, NO_LIVE_GRANT;
    PasskeysFull, "PASSKEYS_FULL", FailedPrecondition, None, PASSKEYS_FULL;
    NoChallenge, "NO_CHALLENGE", FailedPrecondition, Some("challenge"), NO_CHALLENGE;
    ChallengeExpired, "CHALLENGE_EXPIRED", FailedPrecondition, Some("challenge"), CHALLENGE_EXPIRED;
    PasskeyNameTaken, "PASSKEY_NAME_TAKEN", AlreadyExists, Some("name"), NAME_TAKEN;
    CredentialTaken, "CREDENTIAL_TAKEN", AlreadyExists, None, CREDENTIAL_TAKEN;
    NoPasskey, "NO_PASSKEY", NotFound, Some("credential_id"), NO_PASSKEY;
    NoLivePasskey, "NO_LIVE_PASSKEY", FailedPrecondition, None, NO_LIVE_PASSKEY;
    NoStepUpChallenge, "NO_STEP_UP_CHALLENGE", FailedPrecondition, Some("passkey"),
        NO_STEP_UP_CHALLENGE;
    StepUpExpired, "STEP_UP_EXPIRED", FailedPrecondition, Some("passkey"), STEP_UP_EXPIRED;
    NotACronKey, "NOT_A_CRON_KEY", InvalidArgument, Some("key"), NOT_A_CRON_KEY;
    NoCron, "NO_CRON", NotFound, Some("key"), NO_CRON;
    NoActiveKeyset, "NO_ACTIVE_KEYSET", FailedPrecondition, Some("unit"), NO_ACTIVE_KEYSET;
    ActiveKeysetChanged, "ACTIVE_KEYSET_CHANGED", FailedPrecondition,
        Some("expected_active_keyset_id"), ACTIVE_KEYSET_CHANGED;
    DerivationIndexExhausted, "DERIVATION_INDEX_EXHAUSTED", ResourceExhausted, Some("unit"),
        DERIVATION_INDEX_EXHAUSTED;
    NoDeadMessage, "NO_DEAD_MESSAGE", NotFound, Some("id"), NO_DEAD_MESSAGE;
    DeadMessageExpired, "DEAD_MESSAGE_EXPIRED", FailedPrecondition, Some("id"),
        DEAD_MESSAGE_EXPIRED;
    MessageNotDead, "MESSAGE_NOT_DEAD", FailedPrecondition, Some("id"), MESSAGE_NOT_DEAD;
    MessageHasPendingMelt, "MESSAGE_HAS_PENDING_MELT", FailedPrecondition, Some("id"),
        MESSAGE_HAS_PENDING_MELT;
    NoMeltQuote, "NO_MELT_QUOTE", NotFound, None, NO_MELT_QUOTE;
    MeltPaymentHashMismatch, "MELT_PAYMENT_HASH_MISMATCH", FailedPrecondition,
        Some("expected_payment_hash"), MELT_PAYMENT_HASH_MISMATCH;
    MeltAlreadyPaid, "MELT_ALREADY_PAID", FailedPrecondition, None, MELT_ALREADY_PAID;
    MeltNotPending, "MELT_NOT_PENDING", FailedPrecondition, None, MELT_NOT_PENDING;
    MeltPreimageMismatch, "MELT_PREIMAGE_MISMATCH", InvalidArgument,
        Some("resolution.settle.preimage"), MELT_PREIMAGE_MISMATCH;
    MeltDispatchInProgress, "MELT_DISPATCH_IN_PROGRESS", FailedPrecondition, Some("id"),
        MELT_DISPATCH_IN_PROGRESS;
    MeltAttemptChanged, "MELT_ATTEMPT_CHANGED", FailedPrecondition, None, MELT_ATTEMPT_CHANGED;
    McpTokenNameTaken, "MCP_TOKEN_NAME_TAKEN", AlreadyExists, Some("name"), MCP_TOKEN_NAME_TAKEN;
    NoMcpToken, "NO_MCP_TOKEN", NotFound, Some("public_id"), NO_MCP_TOKEN;
    McpTokenRevoked, "MCP_TOKEN_REVOKED", FailedPrecondition, Some("public_id"), MCP_TOKEN_REVOKED;
    NoControlChange, "NO_CONTROL_CHANGE", InvalidArgument, None, NO_CONTROL_CHANGE;
}

impl Refusal {
    #[must_use]
    pub fn status(self) -> tonic::Status {
        let field = self.field().map(|field| (FIELD, field.to_owned()));
        detailed(self.code(), self.message(), self.reason(), field)
    }

    fn of_reason(reason: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|refusal| refusal.reason() == reason)
    }
}

#[must_use]
pub fn invalid_field(field: &str, message: &str) -> tonic::Status {
    let named = [(FIELD, field.to_owned())];
    detailed(tonic::Code::InvalidArgument, message, INVALID_FIELD, named)
}

#[must_use]
pub fn forbidden(permission: features::admin_permissions::Permission) -> tonic::Status {
    let missing = [(PERMISSION, permission.path())];
    let message = crate::grpc::admin::FORBIDDEN;
    detailed(tonic::Code::PermissionDenied, message, FORBIDDEN, missing)
}

#[must_use]
pub fn not_an_outbox_address(handled: &[features::outbox::Address]) -> tonic::Status {
    let handled: Vec<_> = handled.iter().map(|address| address.get()).collect();
    let known = [
        (FIELD, ADDRESS_FIELD.to_owned()),
        (OUTBOX_ADDRESSES, handled.join(OUTBOX_ADDRESSES_SEPARATOR)),
    ];
    let message = crate::grpc::admin::NOT_AN_OUTBOX_ADDRESS;
    detailed(tonic::Code::InvalidArgument, message, NOT_AN_OUTBOX_ADDRESS, known)
}

fn detailed(
    code: tonic::Code,
    message: &str,
    reason: &str,
    metadata: impl IntoIterator<Item = (&'static str, String)>,
) -> tonic::Status {
    let metadata: std::collections::HashMap<_, _> =
        metadata.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
    let details = tonic_types::ErrorDetails::with_error_info(reason, DOMAIN, metadata);
    <tonic::Status as tonic_types::StatusExt>::with_error_details(code, message, details)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    InvalidField(String),
    Forbidden(features::admin_permissions::Permission),
    NotAnOutboxAddress { handled: Vec<String> },
    Refused(Refusal),
}

impl Detail {
    #[must_use]
    pub fn of(status: &tonic::Status) -> Option<Self> {
        let info = tonic_types::StatusExt::get_details_error_info(status)?;
        if info.domain != DOMAIN {
            return None;
        }
        match info.reason.as_str() {
            INVALID_FIELD => info.metadata.get(FIELD).cloned().map(Self::InvalidField),
            FORBIDDEN => {
                let path = info.metadata.get(PERMISSION)?;
                features::admin_permissions::Permission::from_path(path).ok().map(Self::Forbidden)
            },
            NOT_AN_OUTBOX_ADDRESS => {
                let handled = info.metadata.get(OUTBOX_ADDRESSES)?;
                let handled = handled.split(OUTBOX_ADDRESSES_SEPARATOR);
                let handled =
                    handled.filter(|address| !address.is_empty()).map(str::to_owned).collect();
                Some(Self::NotAnOutboxAddress { handled })
            },
            reason => Refusal::of_reason(reason).map(Self::Refused),
        }
    }

    #[must_use]
    pub fn field(&self) -> Option<&str> {
        match self {
            Self::InvalidField(field) => Some(field),
            Self::Forbidden(_) => None,
            Self::NotAnOutboxAddress { .. } => Some(ADDRESS_FIELD),
            Self::Refused(refusal) => refusal.field(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_refusal_is_read_back_by_a_unique_reason_and_its_message_names_its_field() {
        let mut reasons = std::collections::HashSet::new();
        for refusal in crate::grpc::admin::refusal::Refusal::ALL.iter().copied() {
            let reason = refusal.reason();
            assert!(reasons.insert(reason), "{reason}");
            assert!(reason.len() <= 63, "{reason}");
            assert!(reason.bytes().all(|byte| byte.is_ascii_uppercase() || byte == b'_'));

            let read = crate::grpc::admin::refusal::Detail::of(&refusal.status());
            assert_eq!(read, Some(crate::grpc::admin::refusal::Detail::Refused(refusal)));

            let Some(field) = refusal.field() else { continue };
            let (named, _) = refusal.message().split_once(": ").unwrap();
            assert_eq!(field.rsplit('.').next(), Some(named), "{reason}");
        }
    }

    #[test]
    fn details_of_another_domain_or_reason_or_without_their_metadata_are_not_read() {
        let status = |reason: &str, domain: &str, metadata: &[(&str, &str)]| {
            let metadata = metadata.iter().map(|(key, value)| ((*key).into(), (*value).into()));
            let metadata: std::collections::HashMap<String, String> = metadata.collect();
            let details = tonic_types::ErrorDetails::with_error_info(reason, domain, metadata);
            <tonic::Status as tonic_types::StatusExt>::with_error_details(
                tonic::Code::InvalidArgument,
                "refused",
                details,
            )
        };
        let domain = crate::grpc::admin::refusal::DOMAIN;
        let garbage = tonic::Status::with_details(
            tonic::Code::InvalidArgument,
            "refused",
            vec![0xff; 16].into(),
        );
        for unread in [
            tonic::Status::invalid_argument("refused"),
            garbage,
            status("NO_SESSION", "other.example", &[]),
            status("A_REASON_OF_A_NEWER_SERVER", domain, &[("field", "id")]),
            status("INVALID_FIELD", domain, &[]),
            status("FORBIDDEN", domain, &[]),
            status("FORBIDDEN", domain, &[("permission", "/other.Service/ListKeysets")]),
            status("NOT_AN_OUTBOX_ADDRESS", domain, &[]),
        ] {
            assert_eq!(crate::grpc::admin::refusal::Detail::of(&unread), None, "{unread:?}");
        }
    }
}
