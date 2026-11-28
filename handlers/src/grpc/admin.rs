pub mod floor;
mod kept;

use tracing::Instrument as _;

pub const REFUSED: &str =
    "the email, the password or the second factor is wrong, or the admin can't sign in now";

pub const FRESH_REFUSED: &str = "the password or the second factor is wrong";

pub const NO_SESSION: &str = "no session: sign in";

pub const MUST_CHANGE: &str = "the password is the one the admin was made with: change it first";

pub const LOCKED_OUT: &str = "the admin is locked out after failed sign-ins: try again later";

pub const CHANGED_MEANWHILE: &str =
    "the admin's password or second factor changed during the request: try again";

pub const TOTP_ON: &str = "TOTP is on: remove it to enrol again";

pub const TOTP_OFF: &str = "TOTP is off";

pub const NO_ENROLMENT: &str = "no TOTP enrolment is pending: enrol first";

pub const EXPIRED: &str = "the TOTP enrolment expired: enrol again";

pub const BEARER: &str = "Bearer ";

pub const STREAMS_PER_CONNECTION_MAX: std::num::NonZeroU32 = std::num::NonZeroU32::new(32).unwrap();

pub const FORBIDDEN: &str = "the admin holds no live grant of this RPC";

pub const NO_ADMIN: &str = "public_id: no admin has it";

pub const NO_ACTIVE_ADMIN: &str = "public_id: no active admin has it";

pub const TO_ONESELF: &str = "public_id: no admin grants to themselves";

pub const ALREADY_GRANTED: &str = "the admin holds a live grant of that RPC already";

pub const NO_LIVE_GRANT: &str = "the admin holds no live grant of that RPC";

pub const PASSKEYS_FULL: &str = "the admin has as many live passkeys as it may: remove one first";

pub const NO_CHALLENGE: &str =
    "challenge: none of the admin's is pending to add a passkey: begin again";

pub const CHALLENGE_EXPIRED: &str = "challenge: it expired: begin again";

pub const NAME_TAKEN: &str = "name: a live passkey of the admin has it";

pub const CREDENTIAL_TAKEN: &str = "the authenticator's credential is a live passkey already";

pub const NO_PASSKEY: &str = "credential_id: no live passkey of the admin has it";

pub const PASSKEY_REFUSED: &str = "the passkey is wrong, or its admin can't sign in now";

pub const NO_LIVE_PASSKEY: &str = "the admin has no live passkey to step up with: add one first";

pub const WRONG_PASSKEY: &str = "passkey: the assertion isn't of a live passkey of the admin";

pub const NO_STEP_UP_CHALLENGE: &str =
    "passkey: none of the admin's challenges is pending to step up: begin again";

pub const STEP_UP_EXPIRED: &str = "passkey: the challenge to step up expired: begin again";

pub const NOT_A_CRON_KEY: &str = "key: a cron's key is lowercase words joined by '-'";

pub const NO_CRON: &str = "key: the scheduler runs no cron of that key";

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a u32 to a u128 that widens, and back once the assert shows the life fits"
)]
const CHALLENGE_TIMEOUT_MILLISECONDS: u32 = {
    let life = features::admin_passkeys::CHALLENGE_LIFE.as_millis();
    assert!(life <= u32::MAX as u128, "a challenge lives minutes, not 49 days");
    life as u32
};

pub(crate) trait Called {
    const RPC: features::admin_permissions::Rpc;
}

include!(concat!(env!("OUT_DIR"), "/admin_requests.rs"));

pub struct AdminState<S: features::cron::Schedule> {
    pub database: database::Pool,
    pub cipher: std::sync::Arc<seal::Cipher>,
    pub indexes: std::sync::Arc<blind_index::Indexes>,
    pub hasher: std::sync::Arc<password::Hasher>,
    pub error_floor: crate::grpc::admin::floor::ErrorFloor,
    pub trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    pub relying_party: std::sync::Arc<webauthn::RelyingParty>,
    pub schedule: std::sync::Arc<S>,
}

impl<S: features::cron::Schedule> Clone for AdminState<S> {
    fn clone(&self) -> Self {
        Self {
            database: self.database.clone(),
            cipher: std::sync::Arc::clone(&self.cipher),
            indexes: std::sync::Arc::clone(&self.indexes),
            hasher: std::sync::Arc::clone(&self.hasher),
            error_floor: self.error_floor,
            trusted_proxies: std::sync::Arc::clone(&self.trusted_proxies),
            relying_party: std::sync::Arc::clone(&self.relying_party),
            schedule: std::sync::Arc::clone(&self.schedule),
        }
    }
}

#[derive(Clone, Copy)]
pub struct PeerAddress(pub std::net::IpAddr);

struct Admin<S: features::cron::Schedule>(AdminState<S>);

fn client_address<T>(
    request: &tonic::Request<T>,
    trusted: &features::forwarded::TrustedProxies,
) -> Result<database::queries::admin_user_auth_attempts::ClientAddress, tonic::Status> {
    let Some(PeerAddress(peer)) = request.extensions().get::<PeerAddress>().copied() else {
        tracing::error!("an admin's request came on no TCP connection");
        return Err(tonic::Status::internal("the request failed"));
    };
    let lines = request.metadata().get_all(features::forwarded::HEADER).into_iter();
    let lines = lines.map(tonic::metadata::MetadataValue::as_bytes);
    let client = features::forwarded::client_address(peer, lines, trusted);
    Ok(database::queries::admin_user_auth_attempts::ClientAddress::from(client))
}

fn no_session() -> tonic::Status {
    tonic::Status::unauthenticated(NO_SESSION)
}

fn session_status(error: &features::admin_sessions::Error) -> tonic::Status {
    match error {
        features::admin_sessions::Error::Database(error) => crate::grpc::database_status(error),
        features::admin_sessions::Error::Busy(_) => {
            tonic::Status::unavailable("every password check is in use: try again")
        },
        features::admin_sessions::Error::Hash(_)
        | features::admin_sessions::Error::HashCancelled(_)
        | features::admin_sessions::Error::Verify(_)
        | features::admin_sessions::Error::NoRandomness(_)
        | features::admin_sessions::Error::Generate(_)
        | features::admin_sessions::Error::Seal(_)
        | features::admin_sessions::Error::Open(_) => {
            tracing::error!(%error, "an admin's request failed");
            tonic::Status::internal("the request failed")
        },
    }
}

fn invalid(field: &str, error: &dyn std::fmt::Display) -> tonic::Status {
    tonic::Status::invalid_argument(format!("{field}: {error}"))
}

enum Given {
    Nothing,
    TotpCode(String),
    RecoveryCode(String),
}

impl From<crate::grpc::whole::admin::sign_in_request::SecondFactor> for Given {
    fn from(given: crate::grpc::whole::admin::sign_in_request::SecondFactor) -> Self {
        match given {
            crate::grpc::whole::admin::sign_in_request::SecondFactor::TotpCode(code) => {
                Self::TotpCode(code)
            },
            crate::grpc::whole::admin::sign_in_request::SecondFactor::RecoveryCode(code) => {
                Self::RecoveryCode(code)
            },
            crate::grpc::whole::admin::sign_in_request::SecondFactor::None(()) => Self::Nothing,
        }
    }
}

impl From<crate::grpc::whole::admin::change_password_request::SecondFactor> for Given {
    fn from(given: crate::grpc::whole::admin::change_password_request::SecondFactor) -> Self {
        match given {
            crate::grpc::whole::admin::change_password_request::SecondFactor::TotpCode(code) => {
                Self::TotpCode(code)
            },
            crate::grpc::whole::admin::change_password_request::SecondFactor::RecoveryCode(
                code,
            ) => Self::RecoveryCode(code),
            crate::grpc::whole::admin::change_password_request::SecondFactor::None(()) => {
                Self::Nothing
            },
        }
    }
}

impl From<crate::grpc::whole::admin::password_proof::SecondFactor> for Given {
    fn from(given: crate::grpc::whole::admin::password_proof::SecondFactor) -> Self {
        match given {
            crate::grpc::whole::admin::password_proof::SecondFactor::TotpCode(code) => {
                Self::TotpCode(code)
            },
            crate::grpc::whole::admin::password_proof::SecondFactor::RecoveryCode(code) => {
                Self::RecoveryCode(code)
            },
            crate::grpc::whole::admin::password_proof::SecondFactor::None(()) => Self::Nothing,
        }
    }
}

fn offered(given: Given) -> Result<features::admin_totp::Offered, tonic::Status> {
    match given {
        Given::Nothing => Ok(features::admin_totp::Offered::Nothing),
        Given::TotpCode(text) => totp_code(text).map(features::admin_totp::Offered::Totp),
        Given::RecoveryCode(text) => {
            let text = zeroize::Zeroizing::new(text);
            let code = totp::RecoveryCode::from_text(&text)
                .map_err(|error| invalid("recovery_code", &error))?;
            Ok(features::admin_totp::Offered::RecoveryCode(code))
        },
    }
}

fn totp_code(text: String) -> Result<totp::Code, tonic::Status> {
    let text = zeroize::Zeroizing::new(text);
    totp::Code::from_text(&text).map_err(|error| invalid("totp_code", &error))
}

fn password_of(field: &str, text: String) -> Result<password::Password, tonic::Status> {
    password::Password::try_from(text).map_err(|error| invalid(field, &error))
}

fn asserted_of(
    assertion: crate::grpc::whole::admin::PasskeyAssertion,
) -> Result<features::admin_passkeys::Asserted, tonic::Status> {
    let crate::grpc::whole::admin::PasskeyAssertion {
        challenge,
        credential_id,
        client_data_json,
        authenticator_data,
        signature,
        user_handle,
    } = assertion;
    let challenge = webauthn::Challenge::from_bytes(&challenge)
        .map_err(|error| invalid("passkey.challenge", &error))?;
    let credential_id = webauthn::CredentialId::from_bytes(&credential_id)
        .map_err(|error| invalid("passkey.credential_id", &error))?;
    Ok(features::admin_passkeys::Asserted {
        challenge,
        credential_id,
        client_data_json,
        authenticator_data,
        signature,
        user_handle,
    })
}

fn proof_of(
    proof: crate::grpc::whole::admin::StepUpProof,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<features::admin_step_up::Proof, tonic::Status> {
    let crate::grpc::whole::admin::StepUpProof { by } = proof;
    match by {
        crate::grpc::whole::admin::step_up_proof::By::Password(
            crate::grpc::whole::admin::PasswordProof { password, second_factor },
        ) => {
            let password = password_of("password", password)?;
            let offered = offered(second_factor.into())?;
            let credentials =
                features::admin_step_up::Credentials { password, offered, client_address };
            Ok(features::admin_step_up::Proof::Password(credentials))
        },
        crate::grpc::whole::admin::step_up_proof::By::Passkey(assertion) => {
            let asserted = asserted_of(assertion)?;
            let proof = features::admin_step_up::PasskeyProof { asserted, client_address };
            Ok(features::admin_step_up::Proof::Passkey(proof))
        },
    }
}

fn refused_status(refused: features::admin_step_up::Refused) -> tonic::Status {
    match refused {
        features::admin_step_up::Refused::NoSession => no_session(),
        features::admin_step_up::Refused::MustChangePassword => {
            tonic::Status::permission_denied(MUST_CHANGE)
        },
        features::admin_step_up::Refused::LockedOut => tonic::Status::permission_denied(LOCKED_OUT),
        features::admin_step_up::Refused::WrongCredentials => {
            tonic::Status::permission_denied(FRESH_REFUSED)
        },
        features::admin_step_up::Refused::WrongPasskey => {
            tonic::Status::permission_denied(WRONG_PASSKEY)
        },
        features::admin_step_up::Refused::NoChallenge => {
            tonic::Status::failed_precondition(NO_STEP_UP_CHALLENGE)
        },
        features::admin_step_up::Refused::ChallengeExpired => {
            tonic::Status::failed_precondition(STEP_UP_EXPIRED)
        },
        features::admin_step_up::Refused::ChangedMeanwhile => {
            tonic::Status::aborted(CHANGED_MEANWHILE)
        },
    }
}

fn permission_refused_status(refused: features::admin_permissions::Refused) -> tonic::Status {
    match refused {
        features::admin_permissions::Refused::StepUp(refused) => refused_status(refused),
        features::admin_permissions::Refused::Forbidden => {
            tonic::Status::permission_denied(FORBIDDEN)
        },
    }
}

fn permission_of(method: &str) -> Result<features::admin_permissions::Permission, tonic::Status> {
    features::admin_permissions::Permission::from_path(method)
        .map_err(|error| invalid("method", &error))
}

const NANOSECONDS_PER_MICROSECOND: u32 = 1_000;

const NANOSECONDS_PER_SECOND: u32 = 1_000_000_000;

fn timestamp(at: time::OffsetDateTime) -> prost_types::Timestamp {
    #[expect(clippy::expect_used, reason = "a second has fewer nanoseconds than an i32 holds")]
    let nanoseconds = i32::try_from(at.nanosecond()).expect("below 10^9");
    prost_types::Timestamp { seconds: at.unix_timestamp(), nanos: nanoseconds }
}

const _: () =
    assert!(database::queries::cron_runs::INTERVAL_MAX.as_secs() <= i64::MAX.unsigned_abs());

const _: () =
    assert!(database::queries::cron_runs::TIMEOUT_MAX.as_secs() <= i64::MAX.unsigned_abs());

impl<S: features::cron::Schedule> Admin<S> {
    async fn open_log<Q: kept::Kept>(
        &self,
        request: &tonic::Request<Q>,
        token: Option<&features::admin_sessions::Token>,
    ) -> Result<features::admin_logs::Opened, tonic::Status> {
        let method = const { Q::RPC.method() };
        let body = request.get_ref().kept().encode_to_vec();
        let trace_id = telemetry::trace_id().and_then(database::queries::admin_logs::TraceId::new);
        let AdminState { database, cipher, .. } = &self.0;
        let call = features::admin_logs::Call { token, method, body: &body, trace_id };
        features::admin_logs::open(database, &**cipher, call).await.map_err(|error| match error {
            features::admin_logs::Error::Database(error) => crate::grpc::database_status(&error),
            features::admin_logs::Error::Seal(_) => {
                tracing::error!(%error, "an admin's request wasn't logged");
                tonic::Status::internal("the request failed")
            },
        })
    }

    async fn answer_log<R>(
        &self,
        opened: features::admin_logs::Opened,
        result: Result<R, tonic::Status>,
    ) -> Result<R, tonic::Status> {
        let code =
            logged_code(result.as_ref().map_or_else(tonic::Status::code, |_| tonic::Code::Ok));
        let AdminState { database, .. } = &self.0;
        if let Err(error) = features::admin_logs::answer(database, opened, code).await {
            tracing::error!(%error, "an admin's request ran and its log has no code");
        }
        result
    }
}

const fn logged_code(code: tonic::Code) -> database::queries::admin_logs::Code {
    match code {
        tonic::Code::Ok => database::queries::admin_logs::Code::Ok,
        tonic::Code::Cancelled => database::queries::admin_logs::Code::Cancelled,
        tonic::Code::Unknown => database::queries::admin_logs::Code::Unknown,
        tonic::Code::InvalidArgument => database::queries::admin_logs::Code::InvalidArgument,
        tonic::Code::DeadlineExceeded => database::queries::admin_logs::Code::DeadlineExceeded,
        tonic::Code::NotFound => database::queries::admin_logs::Code::NotFound,
        tonic::Code::AlreadyExists => database::queries::admin_logs::Code::AlreadyExists,
        tonic::Code::PermissionDenied => database::queries::admin_logs::Code::PermissionDenied,
        tonic::Code::ResourceExhausted => database::queries::admin_logs::Code::ResourceExhausted,
        tonic::Code::FailedPrecondition => database::queries::admin_logs::Code::FailedPrecondition,
        tonic::Code::Aborted => database::queries::admin_logs::Code::Aborted,
        tonic::Code::OutOfRange => database::queries::admin_logs::Code::OutOfRange,
        tonic::Code::Unimplemented => database::queries::admin_logs::Code::Unimplemented,
        tonic::Code::Internal => database::queries::admin_logs::Code::Internal,
        tonic::Code::Unavailable => database::queries::admin_logs::Code::Unavailable,
        tonic::Code::DataLoss => database::queries::admin_logs::Code::DataLoss,
        tonic::Code::Unauthenticated => database::queries::admin_logs::Code::Unauthenticated,
    }
}

struct Logged<S: features::cron::Schedule> {
    admin: std::sync::Arc<Admin<S>>,
    calls: tokio_util::task::TaskTracker,
}

impl<S: features::cron::Schedule + 'static> Logged<S> {
    async fn run<R: Send + 'static>(
        &self,
        call: impl Future<Output = Result<R, tonic::Status>> + Send + 'static,
    ) -> Result<R, tonic::Status> {
        let spawned = self.calls.spawn(call.instrument(tracing::Span::current()));
        let answered = async {
            match spawned.await {
                Ok(answered) => answered,
                Err(error) => {
                    tracing::error!(%error, "an admin's request failed");
                    Err(tonic::Status::internal("the request failed"))
                },
            }
        };
        self.admin.0.error_floor.hold_errors(answered).await
    }

    async fn without_session<Q, R, Handler, Handled>(
        &self,
        request: tonic::Request<Q>,
        handler: Handler,
    ) -> Result<R, tonic::Status>
    where
        Q: kept::Kept + crate::grpc::whole::Whole + 'static,
        R: Send + 'static,
        Handler:
            FnOnce(std::sync::Arc<Admin<S>>, tonic::Request<Q::Whole>) -> Handled + Send + 'static,
        Handled: Future<Output = Result<R, tonic::Status>> + Send,
    {
        const {
            assert!(
                matches!(Q::RPC.access(), features::admin_permissions::Access::SelfService),
                "an RPC called without a session is one every admin may call"
            );
        };
        let admin = std::sync::Arc::clone(&self.admin);
        self.run(async move {
            let opened = admin.open_log(&request, None).await?;
            let answer = match crate::grpc::whole::request(request) {
                Ok(request) => handler(std::sync::Arc::clone(&admin), request).await,
                Err(status) => Err(status),
            };
            admin.answer_log(opened, answer).await
        })
        .await
    }

    async fn with_session<Q, R, Handler, Handled>(
        &self,
        request: tonic::Request<Q>,
        handler: Handler,
    ) -> Result<R, tonic::Status>
    where
        Q: kept::Kept + crate::grpc::whole::Whole + 'static,
        R: Send + 'static,
        Handler: FnOnce(
                std::sync::Arc<Admin<S>>,
                features::admin_sessions::Token,
                tonic::Request<Q::Whole>,
            ) -> Handled
            + Send
            + 'static,
        Handled: Future<Output = Result<R, tonic::Status>> + Send,
    {
        let admin = std::sync::Arc::clone(&self.admin);
        self.run(async move {
            let token = request
                .metadata()
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .and_then(|text| text.strip_prefix(BEARER))
                .and_then(|token| features::admin_sessions::Token::from_text(token).ok())
                .ok_or_else(no_session);
            let opened = admin.open_log(&request, token.as_ref().ok()).await?;
            let answer = async {
                let token = token?;
                if let Some(permission) = features::admin_permissions::Permission::from_rpc(Q::RPC)
                {
                    let AdminState { database, .. } = &admin.0;
                    let checked = features::admin_permissions::check(database, &token, permission)
                        .await
                        .map_err(|error| session_status(&error))?;
                    match checked {
                        features::admin_permissions::Check::Permitted => {},
                        features::admin_permissions::Check::Forbidden => {
                            return Err(tonic::Status::permission_denied(FORBIDDEN));
                        },
                        features::admin_permissions::Check::NoSession => {
                            return Err(no_session());
                        },
                        features::admin_permissions::Check::MustChangePassword => {
                            return Err(tonic::Status::permission_denied(MUST_CHANGE));
                        },
                    }
                }
                let request = crate::grpc::whole::request(request)?;
                handler(std::sync::Arc::clone(&admin), token, request).await
            };
            let answer = answer.await;
            admin.answer_log(opened, answer).await
        })
        .await
    }
}

#[tonic::async_trait]
impl<S: features::cron::Schedule + 'static> crate::proto::admin::admin_service_server::AdminService
    for Logged<S>
{
    async fn sign_in(
        &self,
        request: tonic::Request<crate::proto::admin::SignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignInResponse>, tonic::Status> {
        self.without_session(request, |admin, request| async move {
            let AdminState { database, cipher, indexes, hasher, trusted_proxies, .. } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::SignInRequest { email, password, second_factor } =
                request.into_inner();
            let password = password_of("password", password)?;
            let email = features::admins::Email::try_from(email)
                .map_err(|error| invalid("email", &error))?;
            let offered = offered(second_factor.into())?;
            let outcome = features::admin_sessions::sign_in(
                database,
                hasher,
                &**cipher,
                indexes,
                &email,
                password,
                offered,
                client_address,
            )
            .await
            .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_sessions::SignInOutcome::SignedIn(signed_in) => {
                    let features::admin_sessions::SignedIn { token, password_must_change } =
                        signed_in;
                    Ok(tonic::Response::new(crate::proto::admin::SignInResponse {
                        session_token: token.to_text().as_str().to_owned(),
                        password_must_change,
                    }))
                },
                features::admin_sessions::SignInOutcome::Refused => {
                    Err(tonic::Status::unauthenticated(REFUSED))
                },
            }
        })
        .await
    }

    async fn sign_out(
        &self,
        request: tonic::Request<crate::proto::admin::SignOutRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignOutResponse>, tonic::Status> {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, .. } = &admin.0;
            let outcome = features::admin_sessions::sign_out(database, &token)
                .await
                .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_sessions::SignOutOutcome::SignedOut => {
                    Ok(tonic::Response::new(crate::proto::admin::SignOutResponse {}))
                },
                features::admin_sessions::SignOutOutcome::NoSession => Err(no_session()),
            }
        })
        .await
    }

    async fn change_password(
        &self,
        request: tonic::Request<crate::proto::admin::ChangePasswordRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ChangePasswordResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState { database, cipher, indexes, hasher, trusted_proxies, .. } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::ChangePasswordRequest {
                current_password,
                new_password,
                second_factor,
            } = request.into_inner();
            let current = password_of("current_password", current_password)?;
            let new = password::Password::chosen(new_password)
                .map_err(|error| invalid("new_password", &error))?;
            let offered = offered(second_factor.into())?;
            let outcome = features::admin_sessions::change_password(
                database,
                hasher,
                &**cipher,
                indexes,
                &token,
                current,
                offered,
                new,
                client_address,
            )
            .await
            .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_sessions::ChangePasswordOutcome::Changed => {
                    Ok(tonic::Response::new(crate::proto::admin::ChangePasswordResponse {}))
                },
                features::admin_sessions::ChangePasswordOutcome::NoSession => Err(no_session()),
                features::admin_sessions::ChangePasswordOutcome::WrongPassword => {
                    Err(tonic::Status::permission_denied(FRESH_REFUSED))
                },
                features::admin_sessions::ChangePasswordOutcome::SamePassword => {
                    Err(tonic::Status::invalid_argument("new_password: the current password"))
                },
                features::admin_sessions::ChangePasswordOutcome::LockedOut => {
                    Err(tonic::Status::permission_denied(LOCKED_OUT))
                },
                features::admin_sessions::ChangePasswordOutcome::ChangedMeanwhile => {
                    Err(tonic::Status::aborted(CHANGED_MEANWHILE))
                },
            }
        })
        .await
    }

    async fn who_am_i(
        &self,
        request: tonic::Request<crate::proto::admin::WhoAmIRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::WhoAmIResponse>, tonic::Status> {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, .. } = &admin.0;
            let outcome = features::admin_sessions::authenticate(database, &token)
                .await
                .map_err(|error| session_status(&error))?;
            let session = match outcome {
                features::admin_sessions::AuthenticateOutcome::Full(session) => session,
                features::admin_sessions::AuthenticateOutcome::MustChangePassword => {
                    return Err(tonic::Status::permission_denied(MUST_CHANGE));
                },
                features::admin_sessions::AuthenticateOutcome::NoSession => {
                    return Err(no_session());
                },
            };
            Ok(tonic::Response::new(crate::proto::admin::WhoAmIResponse {
                public_id: session.public_id().to_string(),
            }))
        })
        .await
    }

    async fn enrol_totp(
        &self,
        request: tonic::Request<crate::proto::admin::EnrolTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::EnrolTotpResponse>, tonic::Status> {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, cipher, .. } = &admin.0;
            let outcome = features::admin_totp::enrol(database, &**cipher, &token)
                .await
                .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_totp::EnrolOutcome::Enrolled(enrolled) => {
                    Ok(tonic::Response::new(crate::proto::admin::EnrolTotpResponse {
                        otpauth_uri: enrolled.uri.as_str().to_owned(),
                    }))
                },
                features::admin_totp::EnrolOutcome::NoSession => Err(no_session()),
                features::admin_totp::EnrolOutcome::MustChangePassword => {
                    Err(tonic::Status::permission_denied(MUST_CHANGE))
                },
                features::admin_totp::EnrolOutcome::TotpOn => {
                    Err(tonic::Status::failed_precondition(TOTP_ON))
                },
            }
        })
        .await
    }

    async fn confirm_totp(
        &self,
        request: tonic::Request<crate::proto::admin::ConfirmTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ConfirmTotpResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState { database, cipher, indexes, hasher, trusted_proxies, .. } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::ConfirmTotpRequest { password, totp_code: code } =
                request.into_inner();
            let password = password_of("password", password)?;
            let code = totp_code(code)?;
            let outcome = features::admin_totp::confirm(
                database,
                hasher,
                &**cipher,
                indexes,
                &token,
                password,
                code,
                client_address,
            )
            .await
            .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_totp::ConfirmOutcome::Confirmed(confirmed) => {
                    let recovery_codes = confirmed
                        .recovery_codes
                        .iter()
                        .map(|code| code.as_str().to_owned())
                        .collect();
                    Ok(tonic::Response::new(crate::proto::admin::ConfirmTotpResponse {
                        recovery_codes,
                    }))
                },
                features::admin_totp::ConfirmOutcome::Unconfirmed(unconfirmed) => {
                    Err(match unconfirmed {
                        features::admin_totp::Unconfirmed::NoSession => no_session(),
                        features::admin_totp::Unconfirmed::MustChangePassword => {
                            tonic::Status::permission_denied(MUST_CHANGE)
                        },
                        features::admin_totp::Unconfirmed::NoEnrolment => {
                            tonic::Status::failed_precondition(NO_ENROLMENT)
                        },
                        features::admin_totp::Unconfirmed::Expired => {
                            tonic::Status::failed_precondition(EXPIRED)
                        },
                        features::admin_totp::Unconfirmed::Refused => {
                            tonic::Status::permission_denied(FRESH_REFUSED)
                        },
                        features::admin_totp::Unconfirmed::LockedOut => {
                            tonic::Status::permission_denied(LOCKED_OUT)
                        },
                        features::admin_totp::Unconfirmed::ChangedMeanwhile => {
                            tonic::Status::aborted(CHANGED_MEANWHILE)
                        },
                    })
                },
            }
        })
        .await
    }

    async fn remove_totp(
        &self,
        request: tonic::Request<crate::proto::admin::RemoveTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RemoveTotpResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState {
                database,
                cipher,
                indexes,
                hasher,
                trusted_proxies,
                relying_party,
                ..
            } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::RemoveTotpRequest { proof } = request.into_inner();
            let keys =
                features::admin_step_up::Keys { hasher, cipher: &**cipher, indexes, relying_party };
            let credentials = proof_of(proof, client_address)?;
            let outcome = features::admin_totp::remove(database, &keys, &token, credentials)
                .await
                .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_totp::RemoveOutcome::Removed => {
                    Ok(tonic::Response::new(crate::proto::admin::RemoveTotpResponse {}))
                },
                features::admin_totp::RemoveOutcome::TotpOff => {
                    Err(tonic::Status::failed_precondition(TOTP_OFF))
                },
                features::admin_totp::RemoveOutcome::Refused(refused) => {
                    Err(refused_status(refused))
                },
            }
        })
        .await
    }

    async fn grant_permission(
        &self,
        request: tonic::Request<crate::proto::admin::GrantPermissionRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::GrantPermissionResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState {
                database,
                cipher,
                indexes,
                hasher,
                trusted_proxies,
                relying_party,
                ..
            } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::GrantPermissionRequest {
                public_id,
                method,
                expiry,
                proof,
            } = request.into_inner();
            let grantee = crate::parse::parse!(public_id)?;
            let permission = permission_of(&method)?;
            let expiry = match expiry {
                crate::grpc::whole::admin::grant_permission_request::Expiry::Never(()) => {
                    database::queries::admin_user_permissions::Expiry::Never
                },
                crate::grpc::whole::admin::grant_permission_request::Expiry::ExpiresAt(
                    prost_types::Timestamp { seconds, nanos },
                ) => {
                    let nanos = u32::try_from(nanos)
                        .ok()
                        .filter(|nanos| *nanos < NANOSECONDS_PER_SECOND)
                        .ok_or_else(|| {
                            tonic::Status::invalid_argument(
                                "expires_at: nanos is from 0 to 999999999",
                            )
                        })?;
                    let nanos = nanos - nanos % NANOSECONDS_PER_MICROSECOND;
                    let at = time::OffsetDateTime::from_unix_timestamp(seconds)
                        .and_then(|at| at.replace_nanosecond(nanos))
                        .map_err(|error| invalid("expires_at", &error))?;
                    database::queries::admin_user_permissions::Expiry::At(at)
                },
            };
            let keys =
                features::admin_step_up::Keys { hasher, cipher: &**cipher, indexes, relying_party };
            let credentials = proof_of(proof, client_address)?;
            let grant = features::admin_permissions::Grant { admin: grantee, permission, expiry };
            let outcome =
                features::admin_permissions::grant(database, &keys, &token, credentials, grant)
                    .await
                    .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_permissions::GrantOutcome::Granted => {
                    Ok(tonic::Response::new(crate::proto::admin::GrantPermissionResponse {}))
                },
                features::admin_permissions::GrantOutcome::Refused(refused) => {
                    Err(permission_refused_status(refused))
                },
                features::admin_permissions::GrantOutcome::NoAdmin => {
                    Err(tonic::Status::not_found(NO_ACTIVE_ADMIN))
                },
                features::admin_permissions::GrantOutcome::ToOneself => {
                    Err(tonic::Status::invalid_argument(TO_ONESELF))
                },
                features::admin_permissions::GrantOutcome::AlreadyGranted => {
                    Err(tonic::Status::already_exists(ALREADY_GRANTED))
                },
                features::admin_permissions::GrantOutcome::Expiry(error) => {
                    Err(invalid("expires_at", &error))
                },
            }
        })
        .await
    }

    async fn revoke_permission(
        &self,
        request: tonic::Request<crate::proto::admin::RevokePermissionRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RevokePermissionResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState {
                database,
                cipher,
                indexes,
                hasher,
                trusted_proxies,
                relying_party,
                ..
            } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::RevokePermissionRequest { public_id, method, proof } =
                request.into_inner();
            let grantee = crate::parse::parse!(public_id)?;
            let permission = permission_of(&method)?;
            let keys =
                features::admin_step_up::Keys { hasher, cipher: &**cipher, indexes, relying_party };
            let credentials = proof_of(proof, client_address)?;
            let revoke = features::admin_permissions::Revoke { admin: grantee, permission };
            let outcome =
                features::admin_permissions::revoke(database, &keys, &token, credentials, revoke)
                    .await
                    .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_permissions::RevokeOutcome::Revoked => {
                    Ok(tonic::Response::new(crate::proto::admin::RevokePermissionResponse {}))
                },
                features::admin_permissions::RevokeOutcome::Refused(refused) => {
                    Err(permission_refused_status(refused))
                },
                features::admin_permissions::RevokeOutcome::NoAdmin => {
                    Err(tonic::Status::not_found(NO_ACTIVE_ADMIN))
                },
                features::admin_permissions::RevokeOutcome::NoLiveGrant => {
                    Err(tonic::Status::not_found(NO_LIVE_GRANT))
                },
            }
        })
        .await
    }

    async fn list_permissions(
        &self,
        request: tonic::Request<crate::proto::admin::ListPermissionsRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ListPermissionsResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState { database, .. } = &admin.0;
            let crate::grpc::whole::admin::ListPermissionsRequest { public_id, after } =
                request.into_inner();
            let holder = crate::parse::parse!(public_id)?;
            let listed = features::admin_permissions::list(database, &token, holder, after)
                .await
                .map_err(|error| crate::grpc::database_status(&error))?;
            let page = match listed {
                features::admin_permissions::ListOutcome::Listed(page) => page,
                features::admin_permissions::ListOutcome::NoSession => {
                    return Err(no_session());
                },
                features::admin_permissions::ListOutcome::MustChangePassword => {
                    return Err(tonic::Status::permission_denied(MUST_CHANGE));
                },
                features::admin_permissions::ListOutcome::Forbidden => {
                    return Err(tonic::Status::permission_denied(FORBIDDEN));
                },
                features::admin_permissions::ListOutcome::NoAdmin => {
                    return Err(tonic::Status::not_found(NO_ADMIN));
                },
            };
            let features::admin_permissions::Page { grants, next_after } = page;
            let permissions = grants
                .into_iter()
                .map(|listed| {
                    let features::admin_permissions::Listed {
                        permission,
                        granted_at,
                        granter,
                        revocation,
                    } = listed;
                    let granter = match granter {
                        database::queries::admin_user_permissions::Granter::AtCreation => {
                            crate::proto::admin::permission::Granter::AtCreation(())
                        },
                        database::queries::admin_user_permissions::Granter::Admin {
                            by,
                            expiry,
                        } => {
                            let expiry = match expiry {
                                database::queries::admin_user_permissions::Expiry::Never => {
                                    crate::proto::admin::granted_by::Expiry::Never(())
                                },
                                database::queries::admin_user_permissions::Expiry::At(at) => {
                                    crate::proto::admin::granted_by::Expiry::ExpiresAt(timestamp(
                                        at,
                                    ))
                                },
                            };
                            crate::proto::admin::permission::Granter::GrantedBy(
                                crate::proto::admin::GrantedBy {
                                    by: by.to_string(),
                                    expiry: Some(expiry),
                                },
                            )
                        },
                    };
                    crate::proto::admin::Permission {
                        method: permission.path(),
                        granted_at: Some(timestamp(granted_at)),
                        granter: Some(granter),
                        revocation: revocation.map(|revocation| crate::proto::admin::Revocation {
                            at: Some(timestamp(revocation.at)),
                            by: revocation.by.to_string(),
                        }),
                    }
                })
                .collect();
            Ok(tonic::Response::new(crate::proto::admin::ListPermissionsResponse {
                permissions,
                next_after,
            }))
        })
        .await
    }

    async fn set_cron_enabled(
        &self,
        request: tonic::Request<crate::proto::admin::SetCronEnabledRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SetCronEnabledResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState { database, schedule, .. } = &admin.0;
            let crate::grpc::whole::admin::SetCronEnabledRequest { key, switch } =
                request.into_inner();
            let Some(key) = database::queries::cron_runs::KeyName::parse(&key) else {
                return Err(tonic::Status::invalid_argument(NOT_A_CRON_KEY));
            };
            let enabled = match switch {
                crate::grpc::whole::admin::set_cron_enabled_request::Switch::On(()) => true,
                crate::grpc::whole::admin::set_cron_enabled_request::Switch::Off(()) => false,
            };
            let Some(cron) = features::cron::find(schedule.as_ref(), key) else {
                return Err(tonic::Status::not_found(NO_CRON));
            };
            let set = features::crons::SetEnabled { cron, enabled };
            let outcome = features::crons::set(database, &token, set)
                .await
                .map_err(|error| crate::grpc::database_status(&error))?;
            match outcome {
                features::crons::SetOutcome::Set => {
                    Ok(tonic::Response::new(crate::proto::admin::SetCronEnabledResponse {}))
                },
                features::crons::SetOutcome::NoSession => Err(no_session()),
                features::crons::SetOutcome::MustChangePassword => {
                    Err(tonic::Status::permission_denied(MUST_CHANGE))
                },
                features::crons::SetOutcome::Forbidden => {
                    Err(tonic::Status::permission_denied(FORBIDDEN))
                },
            }
        })
        .await
    }

    async fn list_crons(
        &self,
        request: tonic::Request<crate::proto::admin::ListCronsRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ListCronsResponse>, tonic::Status> {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, schedule, .. } = &admin.0;
            let listed = features::crons::list(database, &token, schedule.as_ref())
                .await
                .map_err(|error| crate::grpc::database_status(&error))?;
            let listed = match listed {
                features::crons::ListOutcome::Listed(listed) => listed,
                features::crons::ListOutcome::NoSession => return Err(no_session()),
                features::crons::ListOutcome::MustChangePassword => {
                    return Err(tonic::Status::permission_denied(MUST_CHANGE));
                },
                features::crons::ListOutcome::Forbidden => {
                    return Err(tonic::Status::permission_denied(FORBIDDEN));
                },
            };
            let crons = listed
                .into_iter()
                .map(|listed| {
                    let features::crons::Listed { key, interval, timeout, switch } = listed;
                    let switch = match switch {
                        database::queries::crons::Switch::NeverChanged => {
                            crate::proto::admin::cron::Switch::NeverChanged(())
                        },
                        database::queries::crons::Switch::Changed(
                            database::queries::crons::Change { enabled, at, by_public_id },
                        ) => crate::proto::admin::cron::Switch::Changed(
                            crate::proto::admin::CronChange {
                                enabled,
                                at: Some(timestamp(at)),
                                by: by_public_id.to_string(),
                            },
                        ),
                    };
                    #[expect(
                        clippy::expect_used,
                        reason = "an Interval's seconds fit an i64, as a const assert shows"
                    )]
                    let interval = prost_types::Duration::try_from(interval.get())
                        .expect("a cron's interval fits a Duration");
                    #[expect(
                        clippy::expect_used,
                        reason = "a Timeout's seconds fit an i64, as a const assert shows"
                    )]
                    let timeout = prost_types::Duration::try_from(timeout.get())
                        .expect("a cron's timeout fits a Duration");
                    crate::proto::admin::Cron {
                        key: key.get().to_owned(),
                        interval: Some(interval),
                        timeout: Some(timeout),
                        switch: Some(switch),
                    }
                })
                .collect();
            Ok(tonic::Response::new(crate::proto::admin::ListCronsResponse { crons }))
        })
        .await
    }

    async fn begin_add_passkey(
        &self,
        request: tonic::Request<crate::proto::admin::BeginAddPasskeyRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::BeginAddPasskeyResponse>, tonic::Status> {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, cipher, relying_party, .. } = &admin.0;
            let outcome = features::admin_passkeys::begin_add(database, &**cipher, &token)
                .await
                .map_err(|error| session_status(&error))?;
            let begun = match outcome {
                features::admin_passkeys::BeginOutcome::Begun(begun) => begun,
                features::admin_passkeys::BeginOutcome::NoSession => {
                    return Err(no_session());
                },
                features::admin_passkeys::BeginOutcome::MustChangePassword => {
                    return Err(tonic::Status::permission_denied(MUST_CHANGE));
                },
                features::admin_passkeys::BeginOutcome::TooMany => {
                    return Err(tonic::Status::failed_precondition(PASSKEYS_FULL));
                },
            };
            let features::admin_passkeys::Begun { challenge, user_handle, user_name, excluded } =
                begun;
            Ok(tonic::Response::new(crate::proto::admin::BeginAddPasskeyResponse {
                challenge: challenge.expose().to_vec(),
                relying_party_id: relying_party.id().to_owned(),
                user_handle: user_handle.as_bytes().to_vec(),
                user_name: user_name.as_str().to_owned(),
                excluded_credential_ids: excluded.iter().map(|id| id.expose().to_vec()).collect(),
                algorithms: webauthn::ALGORITHMS.map(webauthn::Algorithm::cose_identifier).to_vec(),
                timeout_milliseconds: CHALLENGE_TIMEOUT_MILLISECONDS,
                resident_key_required: true,
            }))
        })
        .await
    }

    async fn finish_add_passkey(
        &self,
        request: tonic::Request<crate::proto::admin::FinishAddPasskeyRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::FinishAddPasskeyResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState {
                database,
                cipher,
                indexes,
                hasher,
                trusted_proxies,
                relying_party,
                ..
            } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::FinishAddPasskeyRequest {
                name,
                challenge,
                client_data_json,
                attestation_object,
                proof,
            } = request.into_inner();
            let name = database::queries::admin_user_passkeys::Name::try_from(name)
                .map_err(|error| invalid("name", &error))?;
            let challenge = webauthn::Challenge::from_bytes(&challenge)
                .map_err(|error| invalid("challenge", &error))?;
            let keys =
                features::admin_step_up::Keys { hasher, cipher: &**cipher, indexes, relying_party };
            let credentials = proof_of(proof, client_address)?;
            let adding = features::admin_passkeys::Adding {
                name,
                challenge,
                client_data_json,
                attestation_object,
            };
            let outcome =
                features::admin_passkeys::finish_add(database, &keys, &token, credentials, adding)
                    .await
                    .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_passkeys::AddOutcome::Added => {
                    Ok(tonic::Response::new(crate::proto::admin::FinishAddPasskeyResponse {}))
                },
                features::admin_passkeys::AddOutcome::Refused(refused) => {
                    Err(refused_status(refused))
                },
                features::admin_passkeys::AddOutcome::Registration(refused) => {
                    Err(invalid("registration", &refused))
                },
                features::admin_passkeys::AddOutcome::NoChallenge => {
                    Err(tonic::Status::failed_precondition(NO_CHALLENGE))
                },
                features::admin_passkeys::AddOutcome::Expired => {
                    Err(tonic::Status::failed_precondition(CHALLENGE_EXPIRED))
                },
                features::admin_passkeys::AddOutcome::TooMany => {
                    Err(tonic::Status::failed_precondition(PASSKEYS_FULL))
                },
                features::admin_passkeys::AddOutcome::NameTaken => {
                    Err(tonic::Status::already_exists(NAME_TAKEN))
                },
                features::admin_passkeys::AddOutcome::CredentialTaken => {
                    Err(tonic::Status::already_exists(CREDENTIAL_TAKEN))
                },
            }
        })
        .await
    }

    async fn list_passkeys(
        &self,
        request: tonic::Request<crate::proto::admin::ListPasskeysRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ListPasskeysResponse>, tonic::Status> {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, .. } = &admin.0;
            let outcome = features::admin_passkeys::list(database, &token)
                .await
                .map_err(|error| session_status(&error))?;
            let listed = match outcome {
                features::admin_passkeys::ListOutcome::Listed(listed) => listed,
                features::admin_passkeys::ListOutcome::NoSession => {
                    return Err(no_session());
                },
                features::admin_passkeys::ListOutcome::MustChangePassword => {
                    return Err(tonic::Status::permission_denied(MUST_CHANGE));
                },
            };
            let passkeys = listed
                .into_iter()
                .map(|listed| {
                    let features::admin_passkeys::Listed { name, credential_id, added_at } = listed;
                    crate::proto::admin::Passkey {
                        name: name.to_string(),
                        credential_id: credential_id.expose().to_vec(),
                        added_at: Some(timestamp(added_at)),
                    }
                })
                .collect();
            Ok(tonic::Response::new(crate::proto::admin::ListPasskeysResponse { passkeys }))
        })
        .await
    }

    async fn remove_passkey(
        &self,
        request: tonic::Request<crate::proto::admin::RemovePasskeyRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RemovePasskeyResponse>, tonic::Status> {
        self.with_session(request, |admin, token, request| async move {
            let AdminState {
                database,
                cipher,
                indexes,
                hasher,
                trusted_proxies,
                relying_party,
                ..
            } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::RemovePasskeyRequest { credential_id, proof } =
                request.into_inner();
            let credential_id = webauthn::CredentialId::from_bytes(&credential_id)
                .map_err(|error| invalid("credential_id", &error))?;
            let keys =
                features::admin_step_up::Keys { hasher, cipher: &**cipher, indexes, relying_party };
            let credentials = proof_of(proof, client_address)?;
            let outcome = features::admin_passkeys::remove(
                database,
                &keys,
                &token,
                credentials,
                credential_id,
            )
            .await
            .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_passkeys::RemoveOutcome::Removed => {
                    Ok(tonic::Response::new(crate::proto::admin::RemovePasskeyResponse {}))
                },
                features::admin_passkeys::RemoveOutcome::Refused(refused) => {
                    Err(refused_status(refused))
                },
                features::admin_passkeys::RemoveOutcome::NoPasskey => {
                    Err(tonic::Status::not_found(NO_PASSKEY))
                },
            }
        })
        .await
    }

    async fn begin_passkey_sign_in(
        &self,
        request: tonic::Request<crate::proto::admin::BeginPasskeySignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::BeginPasskeySignInResponse>, tonic::Status>
    {
        self.without_session(request, |admin, request| async move {
            let AdminState { database, indexes, relying_party, .. } = &admin.0;
            let crate::grpc::whole::admin::BeginPasskeySignInRequest {} = request.into_inner();
            let challenge = features::admin_passkey_sign_in::begin(database, indexes)
                .map_err(|error| session_status(&error))?;
            Ok(tonic::Response::new(crate::proto::admin::BeginPasskeySignInResponse {
                challenge: challenge.expose().to_vec(),
                relying_party_id: relying_party.id().to_owned(),
                timeout_milliseconds: CHALLENGE_TIMEOUT_MILLISECONDS,
            }))
        })
        .await
    }

    async fn finish_passkey_sign_in(
        &self,
        request: tonic::Request<crate::proto::admin::FinishPasskeySignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::FinishPasskeySignInResponse>, tonic::Status>
    {
        self.without_session(request, |admin, request| async move {
            let AdminState { database, indexes, trusted_proxies, relying_party, .. } = &admin.0;
            let client_address = client_address(&request, trusted_proxies)?;
            let crate::grpc::whole::admin::FinishPasskeySignInRequest { assertion } =
                request.into_inner();
            let asserted = asserted_of(assertion)?;
            let signing_in =
                features::admin_passkey_sign_in::SigningIn { asserted, client_address };
            let outcome = features::admin_passkey_sign_in::finish(
                database,
                indexes,
                relying_party,
                signing_in,
            )
            .await
            .map_err(|error| session_status(&error))?;
            match outcome {
                features::admin_sessions::SignInOutcome::SignedIn(signed_in) => {
                    let features::admin_sessions::SignedIn { token, password_must_change } =
                        signed_in;
                    Ok(tonic::Response::new(crate::proto::admin::FinishPasskeySignInResponse {
                        session_token: token.to_text().as_str().to_owned(),
                        password_must_change,
                    }))
                },
                features::admin_sessions::SignInOutcome::Refused => {
                    Err(tonic::Status::unauthenticated(PASSKEY_REFUSED))
                },
            }
        })
        .await
    }

    async fn begin_passkey_step_up(
        &self,
        request: tonic::Request<crate::proto::admin::BeginPasskeyStepUpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::BeginPasskeyStepUpResponse>, tonic::Status>
    {
        self.with_session(request, |admin, token, _| async move {
            let AdminState { database, relying_party, .. } = &admin.0;
            let outcome = features::admin_passkeys::begin_step_up(database, &token)
                .await
                .map_err(|error| session_status(&error))?;
            let begun = match outcome {
                features::admin_passkeys::BeginStepUpOutcome::Begun(begun) => begun,
                features::admin_passkeys::BeginStepUpOutcome::NoSession => {
                    return Err(no_session());
                },
                features::admin_passkeys::BeginStepUpOutcome::MustChangePassword => {
                    return Err(tonic::Status::permission_denied(MUST_CHANGE));
                },
                features::admin_passkeys::BeginStepUpOutcome::NoPasskey => {
                    return Err(tonic::Status::failed_precondition(NO_LIVE_PASSKEY));
                },
            };
            let features::admin_passkeys::StepUpBegun { challenge, allowed } = begun;
            Ok(tonic::Response::new(crate::proto::admin::BeginPasskeyStepUpResponse {
                challenge: challenge.expose().to_vec(),
                relying_party_id: relying_party.id().to_owned(),
                allowed_credential_ids: allowed.iter().map(|id| id.expose().to_vec()).collect(),
                timeout_milliseconds: CHALLENGE_TIMEOUT_MILLISECONDS,
            }))
        })
        .await
    }
}

#[must_use = "serve the admin routes with serve_with so in-flight audit logs finish"]
pub struct AdminRoutes {
    routes: tonic::service::Routes,
    calls: tokio_util::task::TaskTracker,
}

impl AdminRoutes {
    pub async fn serve_with<F, Fut, E>(self, serve: F) -> Result<(), E>
    where
        F: FnOnce(tonic::service::Routes) -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        let served = serve(self.routes).await;
        self.calls.close();
        self.calls.wait().await;
        served
    }
}

pub fn routes<S: features::cron::Schedule + 'static>(state: AdminState<S>) -> AdminRoutes {
    let calls = tokio_util::task::TaskTracker::new();
    let logged = Logged { admin: std::sync::Arc::new(Admin(state)), calls: calls.clone() };
    let admin = crate::proto::admin::admin_service_server::AdminServiceServer::new(logged)
        .max_decoding_message_size(features::admin_logs::BODY_BYTES_MAX);
    AdminRoutes { routes: tonic::service::Routes::new(admin), calls }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_handler_s_code_is_logged_as_its_wire_number() {
        for number in 0..17 {
            let code = crate::grpc::admin::logged_code(tonic::Code::from(number));
            assert_eq!(i32::from(i16::from(code)), number);
        }
    }
}
