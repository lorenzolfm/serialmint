mod kept;

use tracing::Instrument as _;

const REFUSED: &str =
    "the email, the password or the second factor is wrong, or the admin can't sign in now";

const FRESH_REFUSED: &str = "the password or the second factor is wrong";

const NO_SESSION: &str = "no session: sign in";

const MUST_CHANGE: &str = "the password is the one the admin was made with: change it first";

const LOCKED_OUT: &str = "the admin is locked out after failed sign-ins: try again later";

const CHANGED_MEANWHILE: &str =
    "the admin's password or second factor changed during the request: try again";

const TOTP_ON: &str = "TOTP is on: remove it to enrol again";

const TOTP_OFF: &str = "TOTP is off";

const NO_ENROLMENT: &str = "no TOTP enrolment is pending: enrol first";

const EXPIRED: &str = "the TOTP enrolment expired: enrol again";

const BEARER: &str = "Bearer ";

#[derive(Clone)]
pub(crate) struct AdminState {
    pub(crate) database: database::Database,
    pub(crate) cipher: std::sync::Arc<seal::Cipher>,
    pub(crate) indexes: std::sync::Arc<blind_index::Indexes>,
    pub(crate) hasher: std::sync::Arc<password::Hasher>,
    pub(crate) turns: std::sync::Arc<scaffold::features::admin_sessions::Turns>,
    pub(crate) trusted_proxies: std::sync::Arc<scaffold::forwarded::TrustedProxies>,
}

struct Admin(AdminState);

impl Admin {
    async fn full_session(
        &self,
        token: &scaffold::features::admin_sessions::Token,
    ) -> Result<scaffold::features::admin_sessions::FullSession, tonic::Status> {
        let AdminState { database, turns, .. } = &self.0;
        let authenticated =
            scaffold::features::admin_sessions::authenticate(database, turns, token)
                .await
                .map_err(|error| session_status(&error))?;
        match authenticated.ok_or_else(no_session)? {
            scaffold::features::admin_sessions::Authenticated::Full(session) => Ok(session),
            scaffold::features::admin_sessions::Authenticated::MustChangePassword => {
                Err(tonic::Status::permission_denied(MUST_CHANGE))
            },
        }
    }
}

fn client_address<T>(
    request: &tonic::Request<T>,
    trusted: &scaffold::forwarded::TrustedProxies,
) -> Result<database::queries::admin_user_auth_attempts::ClientAddress, tonic::Status> {
    let Some(peer) = request.remote_addr() else {
        tracing::error!("an admin's request came on no TCP connection");
        return Err(tonic::Status::internal("the request failed"));
    };
    let lines = request.metadata().get_all(scaffold::forwarded::HEADER).into_iter();
    let lines = lines.map(tonic::metadata::MetadataValue::as_bytes);
    let client = scaffold::forwarded::client_address(peer.ip(), lines, trusted);
    Ok(database::queries::admin_user_auth_attempts::ClientAddress::from(client))
}

fn no_session() -> tonic::Status {
    tonic::Status::unauthenticated(NO_SESSION)
}

fn token_of<T>(
    request: &tonic::Request<T>,
) -> Result<scaffold::features::admin_sessions::Token, tonic::Status> {
    let value = request.metadata().get("authorization").ok_or_else(no_session)?;
    let text = value.to_str().map_err(|_| no_session())?;
    let token = text.strip_prefix(BEARER).ok_or_else(no_session)?;
    scaffold::features::admin_sessions::Token::from_text(token).map_err(|_| no_session())
}

fn session_status(error: &scaffold::features::admin_sessions::Error) -> tonic::Status {
    match error {
        scaffold::features::admin_sessions::Error::Database(error) => {
            crate::grpc::database_status(error)
        },
        scaffold::features::admin_sessions::Error::Busy(_) => {
            tonic::Status::unavailable("every password check is in use: try again")
        },
        scaffold::features::admin_sessions::Error::NoTurn
        | scaffold::features::admin_sessions::Error::QueueFull => {
            tracing::warn!(%error, "an admin's request got no turn");
            tonic::Status::unavailable("too many admin requests are waiting: try again")
        },
        scaffold::features::admin_sessions::Error::Turn(_) => {
            tracing::error!(%error, "an admin's request failed");
            tonic::Status::unavailable("the database is unavailable: try again")
        },
        scaffold::features::admin_sessions::Error::Hash(_)
        | scaffold::features::admin_sessions::Error::HashCancelled(_)
        | scaffold::features::admin_sessions::Error::Verify(_)
        | scaffold::features::admin_sessions::Error::NoRandomness(_)
        | scaffold::features::admin_sessions::Error::Generate(_)
        | scaffold::features::admin_sessions::Error::Seal(_)
        | scaffold::features::admin_sessions::Error::Open(_) => {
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

fn offered(given: Given) -> Result<scaffold::features::admin_totp::Offered, tonic::Status> {
    match given {
        Given::Nothing => Ok(scaffold::features::admin_totp::Offered::Nothing),
        Given::TotpCode(text) => totp_code(text).map(scaffold::features::admin_totp::Offered::Totp),
        Given::RecoveryCode(text) => {
            let text = zeroize::Zeroizing::new(text);
            let code = totp::RecoveryCode::from_text(&text)
                .map_err(|error| invalid("recovery_code", &error))?;
            Ok(scaffold::features::admin_totp::Offered::RecoveryCode(code))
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

fn log_status(error: &scaffold::features::admin_logs::Error) -> tonic::Status {
    match error {
        scaffold::features::admin_logs::Error::Database(error) => {
            crate::grpc::database_status(error)
        },
        scaffold::features::admin_logs::Error::Seal(_) => {
            tracing::error!(%error, "an admin's request wasn't logged");
            tonic::Status::internal("the request failed")
        },
    }
}

impl Admin {
    async fn open_log<Q: kept::Kept>(
        &self,
        request: &tonic::Request<Q>,
        token: Option<&scaffold::features::admin_sessions::Token>,
    ) -> Result<scaffold::features::admin_logs::Opened, tonic::Status> {
        const SERVICE: &str = crate::proto::admin::admin_service_server::SERVICE_NAME;
        let method = const {
            let Some(name) = kept::rpc_of(<Q as prost::Name>::NAME) else {
                panic!("an Admin RPC's request type is named for it, and its name ends in Request");
            };
            match database::queries::admin_logs::Method::new(SERVICE, name) {
                Ok(method) => method,
                Err(_) => panic!("an Admin RPC's name and service make a method of admin_method"),
            }
        };
        let body = request.get_ref().kept().encode_to_vec();
        let trace_id = telemetry::trace_id().and_then(database::queries::admin_logs::TraceId::new);
        let AdminState { database, cipher, .. } = &self.0;
        let call = scaffold::features::admin_logs::Call { token, method, body: &body, trace_id };
        scaffold::features::admin_logs::open(database, &**cipher, call)
            .await
            .map_err(|error| log_status(&error))
    }

    async fn answer_log<R>(
        &self,
        opened: scaffold::features::admin_logs::Opened,
        result: Result<R, tonic::Status>,
    ) -> Result<R, tonic::Status> {
        let code = result.as_ref().map_or_else(tonic::Status::code, |_| tonic::Code::Ok);
        let Ok(code) = database::queries::admin_logs::Code::try_from(i32::from(code)) else {
            unreachable!("{code:?}: one of gRPC's codes");
        };
        let AdminState { database, .. } = &self.0;
        if let Err(error) = scaffold::features::admin_logs::answer(database, opened, code).await {
            tracing::error!(%error, "an admin's request ran and its log has no code");
        }
        result
    }
}

struct Logged {
    admin: std::sync::Arc<Admin>,
    calls: tokio_util::task::TaskTracker,
}

impl Logged {
    async fn run<R: Send + 'static>(
        &self,
        call: impl Future<Output = Result<R, tonic::Status>> + Send + 'static,
    ) -> Result<R, tonic::Status> {
        match self.calls.spawn(call.instrument(tracing::Span::current())).await {
            Ok(answered) => answered,
            Err(error) => {
                tracing::error!(%error, "an admin's request failed");
                Err(tonic::Status::internal("the request failed"))
            },
        }
    }

    async fn without_session<Q, R, Handler, Handled>(
        &self,
        request: tonic::Request<Q>,
        handler: Handler,
    ) -> Result<R, tonic::Status>
    where
        Q: kept::Kept + 'static,
        R: Send + 'static,
        Handler: FnOnce(std::sync::Arc<Admin>, tonic::Request<Q>) -> Handled + Send + 'static,
        Handled: Future<Output = Result<R, tonic::Status>> + Send,
    {
        let admin = std::sync::Arc::clone(&self.admin);
        self.run(async move {
            let opened = admin.open_log(&request, None).await?;
            let answer = handler(std::sync::Arc::clone(&admin), request).await;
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
        Q: kept::Kept + 'static,
        R: Send + 'static,
        Handler: FnOnce(
                std::sync::Arc<Admin>,
                scaffold::features::admin_sessions::Token,
                tonic::Request<Q>,
            ) -> Handled
            + Send
            + 'static,
        Handled: Future<Output = Result<R, tonic::Status>> + Send,
    {
        let admin = std::sync::Arc::clone(&self.admin);
        self.run(async move {
            let token = token_of(&request);
            let opened = admin.open_log(&request, token.as_ref().ok()).await?;
            let answer = match token {
                Ok(token) => handler(std::sync::Arc::clone(&admin), token, request).await,
                Err(status) => Err(status),
            };
            admin.answer_log(opened, answer).await
        })
        .await
    }
}

#[tonic::async_trait]
impl crate::proto::admin::admin_service_server::AdminService for Logged {
    async fn sign_in(
        &self,
        request: tonic::Request<crate::proto::admin::SignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignInResponse>, tonic::Status> {
        let handler =
            |admin: std::sync::Arc<Admin>, request| async move { admin.sign_in(request).await };
        self.without_session(request, handler).await
    }

    async fn sign_out(
        &self,
        request: tonic::Request<crate::proto::admin::SignOutRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignOutResponse>, tonic::Status> {
        let handler =
            |admin: std::sync::Arc<Admin>, token, _| async move { admin.sign_out(&token).await };
        self.with_session(request, handler).await
    }

    async fn change_password(
        &self,
        request: tonic::Request<crate::proto::admin::ChangePasswordRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ChangePasswordResponse>, tonic::Status> {
        let handler = |admin: std::sync::Arc<Admin>, token, request| async move {
            admin.change_password(&token, request).await
        };
        self.with_session(request, handler).await
    }

    async fn who_am_i(
        &self,
        request: tonic::Request<crate::proto::admin::WhoAmIRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::WhoAmIResponse>, tonic::Status> {
        let handler =
            |admin: std::sync::Arc<Admin>, token, _| async move { admin.who_am_i(&token).await };
        self.with_session(request, handler).await
    }

    async fn enrol_totp(
        &self,
        request: tonic::Request<crate::proto::admin::EnrolTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::EnrolTotpResponse>, tonic::Status> {
        let handler =
            |admin: std::sync::Arc<Admin>, token, _| async move { admin.enrol_totp(&token).await };
        self.with_session(request, handler).await
    }

    async fn confirm_totp(
        &self,
        request: tonic::Request<crate::proto::admin::ConfirmTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ConfirmTotpResponse>, tonic::Status> {
        let handler = |admin: std::sync::Arc<Admin>, token, request| async move {
            admin.confirm_totp(&token, request).await
        };
        self.with_session(request, handler).await
    }

    async fn remove_totp(
        &self,
        request: tonic::Request<crate::proto::admin::RemoveTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RemoveTotpResponse>, tonic::Status> {
        let handler = |admin: std::sync::Arc<Admin>, token, request| async move {
            admin.remove_totp(&token, request).await
        };
        self.with_session(request, handler).await
    }
}

impl Admin {
    async fn sign_in(
        &self,
        request: tonic::Request<crate::proto::admin::SignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignInResponse>, tonic::Status> {
        let AdminState { database, cipher, indexes, hasher, turns, trusted_proxies } = &self.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let crate::proto::admin::SignInRequest { email, password, second_factor } =
            request.into_inner();
        let password = password_of("password", password)?;
        let email = scaffold::features::admins::Email::try_from(email)
            .map_err(|error| invalid("email", &error))?;
        let given = match second_factor {
            None => Given::Nothing,
            Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(code)) => {
                Given::TotpCode(code)
            },
            Some(crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(code)) => {
                Given::RecoveryCode(code)
            },
        };
        let offered = offered(given)?;
        let outcome = scaffold::features::admin_sessions::sign_in(
            database,
            turns,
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
            scaffold::features::admin_sessions::SignInOutcome::SignedIn(signed_in) => {
                let scaffold::features::admin_sessions::SignedIn { token, password_must_change } =
                    signed_in;
                Ok(tonic::Response::new(crate::proto::admin::SignInResponse {
                    session_token: token.to_text().as_str().to_owned(),
                    password_must_change,
                }))
            },
            scaffold::features::admin_sessions::SignInOutcome::Refused => {
                Err(tonic::Status::unauthenticated(REFUSED))
            },
        }
    }

    async fn sign_out(
        &self,
        token: &scaffold::features::admin_sessions::Token,
    ) -> Result<tonic::Response<crate::proto::admin::SignOutResponse>, tonic::Status> {
        let AdminState { database, turns, .. } = &self.0;
        let signed_out = scaffold::features::admin_sessions::sign_out(database, turns, token)
            .await
            .map_err(|error| session_status(&error))?;
        if !signed_out {
            return Err(no_session());
        }
        Ok(tonic::Response::new(crate::proto::admin::SignOutResponse {}))
    }

    async fn change_password(
        &self,
        token: &scaffold::features::admin_sessions::Token,
        request: tonic::Request<crate::proto::admin::ChangePasswordRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ChangePasswordResponse>, tonic::Status> {
        let AdminState { database, cipher, indexes, hasher, turns, trusted_proxies } = &self.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let crate::proto::admin::ChangePasswordRequest {
            current_password,
            new_password,
            second_factor,
        } = request.into_inner();
        let current = password_of("current_password", current_password)?;
        let new = password::Password::chosen(new_password)
            .map_err(|error| invalid("new_password", &error))?;
        let given = match second_factor {
            None => Given::Nothing,
            Some(crate::proto::admin::change_password_request::SecondFactor::TotpCode(code)) => {
                Given::TotpCode(code)
            },
            Some(crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(
                code,
            )) => Given::RecoveryCode(code),
        };
        let offered = offered(given)?;
        let outcome = scaffold::features::admin_sessions::change_password(
            database,
            turns,
            hasher,
            &**cipher,
            indexes,
            token,
            current,
            offered,
            new,
            client_address,
        )
        .await
        .map_err(|error| session_status(&error))?;
        match outcome {
            scaffold::features::admin_sessions::ChangePasswordOutcome::Changed => {
                Ok(tonic::Response::new(crate::proto::admin::ChangePasswordResponse {}))
            },
            scaffold::features::admin_sessions::ChangePasswordOutcome::NoSession => {
                Err(no_session())
            },
            scaffold::features::admin_sessions::ChangePasswordOutcome::WrongPassword => {
                Err(tonic::Status::permission_denied(FRESH_REFUSED))
            },
            scaffold::features::admin_sessions::ChangePasswordOutcome::SamePassword => {
                Err(tonic::Status::invalid_argument("new_password: the current password"))
            },
            scaffold::features::admin_sessions::ChangePasswordOutcome::LockedOut => {
                Err(tonic::Status::permission_denied(LOCKED_OUT))
            },
            scaffold::features::admin_sessions::ChangePasswordOutcome::ChangedMeanwhile => {
                Err(tonic::Status::aborted(CHANGED_MEANWHILE))
            },
        }
    }

    async fn enrol_totp(
        &self,
        token: &scaffold::features::admin_sessions::Token,
    ) -> Result<tonic::Response<crate::proto::admin::EnrolTotpResponse>, tonic::Status> {
        let AdminState { database, cipher, turns, .. } = &self.0;
        let outcome = scaffold::features::admin_totp::enrol(database, turns, &**cipher, token)
            .await
            .map_err(|error| session_status(&error))?;
        match outcome {
            scaffold::features::admin_totp::EnrolOutcome::Enrolled(enrolled) => {
                Ok(tonic::Response::new(crate::proto::admin::EnrolTotpResponse {
                    otpauth_uri: enrolled.uri.as_str().to_owned(),
                }))
            },
            scaffold::features::admin_totp::EnrolOutcome::NoSession => Err(no_session()),
            scaffold::features::admin_totp::EnrolOutcome::MustChangePassword => {
                Err(tonic::Status::permission_denied(MUST_CHANGE))
            },
            scaffold::features::admin_totp::EnrolOutcome::TotpOn => {
                Err(tonic::Status::failed_precondition(TOTP_ON))
            },
        }
    }

    async fn confirm_totp(
        &self,
        token: &scaffold::features::admin_sessions::Token,
        request: tonic::Request<crate::proto::admin::ConfirmTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ConfirmTotpResponse>, tonic::Status> {
        let AdminState { database, cipher, indexes, hasher, turns, trusted_proxies } = &self.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let crate::proto::admin::ConfirmTotpRequest { password, totp_code: code } =
            request.into_inner();
        let password = password_of("password", password)?;
        let code = totp_code(code)?;
        let outcome = scaffold::features::admin_totp::confirm(
            database,
            turns,
            hasher,
            &**cipher,
            indexes,
            token,
            password,
            code,
            client_address,
        )
        .await
        .map_err(|error| session_status(&error))?;
        match outcome {
            scaffold::features::admin_totp::ConfirmOutcome::Confirmed(confirmed) => {
                let recovery_codes =
                    confirmed.recovery_codes.iter().map(|code| code.as_str().to_owned()).collect();
                Ok(tonic::Response::new(crate::proto::admin::ConfirmTotpResponse {
                    recovery_codes,
                }))
            },
            scaffold::features::admin_totp::ConfirmOutcome::NoSession => Err(no_session()),
            scaffold::features::admin_totp::ConfirmOutcome::MustChangePassword => {
                Err(tonic::Status::permission_denied(MUST_CHANGE))
            },
            scaffold::features::admin_totp::ConfirmOutcome::NoEnrolment => {
                Err(tonic::Status::failed_precondition(NO_ENROLMENT))
            },
            scaffold::features::admin_totp::ConfirmOutcome::Expired => {
                Err(tonic::Status::failed_precondition(EXPIRED))
            },
            scaffold::features::admin_totp::ConfirmOutcome::Refused => {
                Err(tonic::Status::permission_denied(FRESH_REFUSED))
            },
            scaffold::features::admin_totp::ConfirmOutcome::LockedOut => {
                Err(tonic::Status::permission_denied(LOCKED_OUT))
            },
            scaffold::features::admin_totp::ConfirmOutcome::ChangedMeanwhile => {
                Err(tonic::Status::aborted(CHANGED_MEANWHILE))
            },
        }
    }

    async fn remove_totp(
        &self,
        token: &scaffold::features::admin_sessions::Token,
        request: tonic::Request<crate::proto::admin::RemoveTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RemoveTotpResponse>, tonic::Status> {
        let AdminState { database, cipher, indexes, hasher, turns, trusted_proxies } = &self.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let crate::proto::admin::RemoveTotpRequest { password, second_factor } =
            request.into_inner();
        let password = password_of("password", password)?;
        let given = match second_factor {
            None => Given::Nothing,
            Some(crate::proto::admin::remove_totp_request::SecondFactor::TotpCode(code)) => {
                Given::TotpCode(code)
            },
            Some(crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(code)) => {
                Given::RecoveryCode(code)
            },
        };
        let offered = offered(given)?;
        let outcome = scaffold::features::admin_totp::remove(
            database,
            turns,
            hasher,
            &**cipher,
            indexes,
            token,
            password,
            offered,
            client_address,
        )
        .await
        .map_err(|error| session_status(&error))?;
        match outcome {
            scaffold::features::admin_totp::RemoveOutcome::Removed => {
                Ok(tonic::Response::new(crate::proto::admin::RemoveTotpResponse {}))
            },
            scaffold::features::admin_totp::RemoveOutcome::NoSession => Err(no_session()),
            scaffold::features::admin_totp::RemoveOutcome::MustChangePassword => {
                Err(tonic::Status::permission_denied(MUST_CHANGE))
            },
            scaffold::features::admin_totp::RemoveOutcome::TotpOff => {
                Err(tonic::Status::failed_precondition(TOTP_OFF))
            },
            scaffold::features::admin_totp::RemoveOutcome::Refused => {
                Err(tonic::Status::permission_denied(FRESH_REFUSED))
            },
            scaffold::features::admin_totp::RemoveOutcome::LockedOut => {
                Err(tonic::Status::permission_denied(LOCKED_OUT))
            },
            scaffold::features::admin_totp::RemoveOutcome::ChangedMeanwhile => {
                Err(tonic::Status::aborted(CHANGED_MEANWHILE))
            },
        }
    }

    async fn who_am_i(
        &self,
        token: &scaffold::features::admin_sessions::Token,
    ) -> Result<tonic::Response<crate::proto::admin::WhoAmIResponse>, tonic::Status> {
        let session = self.full_session(token).await?;
        Ok(tonic::Response::new(crate::proto::admin::WhoAmIResponse {
            public_id: session.public_id().to_string(),
        }))
    }
}

pub(crate) async fn serve(
    listener: tokio::net::TcpListener,
    state: AdminState,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let calls = tokio_util::task::TaskTracker::new();
    let logged = Logged { admin: std::sync::Arc::new(Admin(state)), calls: calls.clone() };
    let admin = crate::proto::admin::admin_service_server::AdminServiceServer::new(logged)
        .max_decoding_message_size(scaffold::features::admin_logs::BODY_BYTES_MAX);
    let routes = tonic::service::Routes::new(admin);
    let descriptors = crate::proto::admin::FILE_DESCRIPTOR_SET;
    let served = crate::grpc::serve_routes(listener, descriptors, routes, draining, shutdown).await;
    calls.close();
    calls.wait().await;
    served
}

#[cfg(test)]
mod tests {
    use opentelemetry::trace::TracerProvider as _;
    use prost::Message as _;
    use seal::Open as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    const EMAIL: &str = "admin@example.com";

    const NEW: &str = "correct horse battery staple";

    async fn admin(served: &crate::testing::Served) -> String {
        let database = database::Database::build(
            served.test_database.url(),
            std::num::NonZeroUsize::MIN,
            crate::CONNECTION_WAIT_MAX,
        )
        .unwrap();
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let email = scaffold::features::admins::Email::try_from(EMAIL.to_owned()).unwrap();
        let prepared =
            scaffold::features::admins::prepare(&database, &hasher, &cipher, &indexes, &email);
        let scaffold::features::admins::PrepareOutcome::Prepared(prepared) =
            prepared.await.unwrap()
        else {
            panic!("the email is taken");
        };
        let password = prepared.password().expose().to_owned();
        let host =
            database::queries::admin_users::Host::try_from("scaffold-7d9f8b6c4-x2k8q".to_owned())
                .unwrap();
        scaffold::features::admins::create(&database, prepared, &host).await.unwrap();
        password
    }

    type Client =
        crate::proto::admin::admin_service_client::AdminServiceClient<tonic::transport::Channel>;

    async fn client(url: &str) -> Client {
        Client::connect(url.to_owned()).await.unwrap()
    }

    fn with_token<T>(message: T, token: &str) -> tonic::Request<T> {
        let mut request = tonic::Request::new(message);
        let value = format!("{}{token}", crate::grpc::admin::BEARER).parse().unwrap();
        request.metadata_mut().insert("authorization", value);
        request
    }

    async fn sign_in(
        client: &mut Client,
        email: &str,
        password: &str,
    ) -> Result<crate::proto::admin::SignInResponse, tonic::Status> {
        let request = crate::proto::admin::SignInRequest {
            email: email.to_owned(),
            password: password.to_owned(),
            second_factor: None,
        };
        client.sign_in(request).await.map(tonic::Response::into_inner)
    }

    async fn who_am_i(client: &mut Client, token: &str) -> Result<String, tonic::Status> {
        let request = with_token(crate::proto::admin::WhoAmIRequest {}, token);
        let response = client.who_am_i(request).await?;
        Ok(response.into_inner().public_id)
    }

    fn assert_status(
        result: Result<impl Sized, tonic::Status>,
        code: tonic::Code,
        message: &str,
        secrets: &[&str],
    ) {
        let Err(status) = result else {
            panic!("{message}: answered");
        };
        assert_eq!((status.code(), status.message()), (code, message));
        for secret in secrets {
            assert!(!format!("{status:?}").contains(secret), "{secret}: {status:?}");
        }
    }

    #[tokio::test]
    async fn the_admin_service_answers_on_its_own_listener_alone() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;

        let mut public = client(&served.grpc_url).await;
        let refused = sign_in(&mut public, EMAIL, &password).await;

        let refused = refused.err().unwrap();
        assert_eq!(refused.code(), tonic::Code::Unimplemented);
        let mut admin = client(&served.admin_url).await;
        sign_in(&mut admin, EMAIL, &password).await.unwrap();
    }

    #[tokio::test]
    async fn a_new_admin_changes_its_password_before_anything_else_then_signs_out() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;

        let signed_in = sign_in(&mut client, EMAIL, &password).await.unwrap();

        assert!(signed_in.password_must_change);
        let token = signed_in.session_token;
        assert_eq!(token.len(), scaffold::features::admin_sessions::TOKEN_TEXT_BYTES);
        let refused = who_am_i(&mut client, &token).await;
        let must_change = crate::grpc::admin::MUST_CHANGE;
        assert_status(refused, tonic::Code::PermissionDenied, must_change, &[&token]);
        let change = crate::proto::admin::ChangePasswordRequest {
            current_password: password.clone(),
            new_password: NEW.to_owned(),
            second_factor: None,
        };
        client.change_password(with_token(change, &token)).await.unwrap();
        let public_id = who_am_i(&mut client, &token).await.unwrap();
        assert_eq!(uuid::Uuid::parse_str(&public_id).unwrap().get_version_num(), 7);
        let signed_in = sign_in(&mut client, EMAIL, NEW).await.unwrap();
        assert!(!signed_in.password_must_change);
        let ended = who_am_i(&mut client, &token).await;
        assert_status(ended, tonic::Code::Unauthenticated, crate::grpc::admin::NO_SESSION, &[]);
        let token = signed_in.session_token;
        assert_eq!(who_am_i(&mut client, &token).await.unwrap(), public_id);

        let request = with_token(crate::proto::admin::SignOutRequest {}, &token);
        client.sign_out(request).await.unwrap();

        let refused = who_am_i(&mut client, &token).await;
        assert_status(refused, tonic::Code::Unauthenticated, crate::grpc::admin::NO_SESSION, &[]);
        let request = with_token(crate::proto::admin::SignOutRequest {}, &token);
        let refused = client.sign_out(request).await;
        assert_status(refused, tonic::Code::Unauthenticated, crate::grpc::admin::NO_SESSION, &[]);
    }

    #[tokio::test]
    async fn a_wrong_password_and_an_unknown_email_get_one_error_that_holds_neither() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;

        let wrong = sign_in(&mut client, EMAIL, "not the password").await;
        let unknown = sign_in(&mut client, "other@example.com", &password).await;

        let refused = crate::grpc::admin::REFUSED;
        let secrets = ["not the password", password.as_str(), "example.com"];
        assert_status(wrong, tonic::Code::Unauthenticated, refused, &secrets);
        assert_status(unknown, tonic::Code::Unauthenticated, refused, &secrets);
    }

    #[tokio::test]
    async fn a_request_with_no_session_token_or_another_kind_of_one_is_refused() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let no_session = crate::grpc::admin::NO_SESSION;

        let refused = client.who_am_i(crate::proto::admin::WhoAmIRequest {}).await;
        assert_status(refused, tonic::Code::Unauthenticated, no_session, &[]);
        let token = "A".repeat(scaffold::features::admin_sessions::TOKEN_TEXT_BYTES);
        let others = [
            format!("Basic {token}"),
            format!("bearer {token}"),
            format!("Bearer  {token}"),
            format!("Bearer {}", &token[1..]),
            "Bearer".to_owned(),
        ];
        for value in others {
            let mut request = tonic::Request::new(crate::proto::admin::WhoAmIRequest {});
            request.metadata_mut().insert("authorization", value.parse().unwrap());
            let refused = client.who_am_i(request).await;
            assert_status(refused, tonic::Code::Unauthenticated, no_session, &[&token[1..]]);
        }
        let unknown = who_am_i(&mut client, &token).await;
        assert_status(unknown, tonic::Code::Unauthenticated, no_session, &[&token]);
    }

    #[tokio::test]
    async fn a_new_password_under_the_floor_or_the_current_one_is_refused_without_either() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;
        let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
        let mut change = async |current: &str, new: &str| {
            let request = crate::proto::admin::ChangePasswordRequest {
                current_password: current.to_owned(),
                new_password: new.to_owned(),
                second_factor: None,
            };
            client.change_password(with_token(request, &token)).await
        };

        let short = change(&password, "fourteen chars").await;
        let same = change(&password, &password).await;
        let wrong = change("not the password", NEW).await;

        let secrets = [password.as_str(), "fourteen chars", NEW, "not the password"];
        let floor = "new_password: a new password is at least 15 characters";
        assert_status(short, tonic::Code::InvalidArgument, floor, &secrets);
        let current = "new_password: the current password";
        assert_status(same, tonic::Code::InvalidArgument, current, &secrets);
        let not_it = crate::grpc::admin::FRESH_REFUSED;
        assert_status(wrong, tonic::Code::PermissionDenied, not_it, &secrets);
    }

    #[tokio::test]
    async fn a_locked_out_admin_s_password_change_is_refused_as_locked_out() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;
        let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
        for _ in 1..=5 {
            let wrong = sign_in(&mut client, EMAIL, "not the password").await;
            let refused = crate::grpc::admin::REFUSED;
            assert_status(wrong, tonic::Code::Unauthenticated, refused, &[]);
        }
        let request = crate::proto::admin::ChangePasswordRequest {
            current_password: password.clone(),
            new_password: NEW.to_owned(),
            second_factor: None,
        };

        let refused = client.change_password(with_token(request, &token)).await;

        let locked_out = crate::grpc::admin::LOCKED_OUT;
        assert_status(refused, tonic::Code::PermissionDenied, locked_out, &[&password, NEW]);
    }

    async fn sign_in_from(
        client: &mut Client,
        password: &str,
        forwarded: &[&str],
    ) -> Result<crate::proto::admin::SignInResponse, tonic::Status> {
        let mut request = tonic::Request::new(crate::proto::admin::SignInRequest {
            email: EMAIL.to_owned(),
            password: password.to_owned(),
            second_factor: None,
        });
        for line in forwarded {
            request.metadata_mut().append("x-forwarded-for", line.parse().unwrap());
        }
        client.sign_in(request).await.map(tonic::Response::into_inner)
    }

    async fn addresses(served: &crate::testing::Served) -> Vec<String> {
        let client = served.look().await.unwrap();
        let select = "SELECT host(client_address) FROM admin_user_auth_attempts ORDER BY id";
        let rows = client.query(select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    #[tokio::test]
    async fn an_attempt_s_address_is_the_peer_s_whatever_a_peer_not_trusted_forwards() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;

        sign_in_from(&mut client, &password, &["198.51.100.4"]).await.unwrap();
        let wrong = sign_in_from(&mut client, "not the password", &["198.51.100.4"]).await;

        assert_eq!(wrong.err().unwrap().code(), tonic::Code::Unauthenticated);
        assert_eq!(addresses(&served).await, ["127.0.0.1", "127.0.0.1"]);
    }

    #[tokio::test]
    async fn behind_a_trusted_proxy_an_attempt_s_address_is_the_client_it_forwards() {
        let trusted = "127.0.0.1".parse().unwrap();
        let served = crate::testing::Served::start_behind(trusted).await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;

        let token =
            sign_in_from(&mut client, &password, &["192.0.2.1, 198.51.100.4"]).await.unwrap();
        let change = crate::proto::admin::ChangePasswordRequest {
            current_password: "not the password".to_owned(),
            new_password: NEW.to_owned(),
            second_factor: None,
        };
        let mut request = with_token(change, &token.session_token);
        request.metadata_mut().append("x-forwarded-for", "2001:db8::9, 127.0.0.1".parse().unwrap());
        let wrong = client.change_password(request).await;
        sign_in_from(&mut client, "not the password", &["192.0.2.1", "198.51.100.4:443"])
            .await
            .err()
            .unwrap();
        sign_in_from(&mut client, "not the password", &[]).await.err().unwrap();

        assert_eq!(wrong.err().unwrap().code(), tonic::Code::PermissionDenied);
        assert_eq!(
            addresses(&served).await,
            ["198.51.100.4", "2001:db8::9", "127.0.0.1", "127.0.0.1"]
        );
    }

    fn step_now(offset: i64) -> totp::Step {
        #[expect(
            clippy::disallowed_methods,
            reason = "the server's wall clock, as an app reads it"
        )]
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        let step = totp::Step::at(i64::try_from(now.as_secs()).unwrap()).unwrap();
        totp::Step::new(step.get().checked_add_signed(offset).unwrap())
    }

    fn totp_code(secret: &totp::Secret, offset: i64) -> String {
        totp::testing::code_text(secret, step_now(offset))
    }

    async fn sign_in_with(
        client: &mut Client,
        password: &str,
        second_factor: Option<crate::proto::admin::sign_in_request::SecondFactor>,
    ) -> Result<crate::proto::admin::SignInResponse, tonic::Status> {
        let request = crate::proto::admin::SignInRequest {
            email: EMAIL.to_owned(),
            password: password.to_owned(),
            second_factor,
        };
        client.sign_in(request).await.map(tonic::Response::into_inner)
    }

    async fn changed(served: &crate::testing::Served, client: &mut Client) -> String {
        let password = admin(served).await;
        let token = sign_in(client, EMAIL, &password).await.unwrap().session_token;
        let change = crate::proto::admin::ChangePasswordRequest {
            current_password: password,
            new_password: NEW.to_owned(),
            second_factor: None,
        };
        client.change_password(with_token(change, &token)).await.unwrap();
        token
    }

    async fn enrol(client: &mut Client, token: &str) -> Result<String, tonic::Status> {
        let request = with_token(crate::proto::admin::EnrolTotpRequest {}, token);
        Ok(client.enrol_totp(request).await?.into_inner().otpauth_uri)
    }

    async fn confirm(
        client: &mut Client,
        token: &str,
        password: &str,
        code: &str,
    ) -> Result<Vec<String>, tonic::Status> {
        let request = crate::proto::admin::ConfirmTotpRequest {
            password: password.to_owned(),
            totp_code: code.to_owned(),
        };
        let confirmed = client.confirm_totp(with_token(request, token)).await?;
        Ok(confirmed.into_inner().recovery_codes)
    }

    async fn remove(
        client: &mut Client,
        token: &str,
        second_factor: Option<crate::proto::admin::remove_totp_request::SecondFactor>,
    ) -> Result<(), tonic::Status> {
        let request =
            crate::proto::admin::RemoveTotpRequest { password: NEW.to_owned(), second_factor };
        client.remove_totp(with_token(request, token)).await.map(drop)
    }

    #[tokio::test]
    async fn an_admin_turns_totp_on_then_signs_in_with_a_code_once_and_turns_it_off() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let token = changed(&served, &mut client).await;

        let uri = enrol(&mut client, &token).await.unwrap();
        let secret = totp::testing::secret_of_uri(&uri);
        let codes = confirm(&mut client, &token, NEW, &totp_code(&secret, 0)).await.unwrap();

        assert!(uri.starts_with("otpauth://totp/scaffold:admin@example.com?secret="), "{uri}");
        assert_eq!(codes.len(), 10);
        let secrets: Vec<&str> =
            codes.iter().map(String::as_str).chain([NEW, uri.as_str()]).collect();
        let alone = sign_in_with(&mut client, NEW, None).await;
        assert_status(alone, tonic::Code::Unauthenticated, crate::grpc::admin::REFUSED, &secrets);
        let ahead = totp_code(&secret, 1);
        let code =
            || Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(ahead.clone()));
        sign_in_with(&mut client, NEW, code()).await.unwrap();
        let again = sign_in_with(&mut client, NEW, code()).await;
        assert_status(again, tonic::Code::Unauthenticated, crate::grpc::admin::REFUSED, &secrets);
        let recovery = Some(crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(
            codes[0].clone(),
        ));
        let token = sign_in_with(&mut client, NEW, recovery).await.unwrap().session_token;
        let on = enrol(&mut client, &token).await;
        assert_status(on, tonic::Code::FailedPrecondition, crate::grpc::admin::TOTP_ON, &[]);
        let recovery =
            crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(codes[1].clone());
        remove(&mut client, &token, Some(recovery)).await.unwrap();
        let off = remove(&mut client, &token, None).await;
        assert_status(off, tonic::Code::FailedPrecondition, crate::grpc::admin::TOTP_OFF, &[]);
        sign_in_with(&mut client, NEW, None).await.unwrap();
    }

    #[tokio::test]
    async fn a_code_that_isnt_one_is_refused_without_its_text() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let token = changed(&served, &mut client).await;

        let short =
            Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode("12345".to_owned()));
        let short = sign_in_with(&mut client, NEW, short).await;
        let odd = Some(crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(
            "not-a-recovery-code".to_owned(),
        ));
        let odd = sign_in_with(&mut client, NEW, odd).await;
        let confirm_short = confirm(&mut client, &token, NEW, "1234567").await;

        let digits = "totp_code: a TOTP code is 6 digits";
        assert_status(short, tonic::Code::InvalidArgument, digits, &["12345", NEW]);
        let recovery = "recovery_code: a recovery code is 16 letters and digits 2 to 7, in groups \
                        of 4 split by '-'";
        assert_status(odd, tonic::Code::InvalidArgument, recovery, &["not-a-recovery-code", NEW]);
        assert_status(confirm_short, tonic::Code::InvalidArgument, digits, &["1234567", NEW]);
    }

    #[tokio::test]
    async fn a_confirmation_with_a_wrong_code_or_none_pending_is_refused_without_a_secret() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let token = changed(&served, &mut client).await;
        let none = confirm(&mut client, &token, NEW, "123456").await;
        let uri = enrol(&mut client, &token).await.unwrap();
        let secret = totp::testing::secret_of_uri(&uri);
        let wrong = totp_code(&secret, -5);

        let refused = confirm(&mut client, &token, NEW, &wrong).await;
        let wrong_password =
            confirm(&mut client, &token, "not the password", &totp_code(&secret, 0)).await;

        let pending = crate::grpc::admin::NO_ENROLMENT;
        assert_status(none, tonic::Code::FailedPrecondition, pending, &[NEW]);
        let fresh = crate::grpc::admin::FRESH_REFUSED;
        let secrets = [uri.as_str(), &uri[uri.find("secret=").unwrap() + 7..][..32], &wrong, NEW];
        assert_status(refused, tonic::Code::PermissionDenied, fresh, &secrets);
        assert_status(wrong_password, tonic::Code::PermissionDenied, fresh, &secrets);
    }

    #[tokio::test]
    async fn a_password_change_with_totp_on_takes_a_code_too() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let token = changed(&served, &mut client).await;
        let uri = enrol(&mut client, &token).await.unwrap();
        let secret = totp::testing::secret_of_uri(&uri);
        confirm(&mut client, &token, NEW, &totp_code(&secret, 0)).await.unwrap();
        let other = "another new password, long enough";
        let mut change = async |second_factor| {
            let request = crate::proto::admin::ChangePasswordRequest {
                current_password: NEW.to_owned(),
                new_password: other.to_owned(),
                second_factor,
            };
            client.change_password(with_token(request, &token)).await
        };

        let alone = change(None).await;
        let code = crate::proto::admin::change_password_request::SecondFactor::TotpCode(totp_code(
            &secret, 1,
        ));
        let changed = change(Some(code)).await;

        let fresh = crate::grpc::admin::FRESH_REFUSED;
        assert_status(alone, tonic::Code::PermissionDenied, fresh, &[NEW, other]);
        changed.unwrap();
    }

    async fn logs(served: &crate::testing::Served) -> Vec<(Option<i64>, String, Option<i16>)> {
        let look = served.look().await.unwrap();
        let select = "SELECT admin_session_id, method, code
                      FROM admin_logs LEFT JOIN admin_log_answers ON admin_log_id = id
                      ORDER BY id";
        let rows = look.query(select, &[]).await.unwrap();
        rows.iter().map(|row| (row.get(0), row.get(1), row.get(2))).collect()
    }

    async fn bodies(served: &crate::testing::Served) -> Vec<(String, Vec<u8>)> {
        let look = served.look().await.unwrap();
        let rows = look.query("SELECT method, body FROM admin_logs ORDER BY id", &[]).await;
        let cipher = seal::testing::cipher();
        let open = |row: &tokio_postgres::Row| {
            let sealed: Option<Vec<u8>> = row.get(1);
            let body = sealed.map_or_else(Vec::new, |sealed| {
                cipher.open::<seal::AdminLog, Vec<u8>, _>(sealed.as_slice()).unwrap()
            });
            (row.get(0), body)
        };
        rows.unwrap().iter().map(open).collect()
    }

    async fn open_session_id(served: &crate::testing::Served) -> i64 {
        let look = served.look().await.unwrap();
        let select = "SELECT id FROM admin_sessions WHERE ended_at IS NULL";
        look.query_one(select, &[]).await.unwrap().get(0)
    }

    fn code_of<T>(result: &Result<T, tonic::Status>) -> i16 {
        let code = result.as_ref().map_or_else(tonic::Status::code, |_| tonic::Code::Ok);
        i16::try_from(i32::from(code)).unwrap()
    }

    #[tokio::test]
    async fn each_method_of_the_service_writes_one_log_answered_with_its_code() {
        let served = crate::testing::Served::start().await.unwrap();
        let channel = tonic::transport::Channel::from_shared(served.admin_url.clone()).unwrap();
        let mut grpc = tonic::client::Grpc::new(channel.connect().await.unwrap());
        let descriptors = crate::proto::admin::FILE_DESCRIPTOR_SET;
        let methods: Vec<String> = crate::grpc::methods(&[descriptors])
            .into_iter()
            .filter(|method| method.starts_with(database::queries::admin_logs::SERVICE))
            .collect();

        let mut answered = Vec::new();
        for method in &methods {
            let path = format!("/{method}");
            let path = tonic::codegen::http::uri::PathAndQuery::try_from(path.as_str()).unwrap();
            grpc.ready().await.unwrap();
            let codec = tonic_prost::ProstCodec::<(), ()>::default();
            let result = grpc.unary(tonic::Request::new(()), path, codec).await;
            answered.push((None, format!("/{method}"), Some(code_of(&result))));
        }

        assert_eq!(methods.len(), 7, "{methods:?}");
        assert_eq!(logs(&served).await, answered);
        assert!(answered.iter().any(|(_, _, code)| *code != Some(0)), "{answered:?}");
    }

    #[tokio::test]
    async fn each_method_that_takes_a_session_logs_the_session_of_its_token() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;
        let channel = tonic::transport::Channel::from_shared(served.admin_url.clone()).unwrap();
        let mut grpc = tonic::client::Grpc::new(channel.connect().await.unwrap());
        let descriptors = crate::proto::admin::FILE_DESCRIPTOR_SET;
        let methods: Vec<String> = crate::grpc::methods(&[descriptors])
            .into_iter()
            .filter(|method| method.starts_with(database::queries::admin_logs::SERVICE))
            .collect();
        let sign_in_path = format!("/{}/SignIn", database::queries::admin_logs::SERVICE);

        let mut logged = Vec::new();
        for method in &methods {
            let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
            logged.push((None, sign_in_path.clone(), Some(0)));
            let session = open_session_id(&served).await;
            let path = format!("/{method}");
            let called = tonic::codegen::http::uri::PathAndQuery::try_from(path.as_str()).unwrap();
            grpc.ready().await.unwrap();
            let codec = tonic_prost::ProstCodec::<(), ()>::default();
            let result = grpc.unary(with_token((), &token), called, codec).await;
            let named = (path != sign_in_path).then_some(session);
            logged.push((named, path, Some(code_of(&result))));
        }

        assert_eq!(methods.len(), 7, "{methods:?}");
        assert_eq!(logs(&served).await, logged);
    }

    #[tokio::test]
    async fn a_log_holds_the_trace_id_of_its_request() {
        const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
        let _subscriber =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;

        let mut request = tonic::Request::new(crate::proto::admin::WhoAmIRequest {});
        let traceparent = format!("00-{TRACE}-00f067aa0ba902b7-01").parse().unwrap();
        request.metadata_mut().insert("traceparent", traceparent);
        let Err(refused) = client.who_am_i(request).await else {
            panic!("answered with no token");
        };

        assert_eq!(refused.code(), tonic::Code::Unauthenticated);
        let look = served.look().await.unwrap();
        let rows = look.query("SELECT encode(trace_id, 'hex') FROM admin_logs", &[]).await;
        let trace_ids: Vec<Option<String>> = rows.unwrap().iter().map(|row| row.get(0)).collect();
        assert_eq!(trace_ids, [Some(TRACE.to_owned())]);
    }

    #[tokio::test]
    async fn a_request_whose_client_gives_up_is_still_answered_in_its_log() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let look = served.look().await.unwrap();
        look.batch_execute("BEGIN; LOCK TABLE admin_log_answers IN ACCESS EXCLUSIVE MODE")
            .await
            .unwrap();

        let mut request = tonic::Request::new(crate::proto::admin::WhoAmIRequest {});
        request.set_timeout(std::time::Duration::from_millis(200));
        let gave_up = client.who_am_i(request).await;
        look.batch_execute("COMMIT").await.unwrap();

        let Err(gave_up) = gave_up else {
            panic!("answered before the client gave up");
        };
        assert_eq!(gave_up.code(), tonic::Code::Cancelled);
        let path = "/scaffold.admin.v1.AdminService/WhoAmI".to_owned();
        let answered =
            (None, path, Some(i16::try_from(i32::from(tonic::Code::Unauthenticated)).unwrap()));
        let mut logs_now = logs(&served).await;
        for _ in 0..100 {
            if logs_now.iter().all(|(_, _, code)| code.is_some()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            logs_now = logs(&served).await;
        }
        assert_eq!(logs_now, [answered]);
    }

    #[tokio::test]
    async fn a_session_s_log_names_it_and_sign_in_s_and_a_bad_token_s_none() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;

        let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
        let session = Some(open_session_id(&served).await);
        let must_change = who_am_i(&mut client, &token).await;
        let other = who_am_i(&mut client, &"A".repeat(43)).await;
        let not_a_token = who_am_i(&mut client, "not a token").await;
        let signed_out =
            client.sign_out(with_token(crate::proto::admin::SignOutRequest {}, &token)).await;
        let after = who_am_i(&mut client, &token).await;

        let path = |name: &str| format!("/scaffold.admin.v1.AdminService/{name}");
        assert_eq!(
            logs(&served).await,
            [
                (None, path("SignIn"), Some(0)),
                (session, path("WhoAmI"), Some(code_of(&must_change))),
                (None, path("WhoAmI"), Some(code_of(&other))),
                (None, path("WhoAmI"), Some(code_of(&not_a_token))),
                (session, path("SignOut"), Some(code_of(&signed_out))),
                (None, path("WhoAmI"), Some(code_of(&after))),
            ]
        );
        assert_eq!(code_of(&must_change), 7);
        assert_eq!(code_of(&signed_out), 0);
    }

    #[tokio::test]
    async fn a_logged_body_keeps_what_was_asked_and_no_password_code_or_token() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let first = admin(&served).await;
        let typo = sign_in(&mut client, EMAIL, "hunter2! hunter2!").await;
        let token = sign_in(&mut client, EMAIL, &first).await.unwrap().session_token;
        let change = crate::proto::admin::ChangePasswordRequest {
            current_password: first.clone(),
            new_password: NEW.to_owned(),
            second_factor: None,
        };
        client.change_password(with_token(change, &token)).await.unwrap();
        let uri = enrol(&mut client, &token).await.unwrap();
        let secret = totp::testing::secret_of_uri(&uri);
        let confirmed_with = totp_code(&secret, 0);
        let codes = confirm(&mut client, &token, NEW, &confirmed_with).await.unwrap();
        let signed_in_with = totp_code(&secret, 1);
        let code =
            crate::proto::admin::sign_in_request::SecondFactor::TotpCode(signed_in_with.clone());
        let second = sign_in_with(&mut client, NEW, Some(code)).await.unwrap().session_token;
        let recovery =
            crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(codes[0].clone());
        remove(&mut client, &second, Some(recovery)).await.unwrap();

        assert!(typo.is_err());
        let bodies = bodies(&served).await;
        let mut secrets = vec![
            first.as_str(),
            "hunter2! hunter2!",
            NEW,
            &token,
            &second,
            &confirmed_with,
            &signed_in_with,
            &uri[uri.find("secret=").unwrap() + 7..][..32],
        ];
        secrets.extend(codes.iter().map(String::as_str));
        for (method, body) in &bodies {
            for secret in &secrets {
                let found = body.windows(secret.len()).any(|window| window == secret.as_bytes());
                assert!(!found, "{method}: {secret}");
            }
        }
        let service = "/scaffold.admin.v1.AdminService/";
        let methods: Vec<&str> =
            bodies.iter().map(|(method, _)| method.strip_prefix(service).unwrap()).collect();
        assert_eq!(
            methods,
            [
                "SignIn",
                "SignIn",
                "ChangePassword",
                "EnrolTotp",
                "ConfirmTotp",
                "SignIn",
                "RemoveTotp"
            ]
        );
        let asked = crate::proto::admin::SignInRequest::decode(bodies[5].1.as_slice()).unwrap();
        let totp = crate::proto::admin::sign_in_request::SecondFactor::TotpCode(String::new());
        assert!(
            asked
                == crate::proto::admin::SignInRequest {
                    email: EMAIL.to_owned(),
                    password: String::new(),
                    second_factor: Some(totp),
                },
            "a sign-in keeps its email and that a code was given"
        );
        let removed = crate::proto::admin::RemoveTotpRequest::decode(bodies[6].1.as_slice());
        let recovery =
            crate::proto::admin::remove_totp_request::SecondFactor::RecoveryCode(String::new());
        assert!(removed.unwrap().second_factor == Some(recovery), "a recovery code was given");
        assert!(bodies[3].1.is_empty(), "an enrolment asks nothing");
    }

    #[tokio::test]
    async fn a_request_whose_log_cant_be_written_is_refused_and_its_handler_never_runs() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;
        let look = served.look().await.unwrap();
        let refuse =
            "ALTER TABLE admin_logs ADD CONSTRAINT admin_logs_refused CHECK (FALSE) NOT VALID";
        look.batch_execute(refuse).await.unwrap();

        let refused = sign_in(&mut client, EMAIL, &password).await;

        assert_status(refused, tonic::Code::Internal, "internal error", &[&password]);
        let attempts = "SELECT (SELECT count(*) FROM admin_user_auth_attempts)
                          + (SELECT count(*) FROM admin_sessions)
                          + (SELECT count(*) FROM admin_logs)";
        let written: i64 = look.query_one(attempts, &[]).await.unwrap().get(0);
        assert_eq!(written, 0);
    }

    #[tokio::test]
    async fn a_code_that_cant_be_written_leaves_the_handler_s_answer_as_it_was() {
        let served = crate::testing::Served::start().await.unwrap();
        let password = admin(&served).await;
        let mut client = client(&served.admin_url).await;
        let look = served.look().await.unwrap();
        let refuse = "ALTER TABLE admin_log_answers
                        ADD CONSTRAINT admin_log_answers_refused CHECK (FALSE) NOT VALID";
        look.batch_execute(refuse).await.unwrap();

        let signed_in = sign_in(&mut client, EMAIL, &password).await.unwrap();
        let wrong = sign_in(&mut client, EMAIL, "not the password").await;

        assert!(signed_in.password_must_change);
        assert_status(wrong, tonic::Code::Unauthenticated, crate::grpc::admin::REFUSED, &[]);
        let path = "/scaffold.admin.v1.AdminService/SignIn".to_owned();
        assert_eq!(logs(&served).await, [(None, path.clone(), None), (None, path, None)]);
    }

    #[tokio::test]
    async fn a_request_over_the_bound_is_refused_before_decoding_and_writes_no_log() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut client = client(&served.admin_url).await;
        let bound = 64 * 1024;
        let ask = async |client: &mut Client, bytes: usize| {
            let request = crate::proto::admin::SignInRequest {
                email: "a".repeat(bytes),
                password: String::new(),
                second_factor: None,
            };
            client.sign_in(request).await.map(drop)
        };

        let over = ask(&mut client, bound).await;
        let under = ask(&mut client, bound - 8).await;

        assert_eq!(over.unwrap_err().code(), tonic::Code::OutOfRange);
        assert_eq!(under.unwrap_err().code(), tonic::Code::InvalidArgument);
        let path = "/scaffold.admin.v1.AdminService/SignIn".to_owned();
        assert_eq!(logs(&served).await, [(None, path, Some(3))]);
    }
}
