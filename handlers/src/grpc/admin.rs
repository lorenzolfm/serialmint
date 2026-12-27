mod audited;
pub mod floor;
mod kept;
pub mod refusal;
pub mod retired;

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

pub const OF_ONESELF: &str = "public_id: no admin revokes from themselves";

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

pub const MCP_TOKEN_NAME_TAKEN: &str = "name: an MCP token not revoked yet has it";

pub const NO_MCP_TOKEN: &str = "public_id: no MCP token has it";

pub const MCP_TOKEN_REVOKED: &str = "public_id: the MCP token is revoked already";

pub const NO_ACTIVE_KEYSET: &str = "unit: no active keyset exists to rotate";

pub const ACTIVE_KEYSET_CHANGED: &str =
    "expected_active_keyset_id: the active keyset has already changed";

pub const DERIVATION_INDEX_EXHAUSTED: &str = "unit: derivation index exhausted";

pub const NOT_AN_OUTBOX_ADDRESS: &str = "address: not a handled outbox address";

pub const NO_DEAD_MESSAGE: &str = "id: no dead message of a handled address has it";

pub const DEAD_MESSAGE_EXPIRED: &str = "id: the dead message is past its expiry";

pub const MESSAGE_NOT_DEAD: &str = "id: message is not dead";

pub const MESSAGE_HAS_PENDING_MELT: &str =
    "id: message is still referenced by a pending melt quote";

pub const NO_MELT_QUOTE: &str = "no matching melt quote";

pub const MELT_PAYMENT_HASH_MISMATCH: &str =
    "expected_payment_hash: does not match the melt quote's payment hash";

pub const MELT_ALREADY_PAID: &str = "the melt quote is already paid";

pub const MELT_NOT_PENDING: &str = "the melt quote is not pending";

pub const MELT_PREIMAGE_MISMATCH: &str = "preimage: SHA-256 does not match the quote payment hash";

pub const MELT_DISPATCH_IN_PROGRESS: &str =
    "id: outbox payment delivery is still live; wait or inspect before failing";

pub const MELT_ATTEMPT_CHANGED: &str =
    "payment attempt changed; list pending melts and verify the payment again";

pub const NO_CONTROL_CHANGE: &str = "at least one operational control change is required";

pub const RECONCILE_REASON_BYTES_MAX: usize = 1024;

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

trait FixedBudget: Called {}

trait SteppedUp: Called {
    fn step_up_proof(&self) -> Option<&crate::proto::admin::StepUpProof>;
}

trait SessionMode<Q: kept::Kept + crate::grpc::whole::Whole + 'static> {
    type Session: Send + 'static;

    type Answer<R: Send + 'static>: Send + 'static;

    fn call<S, H, R, Call, Fut>(
        logged: &Logged<S, H>,
        request: tonic::Request<Q>,
        handler: Call,
    ) -> impl Future<Output = Result<R, tonic::Status>> + Send
    where
        S: features::cron::Schedule + 'static,
        R: Send + 'static,
        Call: FnOnce(std::sync::Arc<Admin<S>>, Self::Session, tonic::Request<Q::Whole>) -> Fut
            + Send
            + 'static,
        Fut: Future<Output = Self::Answer<R>> + Send;
}

include!(concat!(env!("OUT_DIR"), "/admin_requests.rs"));

pub struct AdminState<S: features::cron::Schedule> {
    pub commit: Option<database::queries::admin_logs::Commit>,
    pub database: database::Pool,
    pub cipher: std::sync::Arc<seal::Cipher>,
    pub indexes: std::sync::Arc<blind_index::Indexes>,
    pub mint_keys: std::sync::Arc<features::keysets::MintKeys>,
    pub hasher: std::sync::Arc<password::Hasher>,
    pub error_floor: crate::grpc::admin::floor::ErrorFloor,
    pub trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    pub relying_party: std::sync::Arc<webauthn::RelyingParty>,
    pub schedule: std::sync::Arc<S>,
    pub outbox_addresses: &'static [features::outbox::Address],
    pub reserves: std::sync::Arc<dyn features::solvency::ReserveBalance>,
    pub paying_account: Option<std::sync::Arc<dyn features::solvency::PayingAccount>>,
    pub operator_info: std::sync::Arc<features::info::OperatorInfo>,
    pub operational_controls: features::operational_controls::ControlsCache,
    pub mint_limits: features::mint::MintLimits,
    pub melt_limits: features::melt::MeltLimits,
}

impl<S: features::cron::Schedule> Clone for AdminState<S> {
    fn clone(&self) -> Self {
        Self {
            commit: self.commit,
            database: self.database.clone(),
            cipher: std::sync::Arc::clone(&self.cipher),
            indexes: std::sync::Arc::clone(&self.indexes),
            mint_keys: std::sync::Arc::clone(&self.mint_keys),
            hasher: std::sync::Arc::clone(&self.hasher),
            error_floor: self.error_floor,
            trusted_proxies: std::sync::Arc::clone(&self.trusted_proxies),
            relying_party: std::sync::Arc::clone(&self.relying_party),
            schedule: std::sync::Arc::clone(&self.schedule),
            outbox_addresses: self.outbox_addresses,
            reserves: std::sync::Arc::clone(&self.reserves),
            paying_account: self.paying_account.clone(),
            operator_info: std::sync::Arc::clone(&self.operator_info),
            operational_controls: self.operational_controls.clone(),
            mint_limits: self.mint_limits,
            melt_limits: self.melt_limits,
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

fn bearer_token<Q>(request: &tonic::Request<Q>) -> Option<features::admin_sessions::Token> {
    let text = request.metadata().get("authorization")?.to_str().ok()?;
    features::admin_sessions::Token::from_text(text.strip_prefix(BEARER)?).ok()
}

fn no_session() -> tonic::Status {
    crate::grpc::admin::refusal::Refusal::NoSession.status()
}

fn sign_in_refused() -> tonic::Status {
    tonic::Status::unauthenticated(REFUSED)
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
    crate::grpc::admin::refusal::invalid_field(field, &format!("{field}: {error}"))
}

enum Given {
    Nothing,
    TotpCode(String),
    RecoveryCode(String),
}

macro_rules! second_factor_from {
    ($($source:ty),+ $(,)?) => {
        $(
            impl From<$source> for Given {
                fn from(given: $source) -> Self {
                    type Factor = $source;
                    match given {
                        Factor::TotpCode(code) => Self::TotpCode(code),
                        Factor::RecoveryCode(code) => Self::RecoveryCode(code),
                        Factor::None(()) => Self::Nothing,
                    }
                }
            }
        )+
    };
}

second_factor_from!(
    crate::grpc::whole::admin::sign_in_request::SecondFactor,
    crate::grpc::whole::admin::change_password_request::SecondFactor,
    crate::grpc::whole::admin::password_proof::SecondFactor,
);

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
            crate::grpc::admin::refusal::Refusal::MustChangePassword.status()
        },
        features::admin_step_up::Refused::LockedOut => {
            crate::grpc::admin::refusal::Refusal::LockedOut.status()
        },
        features::admin_step_up::Refused::WrongCredentials => {
            tonic::Status::permission_denied(FRESH_REFUSED)
        },
        features::admin_step_up::Refused::WrongPasskey => {
            tonic::Status::permission_denied(WRONG_PASSKEY)
        },
        features::admin_step_up::Refused::NoChallenge => {
            crate::grpc::admin::refusal::Refusal::NoStepUpChallenge.status()
        },
        features::admin_step_up::Refused::ChallengeExpired => {
            crate::grpc::admin::refusal::Refusal::StepUpExpired.status()
        },
        features::admin_step_up::Refused::ChangedMeanwhile => {
            crate::grpc::admin::refusal::Refusal::ChangedMeanwhile.status()
        },
    }
}

fn permission_refused_status(refused: features::admin_permissions::Refused) -> tonic::Status {
    match refused {
        features::admin_permissions::Refused::StepUp(refused) => refused_status(refused),
        features::admin_permissions::Refused::Forbidden(permission) => {
            crate::grpc::admin::refusal::forbidden(permission)
        },
    }
}

fn permission_recheck_status(
    refused: features::admin_permissions::PermissionRefused,
) -> tonic::Status {
    match refused {
        features::admin_permissions::PermissionRefused::NoSession => no_session(),
        features::admin_permissions::PermissionRefused::MustChangePassword => {
            crate::grpc::admin::refusal::Refusal::MustChangePassword.status()
        },
        features::admin_permissions::PermissionRefused::Forbidden(permission) => {
            crate::grpc::admin::refusal::forbidden(permission)
        },
    }
}

fn permission_of(method: &str) -> Result<features::admin_permissions::Permission, tonic::Status> {
    features::admin_permissions::Permission::from_path(method)
        .map_err(|error| invalid("method", &error))
}

fn mcp_token_of(
    token: database::queries::mcp_tokens::Token<database::types::Uuidv7>,
) -> crate::proto::admin::McpToken {
    let database::queries::mcp_tokens::Token {
        id: _,
        public_id,
        name,
        created_at,
        creator,
        expires_at,
        state,
    } = token;
    let state = match state {
        database::queries::mcp_tokens::State::Active => {
            crate::proto::admin::mcp_token::State::Active(())
        },
        database::queries::mcp_tokens::State::Expired => {
            crate::proto::admin::mcp_token::State::Expired(())
        },
        database::queries::mcp_tokens::State::Revoked { at, by } => {
            crate::proto::admin::mcp_token::State::Revoked(crate::proto::admin::Revocation {
                at: Some(timestamp(at)),
                by: by.to_string(),
            })
        },
    };
    crate::proto::admin::McpToken {
        public_id: public_id.to_string(),
        name: name.to_string(),
        created_at: Some(timestamp(created_at)),
        created_by: creator.to_string(),
        expires_at: Some(timestamp(expires_at)),
        state: Some(state),
    }
}

const NANOSECONDS_PER_MICROSECOND: u32 = 1_000;

const NANOSECONDS_PER_SECOND: u32 = 1_000_000_000;

fn timestamp(at: time::OffsetDateTime) -> prost_types::Timestamp {
    #[expect(clippy::expect_used, reason = "a second has fewer nanoseconds than an i32 holds")]
    let nanoseconds = i32::try_from(at.nanosecond()).expect("below 10^9");
    prost_types::Timestamp { seconds: at.unix_timestamp(), nanos: nanoseconds }
}

fn cron_run(run: database::queries::cron_runs::LatestRun) -> crate::proto::admin::CronRun {
    let (outcome, finished_at, error) = match run.state {
        database::queries::cron_runs::RunState::Running => {
            (crate::proto::admin::CronRunOutcome::Running, None, None)
        },
        database::queries::cron_runs::RunState::Success { finished_at } => {
            (crate::proto::admin::CronRunOutcome::Success, Some(finished_at), None)
        },
        database::queries::cron_runs::RunState::Failure { finished_at, error } => (
            crate::proto::admin::CronRunOutcome::Failure,
            Some(finished_at),
            Some((*error).to_owned()),
        ),
        database::queries::cron_runs::RunState::Interrupted { finished_at } => {
            (crate::proto::admin::CronRunOutcome::Interrupted, Some(finished_at), None)
        },
        database::queries::cron_runs::RunState::Abandoned { finished_at } => {
            (crate::proto::admin::CronRunOutcome::Abandoned, Some(finished_at), None)
        },
    };
    crate::proto::admin::CronRun {
        slot: Some(timestamp(run.slot)),
        started_at: Some(timestamp(run.started_at)),
        deadline: Some(timestamp(run.deadline)),
        finished_at: finished_at.map(timestamp),
        outcome: outcome.into(),
        error,
    }
}

fn parse_timestamp(
    field: &str,
    timestamp: prost_types::Timestamp,
) -> Result<time::OffsetDateTime, tonic::Status> {
    let at = parse_exact_timestamp(field, timestamp)?;
    let nanos = at.nanosecond();
    at.replace_nanosecond(nanos - nanos % NANOSECONDS_PER_MICROSECOND)
        .map_err(|error| invalid(field, &error))
}

fn parse_exact_timestamp(
    field: &str,
    timestamp: prost_types::Timestamp,
) -> Result<time::OffsetDateTime, tonic::Status> {
    let prost_types::Timestamp { seconds, nanos } = timestamp;
    let nanos = u32::try_from(nanos)
        .ok()
        .filter(|nanos| *nanos < NANOSECONDS_PER_SECOND)
        .ok_or_else(|| invalid(field, &"nanos is from 0 to 999999999"))?;
    time::OffsetDateTime::from_unix_timestamp(seconds)
        .and_then(|at| at.replace_nanosecond(nanos))
        .map_err(|error| invalid(field, &error))
}

const _: () =
    assert!(database::queries::cron_runs::INTERVAL_MAX.as_secs() <= i64::MAX.unsigned_abs());

const _: () =
    assert!(database::queries::cron_runs::TIMEOUT_MAX.as_secs() <= i64::MAX.unsigned_abs());

fn log_error(error: features::admin_logs::Error) -> tonic::Status {
    match error {
        features::admin_logs::Error::Database(error) => crate::grpc::database_status(&error),
        features::admin_logs::Error::Seal(_) => {
            tracing::error!(%error, "an admin's request wasn't logged");
            tonic::Status::internal("the request failed")
        },
    }
}

struct LogCall {
    method: database::queries::admin_logs::Method,
    body: Vec<u8>,
    trace_id: Option<database::queries::admin_logs::TraceId>,
}

impl LogCall {
    fn from_request<Q: kept::Kept>(request: &tonic::Request<Q>) -> Result<Self, tonic::Status> {
        let kept = request.get_ref().kept();
        if kept.encoded_len() > features::admin_logs::BODY_BYTES_MAX {
            return Err(tonic::Status::resource_exhausted("admin log body exceeds the size limit"));
        }
        Ok(Self {
            method: const { Q::RPC.method() },
            body: kept.encode_to_vec(),
            trace_id: telemetry::trace_id().and_then(database::queries::admin_logs::TraceId::new),
        })
    }

    fn as_call<'a>(
        &'a self,
        commit: Option<database::queries::admin_logs::Commit>,
        token: Option<&'a features::admin_sessions::Token>,
    ) -> features::admin_logs::Call<'a> {
        features::admin_logs::Call {
            commit,
            token,
            method: self.method,
            body: &self.body,
            trace_id: self.trace_id,
        }
    }
}

const PAGE_RESPONSE_BYTES_MAX: usize = 4 * 1024 * 1024;

fn pack_page<T: prost::Message>(
    rows: impl ExactSizeIterator<Item = T>,
    max_rows: usize,
    cursor_tag: u32,
    oversized: &'static str,
) -> Result<(Vec<T>, bool), tonic::Status> {
    assert!(rows.len() <= max_rows);
    let mut packed = Vec::with_capacity(rows.len());
    let cursor_bytes = prost::encoding::int64::encoded_len(cursor_tag, &i64::MAX);
    let mut remaining = PAGE_RESPONSE_BYTES_MAX - cursor_bytes;
    let mut truncated = false;
    for row in rows {
        let bytes = prost::encoding::message::encoded_len(1, &row);
        let Some(left) = remaining.checked_sub(bytes) else {
            if packed.is_empty() {
                return Err(tonic::Status::resource_exhausted(oversized));
            }
            truncated = true;
            break;
        };
        remaining = left;
        packed.push(row);
    }
    Ok((packed, truncated))
}

const BIDIRECTIONAL_CURSOR_TAG_MAX: u32 = 3;

const _: () = assert!(BIDIRECTIONAL_CURSOR_TAG_MAX <= 15);

#[derive(Clone, Copy)]
enum PageDirection {
    Asc,
    Desc,
}

#[derive(Clone, Copy)]
enum NextCursor {
    None,
    After(database::types::PositiveBigint),
    Before(database::types::PositiveBigint),
}

impl NextCursor {
    fn next_after(self) -> Option<i64> {
        match self {
            Self::After(id) => Some(*id),
            Self::None | Self::Before(_) => None,
        }
    }

    fn next_before(self) -> Option<i64> {
        match self {
            Self::Before(id) => Some(*id),
            Self::None | Self::After(_) => None,
        }
    }
}

fn pack_bidirectional_page<T: prost::Message, R: prost::Message>(
    rows: impl ExactSizeIterator<Item = T>,
    direction: PageDirection,
    more: bool,
    oversized: &'static str,
    id: impl FnOnce(&T) -> i64,
    build: impl FnOnce(Vec<T>, NextCursor) -> R,
) -> Result<R, tonic::Status> {
    let page_rows_max = usize::from(database::queries::admin_logs::PAGE_ROWS_MAX.get());
    let (packed, truncated) =
        pack_page(rows, page_rows_max, BIDIRECTIONAL_CURSOR_TAG_MAX, oversized)?;
    assert!(packed.len() <= page_rows_max);
    let next = match packed.last().filter(|_| more || truncated) {
        None => NextCursor::None,
        Some(last) => {
            let cursor = database::types::PositiveBigint::try_from(id(last));
            assert!(cursor.is_ok(), "continuation cursor id must be positive");
            let Ok(cursor) = cursor else {
                unreachable!("continuation cursor id was asserted positive");
            };
            match direction {
                PageDirection::Asc => NextCursor::After(cursor),
                PageDirection::Desc => NextCursor::Before(cursor),
            }
        },
    };
    if truncated {
        assert!(!packed.is_empty());
        assert!(!matches!(next, NextCursor::None));
    }
    if packed.is_empty() {
        assert!(matches!(next, NextCursor::None));
    }
    let response = build(packed, next);
    assert!(prost::Message::encoded_len(&response) <= PAGE_RESPONSE_BYTES_MAX);
    Ok(response)
}

fn admin_logs_response(
    rows: impl ExactSizeIterator<Item = crate::proto::admin::AdminLog>,
    order: database::queries::admin_logs::Order,
    more: bool,
) -> Result<crate::proto::admin::ListAdminLogsResponse, tonic::Status> {
    let direction = match order {
        database::queries::admin_logs::Order::Asc { .. } => PageDirection::Asc,
        database::queries::admin_logs::Order::Desc { .. } => PageDirection::Desc,
    };
    pack_bidirectional_page(
        rows,
        direction,
        more,
        "admin log exceeds the response size limit",
        |log| log.id,
        |logs, next| crate::proto::admin::ListAdminLogsResponse {
            logs,
            next_after: next.next_after(),
            next_before: next.next_before(),
        },
    )
}

fn mcp_calls_response(
    rows: impl ExactSizeIterator<Item = crate::proto::admin::McpCall>,
    order: database::queries::mcp_calls::Order,
    more: bool,
) -> Result<crate::proto::admin::ListMcpCallsResponse, tonic::Status> {
    let direction = match order {
        database::queries::mcp_calls::Order::Asc { .. } => PageDirection::Asc,
        database::queries::mcp_calls::Order::Desc { .. } => PageDirection::Desc,
    };
    pack_bidirectional_page(
        rows,
        direction,
        more,
        "MCP call exceeds the response size limit",
        |call| call.id,
        |calls, next| crate::proto::admin::ListMcpCallsResponse {
            calls,
            next_after: next.next_after(),
            next_before: next.next_before(),
        },
    )
}

fn dead_messages_response(
    rows: impl ExactSizeIterator<Item = crate::proto::admin::DeadMessage>,
    next_after: Option<i64>,
) -> Result<crate::proto::admin::ListDeadMessagesResponse, tonic::Status> {
    let (messages, truncated) = pack_page(
        rows,
        usize::from(database::queries::outbox::DEAD_LISTED_MAX.get()),
        2,
        "dead message exceeds the response size limit",
    )?;
    let next_after = if truncated { messages.last().map(|message| message.id) } else { next_after };
    let response = crate::proto::admin::ListDeadMessagesResponse { messages, next_after };
    assert!(prost::Message::encoded_len(&response) <= PAGE_RESPONSE_BYTES_MAX);
    Ok(response)
}

fn parse_resolution(
    resolution: crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution,
) -> Result<features::melt::ReconcileResolution, tonic::Status> {
    type Resolution = crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution;
    match resolution {
        Resolution::Settle(settle) => parse_settlement(settle),
        Resolution::FailDeadRevivals(revivals) => {
            Ok(features::melt::ReconcileResolution::Fail(features::melt::InactiveDispatch::Dead {
                revivals,
            }))
        },
        Resolution::FailExpired(()) => {
            Ok(features::melt::ReconcileResolution::Fail(features::melt::InactiveDispatch::Expired))
        },
        Resolution::FailFinished(()) => Ok(features::melt::ReconcileResolution::Fail(
            features::melt::InactiveDispatch::Finished,
        )),
    }
}

fn parse_reconciliation(
    request: crate::grpc::whole::admin::ReconcileStuckMeltRequest,
) -> Result<
    (features::melt::ReconcileStuckMelt, crate::grpc::whole::admin::StepUpProof),
    tonic::Status,
> {
    let crate::grpc::whole::admin::ReconcileStuckMeltRequest {
        id,
        expected_pay_message_id,
        expected_payment_hash,
        reason,
        resolution,
        proof,
    } = request;
    let id = database::types::MeltQuoteId::from_positive(id)
        .ok_or_else(|| invalid("id", &"must be positive"))?;
    let expected_pay_message_id =
        database::types::PositiveBigint::try_from(expected_pay_message_id)
            .map(database::queries::outbox::MessageId::new)
            .map_err(|error| invalid("expected_pay_message_id", &error))?;
    let expected_payment_hash =
        database::queries::mint_quotes::PaymentHash::from_hex(&expected_payment_hash)
            .map_err(|error| invalid("expected_payment_hash", &error))?;
    check_audit_reason(&reason)?;
    let resolution = parse_resolution(resolution)?;
    let attempt =
        features::melt::MeltAttempt { id, expected_pay_message_id, expected_payment_hash };
    Ok((features::melt::ReconcileStuckMelt { attempt, resolution }, proof))
}

fn check_audit_reason(reason: &str) -> Result<(), tonic::Status> {
    if reason.trim().is_empty() {
        return Err(invalid("reason", &"must not be empty"));
    }
    if reason.len() > RECONCILE_REASON_BYTES_MAX {
        let limit = format_args!("must be at most {RECONCILE_REASON_BYTES_MAX} bytes");
        return Err(invalid("reason", &limit));
    }
    Ok(())
}

fn parse_settlement(
    settle: crate::grpc::whole::admin::SettleStuckMelt,
) -> Result<features::melt::ReconcileResolution, tonic::Status> {
    let crate::grpc::whole::admin::SettleStuckMelt { preimage, fee_paid_satoshis } = settle;
    let preimage = database::queries::melt_quotes::PaymentPreimage::from_hex(&preimage)
        .map_err(|error| invalid("resolution.settle.preimage", &error))?;
    let fee = fee_paid_satoshis.ok_or_else(|| {
        invalid("resolution.settle.fee_paid_satoshis", &"required even when zero")
    })?;
    let fee = i64::try_from(fee)
        .map_err(|error| invalid("resolution.settle.fee_paid_satoshis", &error))?;
    let fee_paid_satoshis = database::types::NonNegativeBigint::try_from(fee)
        .map_err(|error| invalid("resolution.settle.fee_paid_satoshis", &error))?;
    Ok(features::melt::ReconcileResolution::Settle { preimage, fee_paid_satoshis })
}

fn parse_listed_permissions(
    request: crate::grpc::whole::admin::ListPermissionsRequest,
) -> Result<
    (database::types::Uuidv7, Option<i64>, database::queries::admin_user_permissions::ListStatus),
    tonic::Status,
> {
    let crate::grpc::whole::admin::ListPermissionsRequest { public_id, after, status } = request;
    let status = match status.map(|status| status.kind) {
        None | Some(crate::grpc::whole::admin::permission_status::Kind::All(())) => {
            database::queries::admin_user_permissions::ListStatus::All
        },
        Some(crate::grpc::whole::admin::permission_status::Kind::Live(())) => {
            database::queries::admin_user_permissions::ListStatus::Live
        },
        Some(crate::grpc::whole::admin::permission_status::Kind::Past(())) => {
            database::queries::admin_user_permissions::ListStatus::Past
        },
    };
    Ok((crate::parse::parse!(public_id)?, after, status))
}

fn parse_listed_mcp_tokens(
    request: crate::grpc::whole::admin::ListMcpTokensRequest,
) -> Result<Option<database::types::Uuidv7>, tonic::Status> {
    let crate::grpc::whole::admin::ListMcpTokensRequest { after } = request;
    let Some(after) = after else { return Ok(None) };
    Ok(Some(crate::parse::parse!(after)?))
}

fn parse_revoked_mcp_token(
    request: crate::grpc::whole::admin::RevokeMcpTokenRequest,
) -> Result<database::types::Uuidv7, tonic::Status> {
    let crate::grpc::whole::admin::RevokeMcpTokenRequest { public_id } = request;
    Ok(crate::parse::parse!(public_id)?)
}

fn parse_cron_switch<S: features::cron::Schedule>(
    schedule: &S,
    request: crate::grpc::whole::admin::SetCronEnabledRequest,
) -> Result<features::crons::SetEnabled<S>, tonic::Status> {
    let crate::grpc::whole::admin::SetCronEnabledRequest { key, switch } = request;
    let key = database::queries::cron_runs::KeyName::parse(&key)
        .ok_or_else(|| crate::grpc::admin::refusal::Refusal::NotACronKey.status())?;
    let enabled = match switch {
        crate::grpc::whole::admin::set_cron_enabled_request::Switch::On(()) => true,
        crate::grpc::whole::admin::set_cron_enabled_request::Switch::Off(()) => false,
    };
    let cron = features::cron::find(schedule, key)
        .ok_or_else(|| crate::grpc::admin::refusal::Refusal::NoCron.status())?;
    Ok(features::crons::SetEnabled { cron, enabled })
}

fn parse_pending_melt_cursor(
    request: crate::grpc::whole::admin::ListPendingMeltsRequest,
) -> Result<Option<database::queries::melt_quotes::PendingMeltCursor>, tonic::Status> {
    let Some(cursor) = request.after else {
        return Ok(None);
    };
    let id = database::types::PositiveBigint::try_from(cursor.id)
        .map_err(|error| invalid("after.id", &error))?;
    let pending_at = parse_timestamp("after.pending_at", cursor.pending_at)?;
    if pending_at < time::OffsetDateTime::UNIX_EPOCH {
        return Err(invalid("after.pending_at", &"must be at or after the Unix epoch"));
    }
    Ok(Some(database::queries::melt_quotes::PendingMeltCursor { pending_at, id }))
}

fn message_id_of(
    field: &str,
    id: i64,
) -> Result<database::queries::outbox::MessageId, tonic::Status> {
    database::types::PositiveBigint::try_from(id)
        .map(database::queries::outbox::MessageId::new)
        .map_err(|error| invalid(field, &error))
}

type DeadMessagePage =
    (Option<database::queries::outbox::Address>, Option<database::queries::outbox::MessageId>);

fn parse_dead_message_page(
    outbox_addresses: &[features::outbox::Address],
    request: crate::grpc::whole::admin::ListDeadMessagesRequest,
) -> Result<DeadMessagePage, tonic::Status> {
    let crate::grpc::whole::admin::ListDeadMessagesRequest { address, after } = request;
    let address = match address {
        Some(raw) => {
            let matched = outbox_addresses.iter().copied().find(|known| known.get() == raw);
            Some(matched.ok_or_else(|| {
                crate::grpc::admin::refusal::not_an_outbox_address(outbox_addresses)
            })?)
        },
        None => None,
    };
    let after = after.map(|id| message_id_of("after", id)).transpose()?;
    Ok((address, after))
}

fn dead_messages_page_response(
    page: features::admin_outbox::DeadMessagesPage,
) -> Result<crate::proto::admin::ListDeadMessagesResponse, tonic::Status> {
    let messages = page.messages.into_iter().map(|dead| {
        let expires_at = match dead.expiry {
            database::queries::outbox::Expiry::Lasting => None,
            database::queries::outbox::Expiry::Expiring(expires_at) => Some(timestamp(expires_at)),
        };
        crate::proto::admin::DeadMessage {
            id: *dead.id,
            address: dead.address,
            created_at: Some(timestamp(dead.created_at)),
            dead_at: Some(timestamp(dead.dead_at)),
            attempts: u32::from(dead.attempts),
            revivals: dead.revivals,
            last_error: (*dead.last_error).to_owned(),
            expires_at,
            payload: dead.payload.to_string(),
        }
    });
    let next_after = page.next_after.map(|id| *id);
    dead_messages_response(messages, next_after)
}

fn parse_dismissal(
    request: crate::grpc::whole::admin::DismissMessageRequest,
) -> Result<database::queries::outbox::MessageId, tonic::Status> {
    let crate::grpc::whole::admin::DismissMessageRequest { id, reason } = request;
    let id = message_id_of("id", id)?;
    check_audit_reason(&reason)?;
    Ok(id)
}

enum PageOrder<Id> {
    Asc { after: Option<Id> },
    Desc { before: Option<Id> },
}

struct PageWindowInput {
    after: Option<i64>,
    before: Option<i64>,
    order: Option<crate::grpc::whole::admin::AdminLogOrder>,
    page_size: Option<u32>,
}

fn parse_page_window<Id>(
    input: PageWindowInput,
    parse_id: impl FnOnce(i64) -> Option<Id>,
) -> Result<(PageOrder<Id>, database::queries::admin_logs::PageSize), tonic::Status> {
    let PageWindowInput { after, before, order, page_size } = input;
    if after.is_some() && before.is_some() {
        return Err(invalid("before", &"cannot be set together with after"));
    }
    let order = match order.map(|order| order.direction) {
        None | Some(crate::grpc::whole::admin::admin_log_order::Direction::Asc(())) => {
            if before.is_some() {
                return Err(invalid("before", &"requires DESC order"));
            }
            let after = after
                .map(|id| parse_id(id).ok_or_else(|| invalid("after", &"must be positive")))
                .transpose()?;
            PageOrder::Asc { after }
        },
        Some(crate::grpc::whole::admin::admin_log_order::Direction::Desc(())) => {
            if after.is_some() {
                return Err(invalid("after", &"cannot be used with DESC order"));
            }
            let before = before
                .map(|id| parse_id(id).ok_or_else(|| invalid("before", &"must be positive")))
                .transpose()?;
            PageOrder::Desc { before }
        },
    };
    let page_size = match page_size {
        None => database::queries::admin_logs::PageSize::DEFAULT,
        Some(value) => database::queries::admin_logs::PageSize::new(value)
            .map_err(|error| invalid("page_size", &error))?,
    };
    match &order {
        PageOrder::Asc { after: parsed } => {
            assert!(before.is_none());
            assert_eq!(parsed.is_some(), after.is_some());
        },
        PageOrder::Desc { before: parsed } => {
            assert!(after.is_none());
            assert_eq!(parsed.is_some(), before.is_some());
        },
    }
    assert!(page_size.get() <= database::queries::admin_logs::PAGE_ROWS_MAX);
    Ok((order, page_size))
}

struct TimeRangeInput {
    from: Option<prost_types::Timestamp>,
    to: Option<prost_types::Timestamp>,
}

fn parse_time_range(
    input: &TimeRangeInput,
) -> Result<database::queries::admin_logs::TimeRange, tonic::Status> {
    let TimeRangeInput { from, to } = *input;
    let parse_bound = |field: &str, timestamp| {
        let at = parse_exact_timestamp(field, timestamp)?;
        if at.year() < 1 {
            return Err(invalid(field, &"must be in year 1 or later"));
        }
        Ok(at)
    };
    let from = from.map(|timestamp| parse_bound("from", timestamp)).transpose()?;
    let to = to.map(|timestamp| parse_bound("to", timestamp)).transpose()?;
    let time_range = database::queries::admin_logs::TimeRange::new(from, to)
        .ok_or_else(|| invalid("from", &"must not be after to"))?;
    if let Some(start) = time_range.from() {
        assert!(start.year() >= 1);
    }
    if let Some(end) = time_range.to() {
        assert!(end.year() >= 1);
    }
    if let (Some(start), Some(end)) = (time_range.from(), time_range.to()) {
        assert!(start <= end);
    }
    Ok(time_range)
}

fn parse_admin_log_page(
    request: crate::grpc::whole::admin::ListAdminLogsRequest,
) -> Result<(features::admin_logs::ListRequest, kept::PersonalData), tonic::Status> {
    let crate::grpc::whole::admin::ListAdminLogsRequest {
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
    } = request;
    let (order, page_size) = parse_page_window(
        PageWindowInput { after, before, order, page_size },
        database::types::AdminLogId::from_positive,
    )?;
    let order = match order {
        PageOrder::Asc { after } => database::queries::admin_logs::Order::Asc { after },
        PageOrder::Desc { before } => database::queries::admin_logs::Order::Desc { before },
    };
    let mut parsed_methods = Vec::with_capacity(methods.len());
    for raw in methods {
        let parsed = database::queries::admin_logs::MethodName::parse(&raw)
            .map_err(|error| invalid("methods", &error))?;
        parsed_methods.push(parsed);
    }
    parsed_methods.sort();
    parsed_methods.dedup();
    let admin_public_id = admin_public_id
        .map(|value| crate::parse::parse_field("admin_public_id", value))
        .transpose()?;
    let mut codes = Vec::new();
    for raw in response_codes {
        let narrow = i16::try_from(raw)
            .map_err(|_| invalid("response_codes", &"must be between 0 and 16"))?;
        let code = database::queries::admin_logs::Code::try_from(narrow)
            .map_err(|_| invalid("response_codes", &"must be between 0 and 16"))?;
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    let time_range = parse_time_range(&TimeRangeInput { from, to })?;
    let personal = kept::PersonalData::from_redact(redact_personal_data);
    let listed = features::admin_logs::ListRequest {
        order,
        page_size,
        methods: parsed_methods,
        admin_public_id,
        codes,
        time_range,
        mutations_only: mutations_only.unwrap_or(false),
    };
    Ok((listed, personal))
}

fn admin_logs_page_response(
    page: database::Page<features::admin_logs::DecryptedLog>,
    order: database::queries::admin_logs::Order,
    personal: kept::PersonalData,
) -> Result<crate::proto::admin::ListAdminLogsResponse, tonic::Status> {
    let more = page.more_after().is_some();
    let logs = page.into_rows().into_iter().map(|entry| {
        let request_body = kept::redact_logged_body(&entry.method, &entry.body, personal);
        let session = entry.session.map(|session| crate::proto::admin::AdminLogSession {
            id: *session.id,
            admin_public_id: session.admin_public_id.to_string(),
        });
        crate::proto::admin::AdminLog {
            id: *entry.id,
            session,
            method: entry.method.to_string(),
            request_body,
            commit: entry.commit.map(|commit| commit.as_str().to_owned()),
            trace_id: entry.trace_id.map(|trace| trace.as_bytes().to_vec()),
            at: Some(timestamp(entry.at)),
            response_code: entry.code.map(|code| i32::from(i16::from(code))),
        }
    });
    admin_logs_response(logs, order, more)
}

fn proto_mcp_call_outcome(
    outcome: database::queries::mcp_calls::Outcome,
) -> crate::proto::admin::McpCallOutcome {
    let kind = match outcome {
        database::queries::mcp_calls::Outcome::Answered => {
            crate::proto::admin::mcp_call_outcome::Kind::Answered(())
        },
        database::queries::mcp_calls::Outcome::InvalidArguments => {
            crate::proto::admin::mcp_call_outcome::Kind::InvalidArguments(())
        },
        database::queries::mcp_calls::Outcome::Refused => {
            crate::proto::admin::mcp_call_outcome::Kind::Refused(())
        },
        database::queries::mcp_calls::Outcome::Forbidden => {
            crate::proto::admin::mcp_call_outcome::Kind::Forbidden(())
        },
        database::queries::mcp_calls::Outcome::Failed => {
            crate::proto::admin::mcp_call_outcome::Kind::Failed(())
        },
    };
    crate::proto::admin::McpCallOutcome { kind: Some(kind) }
}

fn parse_mcp_call_outcome(
    outcome: &crate::grpc::whole::admin::McpCallOutcome,
) -> database::queries::mcp_calls::Outcome {
    match outcome.kind {
        crate::grpc::whole::admin::mcp_call_outcome::Kind::Answered(()) => {
            database::queries::mcp_calls::Outcome::Answered
        },
        crate::grpc::whole::admin::mcp_call_outcome::Kind::InvalidArguments(()) => {
            database::queries::mcp_calls::Outcome::InvalidArguments
        },
        crate::grpc::whole::admin::mcp_call_outcome::Kind::Refused(()) => {
            database::queries::mcp_calls::Outcome::Refused
        },
        crate::grpc::whole::admin::mcp_call_outcome::Kind::Forbidden(()) => {
            database::queries::mcp_calls::Outcome::Forbidden
        },
        crate::grpc::whole::admin::mcp_call_outcome::Kind::Failed(()) => {
            database::queries::mcp_calls::Outcome::Failed
        },
    }
}

fn parse_mcp_call_page(
    request: crate::grpc::whole::admin::ListMcpCallsRequest,
) -> Result<features::mcp_calls::ListRequest, tonic::Status> {
    let crate::grpc::whole::admin::ListMcpCallsRequest {
        after,
        page_size,
        before,
        order,
        token_public_id,
        tools,
        outcomes,
        from,
        to,
    } = request;
    let (order, page_size) = parse_page_window(
        PageWindowInput { after, before, order, page_size },
        database::types::McpCallId::from_positive,
    )?;
    let order = match order {
        PageOrder::Asc { after } => database::queries::mcp_calls::Order::Asc { after },
        PageOrder::Desc { before } => database::queries::mcp_calls::Order::Desc { before },
    };
    let token_public_id = token_public_id
        .map(|value| crate::parse::parse_field("token_public_id", value))
        .transpose()?;
    let mut parsed_tools = Vec::with_capacity(tools.len());
    for raw in tools {
        let parsed = database::queries::mcp_calls::ToolName::parse(&raw)
            .map_err(|error| invalid("tools", &error))?;
        parsed_tools.push(parsed);
    }
    parsed_tools.sort();
    parsed_tools.dedup();
    let mut parsed_outcomes =
        Vec::with_capacity(outcomes.len().min(database::queries::mcp_calls::Outcome::ALL.len()));
    for raw in &outcomes {
        let outcome = parse_mcp_call_outcome(raw);
        if !parsed_outcomes.contains(&outcome) {
            parsed_outcomes.push(outcome);
        }
    }
    assert!(parsed_outcomes.len() <= database::queries::mcp_calls::Outcome::ALL.len());
    let time_range = parse_time_range(&TimeRangeInput { from, to })?;
    Ok(features::mcp_calls::ListRequest {
        order,
        page_size,
        token_public_id,
        tools: parsed_tools,
        outcomes: parsed_outcomes,
        time_range,
    })
}

fn mcp_calls_page_response(
    page: database::Page<features::mcp_calls::DecryptedCall>,
    order: database::queries::mcp_calls::Order,
) -> Result<crate::proto::admin::ListMcpCallsResponse, tonic::Status> {
    let more = page.more_after().is_some();
    let calls = page.into_rows().into_iter().map(|entry| crate::proto::admin::McpCall {
        id: *entry.id,
        token_public_id: entry.token_public_id.to_string(),
        token_name: entry.token_name.to_string(),
        admin_public_id: entry.admin_public_id.to_string(),
        tool: entry.tool.as_str().to_owned(),
        arguments: entry.arguments,
        commit: entry.commit.map(|commit| commit.as_str().to_owned()),
        trace_id: entry.trace_id.map(|trace| trace.as_bytes().to_vec()),
        at: Some(timestamp(entry.at)),
        outcome: entry.outcome.map(proto_mcp_call_outcome),
    });
    mcp_calls_response(calls, order, more)
}

struct AdminPage {
    after: Option<database::types::AdminUserId>,
    active_only: bool,
    personal: kept::PersonalData,
}

fn parse_admin_page(
    request: &crate::grpc::whole::admin::ListAdminsRequest,
) -> Result<AdminPage, tonic::Status> {
    let crate::grpc::whole::admin::ListAdminsRequest { after, active_only, redact_personal_data } =
        *request;
    let after = after
        .map(|id| {
            database::types::AdminUserId::from_positive(id).ok_or_else(|| {
                invalid("after", &format_args!("must be between 1 and {}", i32::MAX))
            })
        })
        .transpose()?;
    Ok(AdminPage {
        after,
        active_only: active_only.unwrap_or(false),
        personal: kept::PersonalData::from_redact(redact_personal_data),
    })
}

fn parse_controls_update(
    request: crate::grpc::whole::admin::SetControlsRequest,
) -> Result<
    (features::operational_controls::Update, crate::grpc::whole::admin::StepUpProof),
    tonic::Status,
> {
    let crate::grpc::whole::admin::SetControlsRequest {
        mint_disabled,
        melt_disabled,
        motd_update: motd,
        proof,
    } = request;
    let motd = match motd {
        crate::grpc::whole::admin::set_controls_request::MotdUpdate::Keep(()) => {
            features::operational_controls::MotdUpdate::Keep
        },
        crate::grpc::whole::admin::set_controls_request::MotdUpdate::Clear(()) => {
            features::operational_controls::MotdUpdate::Clear
        },
        crate::grpc::whole::admin::set_controls_request::MotdUpdate::Set(raw) => {
            let parsed = raw.parse().map_err(|error| invalid("set", &error))?;
            features::operational_controls::MotdUpdate::Set(parsed)
        },
    };
    let update = features::operational_controls::Update::new(mint_disabled, melt_disabled, motd)
        .map_err(|features::operational_controls::EmptyUpdate| {
            crate::grpc::admin::refusal::Refusal::NoControlChange.status()
        })?;
    Ok((update, proof))
}

fn paying_account_of(
    status: features::solvency::PayingAccountStatus,
) -> crate::proto::admin::get_solvency_response::PayingAccount {
    match status {
        features::solvency::PayingAccountStatus::Unset => {
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnset(())
        },
        features::solvency::PayingAccountStatus::Unavailable => {
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnavailable(())
        },
        features::solvency::PayingAccountStatus::Available { satoshis } => {
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountSatoshis(
                satoshis,
            )
        },
    }
}

fn duration(life: std::time::Duration) -> prost_types::Duration {
    let seconds = i64::try_from(life.as_secs())
        .unwrap_or_else(|_| unreachable!("{life:?}: a quote lives minutes or days"));
    prost_types::Duration { seconds, nanos: life.subsec_nanos().cast_signed() }
}

fn operational_limits(
    mint: &features::mint::MintLimits,
    melt: &features::melt::MeltLimits,
) -> crate::proto::admin::OperationalLimits {
    crate::proto::admin::OperationalLimits {
        mint_min_satoshis: mint.min_amount(),
        mint_max_satoshis: mint.max_amount(),
        mint_quote_life: Some(duration(mint.quote_life())),
        melt_min_satoshis: melt.min_amount(),
        melt_max_satoshis: melt.max_amount(),
        melt_quote_life: Some(duration(melt.quote_life())),
        liabilities_max_satoshis: mint.liabilities_max().map(std::num::NonZeroU64::get),
    }
}

fn configured_motd_of(
    motd: Option<&features::info::Motd>,
) -> crate::proto::admin::get_controls_response::ConfiguredMotd {
    match motd {
        Some(motd) => {
            crate::proto::admin::get_controls_response::ConfiguredMotd::ConfiguredMotdText(
                motd.as_str().to_owned(),
            )
        },
        None => crate::proto::admin::get_controls_response::ConfiguredMotd::ConfiguredMotdUnset(()),
    }
}

fn controls_response(
    reported: features::operational_controls::Reported,
    operator_info: &features::info::OperatorInfo,
    mint_limits: &features::mint::MintLimits,
    melt_limits: &features::melt::MeltLimits,
) -> crate::proto::admin::GetControlsResponse {
    let last_change =
        reported.last_change.map(|change| crate::proto::admin::OperationalControlsChange {
            at: Some(timestamp(change.at)),
            by_public_id: change.by_public_id.to_string(),
        });
    let effective_motd = reported.snapshot.effective_motd(operator_info);
    let effective_motd = effective_motd.map(|motd| motd.as_str().to_owned());
    crate::proto::admin::GetControlsResponse {
        mint_disabled: reported.snapshot.mint_disabled,
        melt_disabled: reported.snapshot.melt_disabled,
        motd: reported.snapshot.motd.map(|motd| motd.as_str().to_owned()),
        last_change,
        limits: Some(operational_limits(mint_limits, melt_limits)),
        effective_motd,
        configured_motd: Some(configured_motd_of(operator_info.motd.as_ref())),
    }
}

type Recorded<T> = crate::grpc::admin::audited::Recorded<tonic::Response<T>>;

struct PreparedStepUp<'a, T> {
    database: &'a database::Pool,
    keys: features::admin_step_up::Keys<'a, seal::Cipher>,
    proof: features::admin_step_up::Proof,
    payload: T,
}

impl<S: features::cron::Schedule> Admin<S> {
    fn prepare_step_up<Q, T>(
        &self,
        request: tonic::Request<Q>,
        parse: impl FnOnce(Q) -> Result<(T, crate::grpc::whole::admin::StepUpProof), tonic::Status>,
    ) -> Result<PreparedStepUp<'_, T>, tonic::Status> {
        let AdminState {
            database, cipher, indexes, hasher, trusted_proxies, relying_party, ..
        } = &self.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let (payload, proof) = parse(request.into_inner())?;
        let proof = proof_of(proof, client_address)?;
        let keys =
            features::admin_step_up::Keys { hasher, cipher: &**cipher, indexes, relying_party };
        Ok(PreparedStepUp { database, keys, proof, payload })
    }

    async fn reconcile_melt(
        &self,
        token: &features::admin_sessions::Token,
        prepared: PreparedStepUp<'_, features::melt::ReconcileStuckMelt>,
    ) -> Result<crate::proto::admin::reconcile_stuck_melt_response::Outcome, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: reconcile } = prepared;
        let outcome = features::melt::reconcile_stuck_melt(
            database,
            &keys,
            &self.0.mint_keys,
            token,
            proof,
            reconcile,
        )
        .await
        .map_err(|error| match error {
            features::melt::ReconcileStuckMeltError::Session(session_error) => {
                session_status(&session_error)
            },
            features::melt::ReconcileStuckMeltError::Database(database_error) => {
                crate::grpc::database_status(&database_error)
            },
            features::melt::ReconcileStuckMeltError::CryptoCancelled(error) => {
                tracing::error!(%error, "stuck melt reconciliation cancelled");
                tonic::Status::internal("the request failed")
            },
            features::melt::ReconcileStuckMeltError::Derivation(derivation_error) => {
                tracing::error!(error = %derivation_error, "stuck melt reconciliation failed");
                tonic::Status::internal("the request failed")
            },
            features::melt::ReconcileStuckMeltError::Dleq(dleq_error) => {
                tracing::error!(error = %dleq_error, "stuck melt reconciliation failed");
                tonic::Status::internal("the request failed")
            },
        })?;
        match outcome {
            features::melt::ReconcileStuckMeltOutcome::Settled { change_count, .. } => {
                let change_count = u32::try_from(change_count)
                    .unwrap_or_else(|_| unreachable!("change_count fits in u32"));
                Ok(crate::proto::admin::reconcile_stuck_melt_response::Outcome::Settled(
                    crate::proto::admin::ReconcileStuckMeltSettled { change_count },
                ))
            },
            features::melt::ReconcileStuckMeltOutcome::Failed { .. } => {
                Ok(crate::proto::admin::reconcile_stuck_melt_response::Outcome::Failed(()))
            },
            features::melt::ReconcileStuckMeltOutcome::Refused(refused) => {
                Err(permission_refused_status(refused))
            },
            features::melt::ReconcileStuckMeltOutcome::NotFound => {
                Err(crate::grpc::admin::refusal::Refusal::NoMeltQuote.status())
            },
            features::melt::ReconcileStuckMeltOutcome::PaymentHashMismatch => {
                Err(crate::grpc::admin::refusal::Refusal::MeltPaymentHashMismatch.status())
            },
            features::melt::ReconcileStuckMeltOutcome::AttemptChanged => {
                Err(crate::grpc::admin::refusal::Refusal::MeltAttemptChanged.status())
            },
            features::melt::ReconcileStuckMeltOutcome::AlreadyPaid => {
                Err(crate::grpc::admin::refusal::Refusal::MeltAlreadyPaid.status())
            },
            features::melt::ReconcileStuckMeltOutcome::NotPending => {
                Err(crate::grpc::admin::refusal::Refusal::MeltNotPending.status())
            },
            features::melt::ReconcileStuckMeltOutcome::PreimageMismatch => {
                Err(crate::grpc::admin::refusal::Refusal::MeltPreimageMismatch.status())
            },
            features::melt::ReconcileStuckMeltOutcome::DispatchInProgress => {
                Err(crate::grpc::admin::refusal::Refusal::MeltDispatchInProgress.status())
            },
        }
    }

    async fn open_log<Q: kept::Kept>(
        &self,
        request: &tonic::Request<Q>,
        token: Option<&features::admin_sessions::Token>,
    ) -> Result<features::admin_logs::Opened, tonic::Status> {
        let log = LogCall::from_request(request)?;
        let AdminState { database, cipher, .. } = &self.0;
        features::admin_logs::open(database, &**cipher, log.as_call(self.0.commit, token))
            .await
            .map_err(log_error)
    }

    async fn open_permissioned_log<Q: kept::Kept>(
        &self,
        request: &tonic::Request<Q>,
        token: Option<&features::admin_sessions::Token>,
        permission: features::admin_permissions::Permission,
    ) -> Result<
        (features::admin_logs::Opened, Result<(), features::admin_permissions::PermissionRefused>),
        tonic::Status,
    > {
        let log = LogCall::from_request(request)?;
        let AdminState { database, cipher, .. } = &self.0;
        features::admin_logs::open_permissioned(
            database,
            &**cipher,
            log.as_call(self.0.commit, token),
            permission,
        )
        .await
        .map_err(log_error)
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

const TRANSACTIONS_LOGGED: u16 = 2;

const TRANSACTIONS_AROUND_HASH: u16 = 2;

const TRANSACTIONS_READ_THEN_WRITE: u16 = 2;

const TRANSACTIONS_PASSKEY_STEP_UP: u16 = 1;

const TRANSACTIONS_UNSET_PROOF: u16 = 0;

const fn logged_transactions(handled: u16) -> u16 {
    TRANSACTIONS_LOGGED + handled
}

const TRANSACTIONS_MAX: u16 = logged_transactions(TRANSACTIONS_AROUND_HASH);

const fn fixed_budget(transactions: u16) -> database::Budget {
    assert!(transactions >= TRANSACTIONS_LOGGED, "every admin RPC opens and answers a log");
    assert!(transactions <= TRANSACTIONS_MAX, "every admin RPC is within the max budget");
    database::Budget::of(transactions)
}

const _: () = {
    assert!(
        logged_transactions(TRANSACTIONS_PASSKEY_STEP_UP) <= TRANSACTIONS_MAX,
        "a passkey step-up fits within the max budget"
    );
    assert!(
        logged_transactions(TRANSACTIONS_AROUND_HASH) <= TRANSACTIONS_MAX,
        "a password step-up fits within the max budget"
    );
};

fn step_up_budget(proof: Option<&crate::proto::admin::StepUpProof>) -> database::Budget {
    let handled = match proof.and_then(|proof| proof.by.as_ref()) {
        Some(crate::proto::admin::step_up_proof::By::Password(_)) => TRANSACTIONS_AROUND_HASH,
        Some(crate::proto::admin::step_up_proof::By::Passkey(_)) => TRANSACTIONS_PASSKEY_STEP_UP,
        None => TRANSACTIONS_UNSET_PROOF,
    };
    database::Budget::of(logged_transactions(handled))
}

struct Logged<S: features::cron::Schedule, H> {
    admin: std::sync::Arc<Admin<S>>,
    calls: tokio_util::task::TaskTracker,
    _handlers: std::marker::PhantomData<fn() -> H>,
}

impl<S: features::cron::Schedule + 'static, H> Logged<S, H> {
    fn new(admin: Admin<S>, calls: tokio_util::task::TaskTracker) -> Self {
        Self { admin: std::sync::Arc::new(admin), calls, _handlers: std::marker::PhantomData }
    }

    async fn run<R: Send + 'static>(
        &self,
        budget: database::Budget,
        call: impl Future<Output = Result<R, tonic::Status>> + Send + 'static,
    ) -> Result<R, tonic::Status> {
        let budgeted = database::within(budget, call);
        let spawned = self.calls.spawn(budgeted.instrument(tracing::Span::current()));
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
        budget: database::Budget,
        request: tonic::Request<Q>,
        handler: Handler,
    ) -> Result<R, tonic::Status>
    where
        Q: kept::Kept + crate::grpc::whole::Whole + 'static,
        R: Send + 'static,
        Handler: FnOnce(std::sync::Arc<Admin<S>>, (), tonic::Request<Q::Whole>) -> Handled
            + Send
            + 'static,
        Handled: Future<Output = Result<R, tonic::Status>> + Send,
    {
        let admin = std::sync::Arc::clone(&self.admin);
        self.run(budget, async move {
            let opened = admin.open_log(&request, None).await?;
            let answer = match crate::grpc::whole::request(request) {
                Ok(request) => handler(std::sync::Arc::clone(&admin), (), request).await,
                Err(status) => Err(status),
            };
            admin.answer_log(opened, answer).await
        })
        .await
    }

    async fn run_with_session<Q, R, Handler, Handled>(
        &self,
        budget: database::Budget,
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
        self.run(budget, async move {
            let token = bearer_token(&request);
            let (opened, permitted) = match const {
                features::admin_permissions::Permission::from_rpc(Q::RPC)
            } {
                None => (admin.open_log(&request, token.as_ref()).await?, Ok(())),
                Some(permission) => {
                    let (opened, permitted) =
                        admin.open_permissioned_log(&request, token.as_ref(), permission).await?;
                    (opened, permitted.map_err(permission_recheck_status))
                },
            };
            let answer = async {
                let token = token.ok_or_else(no_session)?;
                permitted?;
                let request = crate::grpc::whole::request(request)?;
                handler(std::sync::Arc::clone(&admin), token, request).await
            };
            let answer = answer.await;
            admin.answer_log(opened, answer).await
        })
        .await
    }

    async fn run_audited<Q, R, Handler, Handled>(
        &self,
        request: tonic::Request<Q>,
        handler: Handler,
    ) -> Result<R, tonic::Status>
    where
        Q: kept::Kept + crate::grpc::whole::Whole + 'static,
        R: Send + 'static,
        Handler: FnOnce(
                std::sync::Arc<Admin<S>>,
                crate::grpc::admin::audited::PermittedCall,
                tonic::Request<Q::Whole>,
            ) -> Handled
            + Send
            + 'static,
        Handled: Future<Output = crate::grpc::admin::audited::Recorded<R>> + Send,
    {
        let admin = std::sync::Arc::clone(&self.admin);
        let budget = database::Budget::of(crate::grpc::admin::audited::TRANSACTIONS);
        self.run(budget, async move {
            let call = crate::grpc::admin::audited::PermittedCall::from_request(&admin, &request)?;
            let recorded = match crate::grpc::whole::request(request) {
                Ok(request) => handler(admin, call, request).await,
                Err(status) => call.refuse(status).await,
            };
            recorded.into_result()
        })
        .await
    }
}

macro_rules! session_mode {
    (
        $mode:ident $(<const $transactions:ident: u16>)?,
        $message:ident: $bound:path,
        session = $session:ty,
        answer<$answered:ident> = $answer:ty,
        check = { $($check:tt)* },
        call($logged:ident, $request:ident, $handler:ident) => $body:expr $(,)?
    ) => {
        impl<$(const $transactions: u16,)? $message> SessionMode<$message>
            for $mode $(<$transactions>)?
        where
            $message: kept::Kept + $bound + crate::grpc::whole::Whole + 'static,
        {
            type Session = $session;

            type Answer<$answered: Send + 'static> = $answer;

            fn call<S, H, R, Handler, Handled>(
                $logged: &Logged<S, H>,
                $request: tonic::Request<$message>,
                $handler: Handler,
            ) -> impl Future<Output = Result<R, tonic::Status>> + Send
            where
                S: features::cron::Schedule + 'static,
                R: Send + 'static,
                Handler: FnOnce(
                        std::sync::Arc<Admin<S>>,
                        Self::Session,
                        tonic::Request<<$message as crate::grpc::whole::Whole>::Whole>,
                    ) -> Handled
                    + Send
                    + 'static,
                Handled: Future<Output = Self::Answer<R>> + Send,
            {
                const {
                    $($check)*
                };
                $body
            }
        }
    };
}

struct Anonymous<const TRANSACTIONS: u16>;

session_mode!(
    Anonymous<const TRANSACTIONS: u16>,
    Q: FixedBudget,
    session = (),
    answer<R> = Result<R, tonic::Status>,
    check = {
        assert!(
            matches!(Q::RPC.session(), features::admin_permissions::Session::None),
            "an anonymous RPC requires no session"
        );
        assert!(
            matches!(Q::RPC.access(), features::admin_permissions::Access::SelfService),
            "an RPC called without a session is one every admin may call"
        );
    },
    call(logged, request, handler) =>
        logged.without_session(const { fixed_budget(TRANSACTIONS) }, request, handler),
);

struct SignedIn<const TRANSACTIONS: u16>;

session_mode!(
    SignedIn<const TRANSACTIONS: u16>,
    Q: FixedBudget,
    session = features::admin_sessions::Token,
    answer<R> = Result<R, tonic::Status>,
    check = {
        assert!(
            matches!(Q::RPC.session(), features::admin_permissions::Session::Required),
            "a signed-in RPC requires a session"
        );
        assert!(
            matches!(Q::RPC.access(), features::admin_permissions::Access::SelfService),
            "a permissioned RPC of one step runs in the transaction of its log"
        );
    },
    call(logged, request, handler) =>
        logged.run_with_session(const { fixed_budget(TRANSACTIONS) }, request, handler),
);

struct Audited;

session_mode!(
    Audited,
    Q: FixedBudget,
    session = crate::grpc::admin::audited::PermittedCall,
    answer<R> = crate::grpc::admin::audited::Recorded<R>,
    check = {
        assert!(
            matches!(Q::RPC.session(), features::admin_permissions::Session::Required),
            "an audited RPC requires a session"
        );
        assert!(
            matches!(Q::RPC.access(), features::admin_permissions::Access::Permissioned),
            "an audited RPC is one an admin needs a grant to call"
        );
        assert!(
            crate::grpc::admin::audited::TRANSACTIONS == 1,
            "a permissioned RPC of one step runs in one transaction"
        );
    },
    call(logged, request, handler) => logged.run_audited(request, handler),
);

struct StepUp;

session_mode!(
    StepUp,
    Q: SteppedUp,
    session = features::admin_sessions::Token,
    answer<R> = Result<R, tonic::Status>,
    check = {
        assert!(
            matches!(Q::RPC.session(), features::admin_permissions::Session::Required),
            "a step-up RPC requires a session"
        );
    },
    call(logged, request, handler) => {
        let budget = step_up_budget(request.get_ref().step_up_proof());
        logged.run_with_session(budget, request, handler)
    },
);

struct Handlers;

impl<S: features::cron::Schedule + 'static> AdminHandlers<S> for Handlers {
    type SignInMode = Anonymous<{ logged_transactions(TRANSACTIONS_AROUND_HASH) }>;

    async fn sign_in(
        admin: std::sync::Arc<Admin<S>>,
        (): (),
        request: tonic::Request<crate::grpc::whole::admin::SignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignInResponse>, tonic::Status> {
        let AdminState { database, cipher, indexes, hasher, trusted_proxies, .. } = &admin.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let crate::grpc::whole::admin::SignInRequest { email, password, second_factor } =
            request.into_inner();
        let password = password_of("password", password)?;
        let email =
            features::admins::Email::try_from(email).map_err(|error| invalid("email", &error))?;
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
                let features::admin_sessions::SignedIn { token, password_must_change } = signed_in;
                Ok(tonic::Response::new(crate::proto::admin::SignInResponse {
                    session_token: token.to_text().as_str().to_owned(),
                    password_must_change,
                }))
            },
            features::admin_sessions::SignInOutcome::Refused => Err(sign_in_refused()),
        }
    }

    type SignOutMode = SignedIn<{ logged_transactions(1) }>;

    async fn sign_out(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        _: tonic::Request<crate::grpc::whole::admin::SignOutRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SignOutResponse>, tonic::Status> {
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
    }

    type ChangePasswordMode = SignedIn<{ logged_transactions(TRANSACTIONS_AROUND_HASH) }>;

    async fn change_password(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::ChangePasswordRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ChangePasswordResponse>, tonic::Status> {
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
                Err(invalid("new_password", &"the current password"))
            },
            features::admin_sessions::ChangePasswordOutcome::LockedOut => {
                Err(crate::grpc::admin::refusal::Refusal::LockedOut.status())
            },
            features::admin_sessions::ChangePasswordOutcome::ChangedMeanwhile => {
                Err(crate::grpc::admin::refusal::Refusal::ChangedMeanwhile.status())
            },
        }
    }

    type WhoAmIMode = SignedIn<{ logged_transactions(TRANSACTIONS_READ_THEN_WRITE) }>;

    async fn who_am_i(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        _: tonic::Request<crate::grpc::whole::admin::WhoAmIRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::WhoAmIResponse>, tonic::Status> {
        let AdminState { database, .. } = &admin.0;
        let outcome = features::admin_sessions::identify(database, &token)
            .await
            .map_err(|error| session_status(&error))?;
        let identified = match outcome {
            features::admin_sessions::IdentifyOutcome::Identified(identified) => identified,
            features::admin_sessions::IdentifyOutcome::NoSession => {
                return Err(no_session());
            },
        };
        Ok(tonic::Response::new(crate::proto::admin::WhoAmIResponse {
            public_id: identified.public_id().to_string(),
            password_must_change: identified.password_must_change(),
            permissions: identified
                .permissions()
                .iter()
                .map(|permission| permission.path())
                .collect(),
            totp_on: identified.totp_on(),
        }))
    }

    type EnrolTotpMode = SignedIn<{ logged_transactions(1) }>;

    async fn enrol_totp(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        _: tonic::Request<crate::grpc::whole::admin::EnrolTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::EnrolTotpResponse>, tonic::Status> {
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
                Err(crate::grpc::admin::refusal::Refusal::MustChangePassword.status())
            },
            features::admin_totp::EnrolOutcome::TotpOn => {
                Err(crate::grpc::admin::refusal::Refusal::TotpOn.status())
            },
        }
    }

    type ConfirmTotpMode = SignedIn<{ logged_transactions(TRANSACTIONS_AROUND_HASH) }>;

    async fn confirm_totp(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::ConfirmTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ConfirmTotpResponse>, tonic::Status> {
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
                let recovery_codes =
                    confirmed.recovery_codes.iter().map(|code| code.as_str().to_owned()).collect();
                Ok(tonic::Response::new(crate::proto::admin::ConfirmTotpResponse {
                    recovery_codes,
                }))
            },
            features::admin_totp::ConfirmOutcome::Unconfirmed(unconfirmed) => {
                Err(match unconfirmed {
                    features::admin_totp::Unconfirmed::NoSession => no_session(),
                    features::admin_totp::Unconfirmed::MustChangePassword => {
                        crate::grpc::admin::refusal::Refusal::MustChangePassword.status()
                    },
                    features::admin_totp::Unconfirmed::NoEnrolment => {
                        crate::grpc::admin::refusal::Refusal::NoTotpEnrolment.status()
                    },
                    features::admin_totp::Unconfirmed::Expired => {
                        crate::grpc::admin::refusal::Refusal::TotpEnrolmentExpired.status()
                    },
                    features::admin_totp::Unconfirmed::Refused => {
                        tonic::Status::permission_denied(FRESH_REFUSED)
                    },
                    features::admin_totp::Unconfirmed::LockedOut => {
                        crate::grpc::admin::refusal::Refusal::LockedOut.status()
                    },
                    features::admin_totp::Unconfirmed::ChangedMeanwhile => {
                        crate::grpc::admin::refusal::Refusal::ChangedMeanwhile.status()
                    },
                })
            },
        }
    }

    type RemoveTotpMode = StepUp;

    async fn remove_totp(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::RemoveTotpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RemoveTotpResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: () } = admin.prepare_step_up(
            request,
            |crate::grpc::whole::admin::RemoveTotpRequest { proof }| Ok(((), proof)),
        )?;
        let outcome = features::admin_totp::remove(database, &keys, &token, proof)
            .await
            .map_err(|error| session_status(&error))?;
        match outcome {
            features::admin_totp::RemoveOutcome::Removed => {
                Ok(tonic::Response::new(crate::proto::admin::RemoveTotpResponse {}))
            },
            features::admin_totp::RemoveOutcome::TotpOff => {
                Err(crate::grpc::admin::refusal::Refusal::TotpOff.status())
            },
            features::admin_totp::RemoveOutcome::Refused(refused) => Err(refused_status(refused)),
        }
    }

    type GrantPermissionMode = StepUp;

    async fn grant_permission(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::GrantPermissionRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::GrantPermissionResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: grant } =
            admin.prepare_step_up(request, |request| {
                let crate::grpc::whole::admin::GrantPermissionRequest {
                    public_id,
                    method,
                    expiry,
                    proof,
                } = request;
                let grantee = crate::parse::parse!(public_id)?;
                let permission = permission_of(&method)?;
                let expiry = match expiry {
                    crate::grpc::whole::admin::grant_permission_request::Expiry::Never(()) => {
                        database::queries::admin_user_permissions::Expiry::Never
                    },
                    crate::grpc::whole::admin::grant_permission_request::Expiry::ExpiresAt(
                        expires_at,
                    ) => {
                        let at = parse_timestamp("expires_at", expires_at)?;
                        database::queries::admin_user_permissions::Expiry::At(at)
                    },
                };
                Ok((
                    features::admin_permissions::Grant { admin: grantee, permission, expiry },
                    proof,
                ))
            })?;
        let outcome = features::admin_permissions::grant(database, &keys, &token, proof, grant)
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
                Err(crate::grpc::admin::refusal::Refusal::NoActiveAdmin.status())
            },
            features::admin_permissions::GrantOutcome::ToOneself => {
                Err(crate::grpc::admin::refusal::Refusal::GrantToOneself.status())
            },
            features::admin_permissions::GrantOutcome::AlreadyGranted => {
                Err(crate::grpc::admin::refusal::Refusal::AlreadyGranted.status())
            },
            features::admin_permissions::GrantOutcome::Expiry(error) => {
                Err(invalid("expires_at", &error))
            },
        }
    }

    type RevokePermissionMode = StepUp;

    async fn revoke_permission(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::RevokePermissionRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RevokePermissionResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: revoke } =
            admin.prepare_step_up(request, |request| {
                let crate::grpc::whole::admin::RevokePermissionRequest {
                    public_id,
                    method,
                    proof,
                } = request;
                let grantee = crate::parse::parse!(public_id)?;
                let permission = permission_of(&method)?;
                Ok((features::admin_permissions::Revoke { admin: grantee, permission }, proof))
            })?;
        let outcome = features::admin_permissions::revoke(database, &keys, &token, proof, revoke)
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
                Err(crate::grpc::admin::refusal::Refusal::NoActiveAdmin.status())
            },
            features::admin_permissions::RevokeOutcome::OfOneself => {
                Err(crate::grpc::admin::refusal::Refusal::RevokeOfOneself.status())
            },
            features::admin_permissions::RevokeOutcome::NoLiveGrant => {
                Err(crate::grpc::admin::refusal::Refusal::NoLiveGrant.status())
            },
        }
    }

    type ListPermissionsMode = Audited;

    async fn list_permissions(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListPermissionsRequest>,
    ) -> Recorded<crate::proto::admin::ListPermissionsResponse> {
        let recorded = call.run(
            parse_listed_permissions(request.into_inner()),
            async |connection, permitted, &(holder, after, status)| {
                let listed =
                    features::admin_permissions::list(connection, permitted, holder, after, status);
                Ok(match listed.await? {
                    features::admin_permissions::ListOutcome::Listed(page) => Ok(page),
                    features::admin_permissions::ListOutcome::NoAdmin => {
                        Err(crate::grpc::admin::refusal::Refusal::NoAdmin.status())
                    },
                })
            },
        );
        recorded.await.map(|features::admin_permissions::Page { grants, next_after }| {
            let permissions = grants
                .into_iter()
                .map(|listed| {
                    let features::admin_permissions::Listed {
                        method,
                        granted_at,
                        granter,
                        revocation,
                    } = listed;
                    let granter = match granter {
                        database::queries::admin_user_permissions::Granter::AtCreation => {
                            crate::proto::admin::permission::Granter::AtCreation(())
                        },
                        database::queries::admin_user_permissions::Granter::Host => {
                            crate::proto::admin::permission::Granter::Host(())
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
                        method: method.to_string(),
                        granted_at: Some(timestamp(granted_at)),
                        granter: Some(granter),
                        revocation: revocation.map(|revocation| crate::proto::admin::Revocation {
                            at: Some(timestamp(revocation.at)),
                            by: revocation.by.to_string(),
                        }),
                        retired: method.current().is_none(),
                    }
                })
                .collect();
            tonic::Response::new(crate::proto::admin::ListPermissionsResponse {
                permissions,
                next_after,
            })
        })
    }

    type SetCronEnabledMode = Audited;

    async fn set_cron_enabled(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::SetCronEnabledRequest>,
    ) -> Recorded<crate::proto::admin::SetCronEnabledResponse> {
        let set = parse_cron_switch(admin.0.schedule.as_ref(), request.into_inner());
        let recorded = call.run(set, async |connection, permitted, set| {
            features::crons::set(connection, permitted, *set).await.map(Ok)
        });
        recorded
            .await
            .map(|()| tonic::Response::new(crate::proto::admin::SetCronEnabledResponse {}))
    }

    type ListCronsMode = Audited;

    async fn list_crons(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        _: tonic::Request<crate::grpc::whole::admin::ListCronsRequest>,
    ) -> Recorded<crate::proto::admin::ListCronsResponse> {
        let schedule = std::sync::Arc::clone(&admin.0.schedule);
        let recorded = call.run(Ok(()), async move |connection, permitted, ()| {
            features::crons::list(connection, permitted, schedule.as_ref()).await.map(Ok)
        });
        recorded.await.map(|listed| {
            let crons = listed
                .into_iter()
                .map(|listed| {
                    let features::crons::Listed {
                        key,
                        interval,
                        timeout,
                        default_enabled,
                        switch,
                        latest_run,
                    } = listed;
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
                        default_enabled: Some(default_enabled),
                        latest_run: latest_run.map(cron_run),
                    }
                })
                .collect();
            tonic::Response::new(crate::proto::admin::ListCronsResponse {
                crons,
                enabled_by_default: database::queries::crons::ENABLED_BY_DEFAULT,
            })
        })
    }

    type CreateMcpTokenMode = StepUp;

    async fn create_mcp_token(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::CreateMcpTokenRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::CreateMcpTokenResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: create } =
            admin.prepare_step_up(request, |request| {
                let crate::grpc::whole::admin::CreateMcpTokenRequest { name, expires_at, proof } =
                    request;
                let name = database::queries::mcp_tokens::Name::try_from(name)
                    .map_err(|error| invalid("name", &error))?;
                let expires_at = parse_timestamp("expires_at", expires_at)?;
                Ok((features::mcp_tokens::Create { name, expires_at }, proof))
            })?;
        let outcome = features::mcp_tokens::create(database, &keys, &token, proof, create)
            .await
            .map_err(|error| session_status(&error))?;
        match outcome {
            features::mcp_tokens::CreateOutcome::Created(created) => {
                let features::mcp_tokens::Created { public_id, token } = created;
                Ok(tonic::Response::new(crate::proto::admin::CreateMcpTokenResponse {
                    public_id: public_id.to_string(),
                    token: token.to_text().to_string(),
                }))
            },
            features::mcp_tokens::CreateOutcome::Refused(refused) => {
                Err(permission_refused_status(refused))
            },
            features::mcp_tokens::CreateOutcome::NameTaken => {
                Err(crate::grpc::admin::refusal::Refusal::McpTokenNameTaken.status())
            },
            features::mcp_tokens::CreateOutcome::Expiry(error) => {
                Err(invalid("expires_at", &error))
            },
        }
    }

    type ListMcpTokensMode = Audited;

    async fn list_mcp_tokens(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListMcpTokensRequest>,
    ) -> Recorded<crate::proto::admin::ListMcpTokensResponse> {
        let recorded = call.run(
            parse_listed_mcp_tokens(request.into_inner()),
            async |connection, permitted, &after| {
                features::mcp_tokens::list(connection, permitted, after).await.map(Ok)
            },
        );
        recorded.await.map(|features::mcp_tokens::Page { tokens, next_after }| {
            tonic::Response::new(crate::proto::admin::ListMcpTokensResponse {
                tokens: tokens.into_iter().map(mcp_token_of).collect(),
                next_after: next_after.map(|after| after.to_string()),
            })
        })
    }

    type RevokeMcpTokenMode = Audited;

    async fn revoke_mcp_token(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::RevokeMcpTokenRequest>,
    ) -> Recorded<crate::proto::admin::RevokeMcpTokenResponse> {
        let recorded = call.run(
            parse_revoked_mcp_token(request.into_inner()),
            async |connection, permitted, &public_id| {
                let revoked = features::mcp_tokens::revoke(connection, permitted, public_id);
                Ok(match revoked.await? {
                    features::mcp_tokens::RevokeOutcome::Revoked => Ok(()),
                    features::mcp_tokens::RevokeOutcome::NotFound => {
                        Err(crate::grpc::admin::refusal::Refusal::NoMcpToken.status())
                    },
                    features::mcp_tokens::RevokeOutcome::AlreadyRevoked => {
                        Err(crate::grpc::admin::refusal::Refusal::McpTokenRevoked.status())
                    },
                })
            },
        );
        recorded
            .await
            .map(|()| tonic::Response::new(crate::proto::admin::RevokeMcpTokenResponse {}))
    }

    type ListMcpCallsMode = Audited;

    async fn list_mcp_calls(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListMcpCallsRequest>,
    ) -> Recorded<crate::proto::admin::ListMcpCallsResponse> {
        let request = parse_mcp_call_page(request.into_inner());
        let cipher = std::sync::Arc::clone(&admin.0.cipher);
        let recorded = call.run(request, async move |connection, permitted, request| {
            let listed = features::mcp_calls::list(connection, permitted, &*cipher, request);
            Ok(match listed.await? {
                Ok(page) => mcp_calls_page_response(page, request.order),
                Err(error) => {
                    tracing::error!(%error, "an MCP call's arguments didn't open");
                    Err(tonic::Status::internal("the request failed"))
                },
            })
        });
        recorded.await.map(tonic::Response::new)
    }

    type BeginAddPasskeyMode = SignedIn<{ logged_transactions(1) }>;

    async fn begin_add_passkey(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        _: tonic::Request<crate::grpc::whole::admin::BeginAddPasskeyRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::BeginAddPasskeyResponse>, tonic::Status> {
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
                return Err(crate::grpc::admin::refusal::Refusal::MustChangePassword.status());
            },
            features::admin_passkeys::BeginOutcome::TooMany => {
                return Err(crate::grpc::admin::refusal::Refusal::PasskeysFull.status());
            },
        };
        let features::admin_passkeys::Begun { challenge, user_handle, user_name, excluded } = begun;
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
    }

    type FinishAddPasskeyMode = StepUp;

    async fn finish_add_passkey(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::FinishAddPasskeyRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::FinishAddPasskeyResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: adding } =
            admin.prepare_step_up(request, |request| {
                let crate::grpc::whole::admin::FinishAddPasskeyRequest {
                    name,
                    challenge,
                    client_data_json,
                    attestation_object,
                    proof,
                } = request;
                let name = database::queries::admin_user_passkeys::Name::try_from(name)
                    .map_err(|error| invalid("name", &error))?;
                let challenge = webauthn::Challenge::from_bytes(&challenge)
                    .map_err(|error| invalid("challenge", &error))?;
                Ok((
                    features::admin_passkeys::Adding {
                        name,
                        challenge,
                        client_data_json,
                        attestation_object,
                    },
                    proof,
                ))
            })?;
        let outcome = features::admin_passkeys::finish_add(database, &keys, &token, proof, adding)
            .await
            .map_err(|error| session_status(&error))?;
        match outcome {
            features::admin_passkeys::AddOutcome::Added => {
                Ok(tonic::Response::new(crate::proto::admin::FinishAddPasskeyResponse {}))
            },
            features::admin_passkeys::AddOutcome::Refused(refused) => Err(refused_status(refused)),
            features::admin_passkeys::AddOutcome::Registration(refused) => {
                Err(invalid("registration", &refused))
            },
            features::admin_passkeys::AddOutcome::NoChallenge => {
                Err(crate::grpc::admin::refusal::Refusal::NoChallenge.status())
            },
            features::admin_passkeys::AddOutcome::Expired => {
                Err(crate::grpc::admin::refusal::Refusal::ChallengeExpired.status())
            },
            features::admin_passkeys::AddOutcome::TooMany => {
                Err(crate::grpc::admin::refusal::Refusal::PasskeysFull.status())
            },
            features::admin_passkeys::AddOutcome::NameTaken => {
                Err(crate::grpc::admin::refusal::Refusal::PasskeyNameTaken.status())
            },
            features::admin_passkeys::AddOutcome::CredentialTaken => {
                Err(crate::grpc::admin::refusal::Refusal::CredentialTaken.status())
            },
        }
    }

    type ListPasskeysMode = SignedIn<{ logged_transactions(TRANSACTIONS_READ_THEN_WRITE) }>;

    async fn list_passkeys(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        _: tonic::Request<crate::grpc::whole::admin::ListPasskeysRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ListPasskeysResponse>, tonic::Status> {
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
                return Err(crate::grpc::admin::refusal::Refusal::MustChangePassword.status());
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
    }

    type RemovePasskeyMode = StepUp;

    async fn remove_passkey(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::RemovePasskeyRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RemovePasskeyResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: credential_id } = admin
            .prepare_step_up(request, |request| {
                let crate::grpc::whole::admin::RemovePasskeyRequest { credential_id, proof } =
                    request;
                let credential_id = webauthn::CredentialId::from_bytes(&credential_id)
                    .map_err(|error| invalid("credential_id", &error))?;
                Ok((credential_id, proof))
            })?;
        let outcome =
            features::admin_passkeys::remove(database, &keys, &token, proof, credential_id)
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
                Err(crate::grpc::admin::refusal::Refusal::NoPasskey.status())
            },
        }
    }

    type BeginPasskeySignInMode = Anonymous<{ logged_transactions(0) }>;

    fn begin_passkey_sign_in(
        admin: std::sync::Arc<Admin<S>>,
        (): (),
        request: tonic::Request<crate::grpc::whole::admin::BeginPasskeySignInRequest>,
    ) -> impl Future<
        Output = Result<
            tonic::Response<crate::proto::admin::BeginPasskeySignInResponse>,
            tonic::Status,
        >,
    > + Send
    + 'static {
        let AdminState { database, indexes, relying_party, .. } = &admin.0;
        let crate::grpc::whole::admin::BeginPasskeySignInRequest {} = request.into_inner();
        let response = features::admin_passkey_sign_in::begin(database, indexes)
            .map_err(|error| session_status(&error))
            .map(|challenge| {
                tonic::Response::new(crate::proto::admin::BeginPasskeySignInResponse {
                    challenge: challenge.expose().to_vec(),
                    relying_party_id: relying_party.id().to_owned(),
                    timeout_milliseconds: CHALLENGE_TIMEOUT_MILLISECONDS,
                })
            });
        std::future::ready(response)
    }

    type FinishPasskeySignInMode = Anonymous<{ logged_transactions(1) }>;

    async fn finish_passkey_sign_in(
        admin: std::sync::Arc<Admin<S>>,
        (): (),
        request: tonic::Request<crate::grpc::whole::admin::FinishPasskeySignInRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::FinishPasskeySignInResponse>, tonic::Status>
    {
        let AdminState { database, indexes, trusted_proxies, relying_party, .. } = &admin.0;
        let client_address = client_address(&request, trusted_proxies)?;
        let crate::grpc::whole::admin::FinishPasskeySignInRequest { assertion } =
            request.into_inner();
        let asserted = asserted_of(assertion)?;
        let signing_in = features::admin_passkey_sign_in::SigningIn { asserted, client_address };
        let outcome =
            features::admin_passkey_sign_in::finish(database, indexes, relying_party, signing_in)
                .await
                .map_err(|error| session_status(&error))?;
        match outcome {
            features::admin_sessions::SignInOutcome::SignedIn(signed_in) => {
                let features::admin_sessions::SignedIn { token, password_must_change } = signed_in;
                Ok(tonic::Response::new(crate::proto::admin::FinishPasskeySignInResponse {
                    session_token: token.to_text().as_str().to_owned(),
                    password_must_change,
                }))
            },
            features::admin_sessions::SignInOutcome::Refused => {
                Err(tonic::Status::unauthenticated(PASSKEY_REFUSED))
            },
        }
    }

    type BeginPasskeyStepUpMode = SignedIn<{ logged_transactions(1) }>;

    async fn begin_passkey_step_up(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        _: tonic::Request<crate::grpc::whole::admin::BeginPasskeyStepUpRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::BeginPasskeyStepUpResponse>, tonic::Status>
    {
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
                return Err(crate::grpc::admin::refusal::Refusal::MustChangePassword.status());
            },
            features::admin_passkeys::BeginStepUpOutcome::NoPasskey => {
                return Err(crate::grpc::admin::refusal::Refusal::NoLivePasskey.status());
            },
        };
        let features::admin_passkeys::StepUpBegun { challenge, allowed } = begun;
        Ok(tonic::Response::new(crate::proto::admin::BeginPasskeyStepUpResponse {
            challenge: challenge.expose().to_vec(),
            relying_party_id: relying_party.id().to_owned(),
            allowed_credential_ids: allowed.iter().map(|id| id.expose().to_vec()).collect(),
            timeout_milliseconds: CHALLENGE_TIMEOUT_MILLISECONDS,
        }))
    }

    type RotateKeysetMode = StepUp;

    async fn rotate_keyset(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::RotateKeysetRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::RotateKeysetResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: rotate } =
            admin.prepare_step_up(request, |request| {
                let crate::grpc::whole::admin::RotateKeysetRequest {
                    unit,
                    input_fee,
                    expected_active_keyset_id,
                    proof,
                } = request;
                let unit = match unit {
                    crate::grpc::whole::admin::rotate_keyset_request::Unit::Sat(()) => {
                        database::queries::keysets::MintUnit::Sat
                    },
                };
                let input_fee_parts_per_thousand = match input_fee {
                    crate::grpc::whole::admin::rotate_keyset_request::InputFee::Zero(()) => {
                        database::queries::keysets::InputFeePartsPerThousand::ZERO
                    },
                    crate::grpc::whole::admin::rotate_keyset_request::InputFee::PartsPerThousand(
                        0,
                    ) => {
                        return Err(invalid(
                            "input_fee.parts_per_thousand",
                            &"must be positive; use input_fee.zero for zero fee",
                        ));
                    },
                    crate::grpc::whole::admin::rotate_keyset_request::InputFee::PartsPerThousand(
                        value,
                    ) => database::queries::keysets::InputFeePartsPerThousand::new(value)
                        .map_err(|error| invalid("input_fee.parts_per_thousand", &error))?,
                };
                let expected_active_keyset_id =
                    cashu::KeysetId::from_hex(&expected_active_keyset_id)
                        .map_err(|error| invalid("expected_active_keyset_id", &error))?;
                let expected_active_keyset_id =
                    database::queries::keysets::KeysetIdV2::try_from(expected_active_keyset_id)
                        .map_err(|error| invalid("expected_active_keyset_id", &error))?;
                Ok((
                    features::keysets::Rotate {
                        unit,
                        input_fee_parts_per_thousand,
                        expected_active_keyset_id,
                    },
                    proof,
                ))
            })?;
        let outcome =
            features::keysets::rotate(database, &keys, &admin.0.mint_keys, &token, proof, rotate)
                .await
                .map_err(|error| match error {
                    features::keysets::RotateError::Session(session_error) => {
                        session_status(&session_error)
                    },
                    features::keysets::RotateError::Database(database_error) => {
                        crate::grpc::database_status(&database_error)
                    },
                    features::keysets::RotateError::Derivation(derivation_error) => {
                        tracing::error!(error = %derivation_error, "keyset rotation failed");
                        tonic::Status::internal("the request failed")
                    },
                })?;
        match outcome {
            features::keysets::RotateOutcome::Rotated(keyset) => {
                let response_unit = match keyset.unit() {
                    database::queries::keysets::MintUnit::Sat => {
                        crate::proto::admin::rotate_keyset_response::Unit::Sat(())
                    },
                };
                Ok(tonic::Response::new(crate::proto::admin::RotateKeysetResponse {
                    keyset_id: keyset.keyset_id().to_hex(),
                    unit: Some(response_unit),
                    derivation_index: keyset.derivation_index().get(),
                    input_fee_parts_per_thousand: keyset.input_fee_parts_per_thousand().get(),
                }))
            },
            features::keysets::RotateOutcome::Refused(refused) => {
                Err(permission_refused_status(refused))
            },
            features::keysets::RotateOutcome::NoActiveKeyset => {
                Err(crate::grpc::admin::refusal::Refusal::NoActiveKeyset.status())
            },
            features::keysets::RotateOutcome::ActiveKeysetChanged => {
                Err(crate::grpc::admin::refusal::Refusal::ActiveKeysetChanged.status())
            },
            features::keysets::RotateOutcome::DerivationIndexExhausted => {
                Err(crate::grpc::admin::refusal::Refusal::DerivationIndexExhausted.status())
            },
        }
    }

    type ListPendingMeltsMode = Audited;

    async fn list_pending_melts(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListPendingMeltsRequest>,
    ) -> Recorded<crate::proto::admin::ListPendingMeltsResponse> {
        let after = parse_pending_melt_cursor(request.into_inner());
        let recorded = call.run(after, async |connection, permitted, after| {
            features::melt::list_pending_melts(connection, permitted, *after).await.map(Ok)
        });
        recorded.await.map(|page| {
            let melts = page
                .melts
                .into_iter()
                .map(|pending| {
                    let features::melt::PendingMelt { quote, outbox_state } = pending;
                    let (outbox_state, dead_revivals) = match outbox_state {
                        database::queries::outbox::MessageState::Live => {
                            (crate::proto::admin::OutboxState::Live, None)
                        },
                        database::queries::outbox::MessageState::Dead { revivals } => {
                            (crate::proto::admin::OutboxState::Dead, Some(revivals))
                        },
                        database::queries::outbox::MessageState::Expired => {
                            (crate::proto::admin::OutboxState::Expired, None)
                        },
                        database::queries::outbox::MessageState::Finished => {
                            (crate::proto::admin::OutboxState::Finished, None)
                        },
                    };
                    crate::proto::admin::PendingMelt {
                        id: *quote.id(),
                        unit: quote.unit().to_string(),
                        amount: quote.amount(),
                        fee_reserve: quote.fee_reserve(),
                        payment_hash: quote.payment_hash().to_hex(),
                        created_at: Some(timestamp(quote.created_at())),
                        pending_at: Some(timestamp(quote.pending_at())),
                        expires_at: Some(timestamp(quote.expires_at())),
                        pay_message_id: *quote.pay_message_id(),
                        outbox_state: outbox_state.into(),
                        dead_revivals,
                        quote_digest: quote.quote_digest().to_hex(),
                        state_version: quote.state_version(),
                    }
                })
                .collect();
            let next_after = page.next_after.map(|cursor| crate::proto::admin::PendingMeltCursor {
                pending_at: Some(timestamp(cursor.pending_at)),
                id: *cursor.id,
            });
            tonic::Response::new(crate::proto::admin::ListPendingMeltsResponse {
                melts,
                next_after,
            })
        })
    }

    type ReconcileStuckMeltMode = StepUp;

    async fn reconcile_stuck_melt(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::ReconcileStuckMeltRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::ReconcileStuckMeltResponse>, tonic::Status>
    {
        let prepared = admin.prepare_step_up(request, parse_reconciliation)?;
        let outcome = admin.reconcile_melt(&token, prepared).await?;
        Ok(tonic::Response::new(crate::proto::admin::ReconcileStuckMeltResponse {
            outcome: Some(outcome),
        }))
    }

    type ListDeadMessagesMode = Audited;

    async fn list_dead_messages(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListDeadMessagesRequest>,
    ) -> Recorded<crate::proto::admin::ListDeadMessagesResponse> {
        let listed = parse_dead_message_page(admin.0.outbox_addresses, request.into_inner());
        let recorded = call.run(listed, async |connection, permitted, &(address, after)| {
            let page =
                features::admin_outbox::list_dead_messages(connection, permitted, address, after);
            Ok(dead_messages_page_response(page.await?))
        });
        recorded.await.map(tonic::Response::new)
    }

    type ReviveMessageMode = Audited;

    async fn revive_message(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ReviveMessageRequest>,
    ) -> Recorded<crate::proto::admin::ReviveMessageResponse> {
        let id = message_id_of("id", request.into_inner().id);
        let recorded = call.run(id, async move |connection, permitted, id| {
            let addresses = admin.0.outbox_addresses;
            let revived =
                features::admin_outbox::revive_message(connection, permitted, *id, addresses);
            Ok(match revived.await? {
                database::queries::outbox::Revival::Revived => Ok(()),
                database::queries::outbox::Revival::PastItsExpiry { .. } => {
                    Err(crate::grpc::admin::refusal::Refusal::DeadMessageExpired.status())
                },
                database::queries::outbox::Revival::NoneDead => {
                    Err(crate::grpc::admin::refusal::Refusal::NoDeadMessage.status())
                },
            })
        });
        recorded.await.map(|()| tonic::Response::new(crate::proto::admin::ReviveMessageResponse {}))
    }

    type DismissMessageMode = Audited;

    async fn dismiss_message(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::DismissMessageRequest>,
    ) -> Recorded<crate::proto::admin::DismissMessageResponse> {
        let id = parse_dismissal(request.into_inner());
        let recorded = call.run(id, async |connection, permitted, id| {
            let dismissed = features::admin_outbox::dismiss_message(connection, permitted, *id);
            Ok(match dismissed.await? {
                features::admin_outbox::DismissMessageOutcome::Dismissed => Ok(()),
                features::admin_outbox::DismissMessageOutcome::NotDead => {
                    Err(crate::grpc::admin::refusal::Refusal::MessageNotDead.status())
                },
                features::admin_outbox::DismissMessageOutcome::PendingMelt => {
                    Err(crate::grpc::admin::refusal::Refusal::MessageHasPendingMelt.status())
                },
            })
        });
        recorded
            .await
            .map(|()| tonic::Response::new(crate::proto::admin::DismissMessageResponse {}))
    }

    type ListKeysetsMode = Audited;

    async fn list_keysets(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        _: tonic::Request<crate::grpc::whole::admin::ListKeysetsRequest>,
    ) -> Recorded<crate::proto::admin::ListKeysetsResponse> {
        let recorded = call.run(Ok(()), async |connection, permitted, ()| {
            features::keysets::list_for_admin(connection, permitted).await.map(Ok)
        });
        recorded.await.map(|keysets| {
            let keysets = keysets
                .into_iter()
                .map(|keyset| {
                    let unit = match keyset.unit() {
                        database::queries::keysets::MintUnit::Sat => {
                            crate::proto::admin::keyset::Unit::Sat(())
                        },
                    };
                    let status = match keyset {
                        database::queries::keysets::Keyset::Active(_) => {
                            crate::proto::admin::keyset::Status::Active(())
                        },
                        database::queries::keysets::Keyset::Deactivated(deactivated) => {
                            crate::proto::admin::keyset::Status::DeactivatedAt(timestamp(
                                deactivated.deactivated_at(),
                            ))
                        },
                    };
                    crate::proto::admin::Keyset {
                        keyset_id: keyset.keyset_id().to_hex(),
                        unit: Some(unit),
                        derivation_index: keyset.derivation_index().get(),
                        input_fee_parts_per_thousand: keyset.input_fee_parts_per_thousand().get(),
                        created_at: Some(timestamp(keyset.created_at())),
                        status: Some(status),
                    }
                })
                .collect();
            tonic::Response::new(crate::proto::admin::ListKeysetsResponse { keysets })
        })
    }

    type ListAdminLogsMode = Audited;

    async fn list_admin_logs(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListAdminLogsRequest>,
    ) -> Recorded<crate::proto::admin::ListAdminLogsResponse> {
        let request = parse_admin_log_page(request.into_inner());
        let cipher = std::sync::Arc::clone(&admin.0.cipher);
        let recorded =
            call.run(request, async move |connection, permitted, (request, personal)| {
                let listed = features::admin_logs::list(connection, permitted, &*cipher, request);
                Ok(match listed.await? {
                    Ok(page) => admin_logs_page_response(page, request.order, *personal),
                    Err(error) => {
                        tracing::error!(%error, "an admin log's body didn't open");
                        Err(tonic::Status::internal("the request failed"))
                    },
                })
            });
        recorded.await.map(tonic::Response::new)
    }

    type ListAdminsMode = Audited;

    async fn list_admins(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        request: tonic::Request<crate::grpc::whole::admin::ListAdminsRequest>,
    ) -> Recorded<crate::proto::admin::ListAdminsResponse> {
        let listed = parse_admin_page(request.get_ref());
        let cipher = std::sync::Arc::clone(&admin.0.cipher);
        let recorded = call.run(listed, async move |connection, permitted, listed| {
            let AdminPage { after, active_only, personal } = *listed;
            let page = features::admins::list(connection, permitted, &*cipher, after, active_only);
            Ok(page.await?.map(|page| (page, personal)).map_err(|error| {
                tracing::error!(%error, "an admin's email couldn't be read");
                tonic::Status::internal("the request failed")
            }))
        });
        recorded.await.map(|(page, personal)| {
            let admins = page
                .admins
                .into_iter()
                .map(|listed| crate::proto::admin::Admin {
                    public_id: listed.public_id.to_string(),
                    email: personal.email(listed.email.as_str()),
                    created_at: Some(timestamp(listed.created_at)),
                    deactivated_at: listed.deactivated_at.map(timestamp),
                })
                .collect();
            let next_after = page.next_after.map(|id| i64::from(*id));
            tonic::Response::new(crate::proto::admin::ListAdminsResponse { admins, next_after })
        })
    }

    type GetSolvencyMode = Audited;

    async fn get_solvency(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        _: tonic::Request<crate::grpc::whole::admin::GetSolvencyRequest>,
    ) -> Recorded<crate::proto::admin::GetSolvencyResponse> {
        let recorded = call.run_alongside(
            Ok(()),
            async |connection, permitted, ()| {
                features::solvency::report_for_admin(connection, permitted).await.map(Ok)
            },
            async || {
                tokio::join!(
                    admin.0.reserves.reserve_balances(),
                    features::solvency::paying_account_status(admin.0.paying_account.as_deref()),
                )
            },
        );
        recorded.await.map(|(report, (balances, paying_account))| {
            let reserves = features::solvency::reserves_against(&report, balances);
            let liabilities_max = admin.0.mint_limits.liabilities_max();
            let keysets = report
                .keysets
                .into_iter()
                .map(|keyset| crate::proto::admin::KeysetSolvency {
                    keyset_id: keyset.keyset_id.to_hex(),
                    unit: keyset.unit.to_string(),
                    issued_satoshis: keyset.issued_satoshis,
                    spent_satoshis: keyset.spent_satoshis,
                    outstanding_satoshis: keyset.outstanding_satoshis,
                })
                .collect();
            let ledger_anomalies = report
                .ledger_anomalies
                .into_iter()
                .map(|anomaly| crate::proto::admin::KeysetLedgerAnomaly {
                    keyset_id: anomaly.keyset_id.to_hex(),
                    unit: anomaly.unit.to_string(),
                    issued_satoshis: anomaly.issued_satoshis,
                    spent_satoshis: anomaly.spent_satoshis,
                    excess_spent_satoshis: anomaly.excess_spent_satoshis,
                })
                .collect();
            let (channel_balance, evaluation) = match reserves {
                features::solvency::ReserveBalanceStatus::Available(evaluation) => {
                    let balances = evaluation.reserves();
                    let channel =
                        crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(
                            balances.channel_local_satoshis,
                        );
                    let summary = crate::proto::admin::SolvencyEvaluation {
                        channel_pending_open_satoshis: balances.channel_pending_open_satoshis,
                        channel_unsettled_satoshis: balances.channel_unsettled_satoshis,
                        onchain_confirmed_satoshis: balances.onchain_confirmed_satoshis,
                        onchain_unconfirmed_satoshis: balances.onchain_unconfirmed_satoshis,
                        total_reserves_satoshis: evaluation.total_reserves_satoshis(),
                        solvent: evaluation.is_solvent(),
                        deficit_satoshis: evaluation.deficit_satoshis(),
                        limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                            channel_limbo_satoshis: balances.channel_limbo_satoshis,
                            uncovered_deficit_satoshis: evaluation.uncovered_deficit_satoshis(),
                        }),
                    };
                    (channel, Some(summary))
                },
                features::solvency::ReserveBalanceStatus::ChannelOnly(local) => (
                    crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(local),
                    None,
                ),
                features::solvency::ReserveBalanceStatus::Unavailable => (
                    crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(()),
                    None,
                ),
            };
            tonic::Response::new(crate::proto::admin::GetSolvencyResponse {
                keysets,
                total_outstanding_satoshis: report.total_outstanding_satoshis,
                ledger_anomalies,
                channel_balance: Some(channel_balance),
                paid_unminted_satoshis: report.paid_unminted_satoshis,
                pending_melt_amount_satoshis: report.pending_melt_amount_satoshis,
                pending_melt_fee_reserve_satoshis: report.pending_melt_fee_reserve_satoshis,
                total_liabilities_satoshis: Some(report.total_liabilities_satoshis),
                evaluation,
                liabilities_max_satoshis: liabilities_max.map(std::num::NonZeroU64::get),
                paying_account: Some(paying_account_of(paying_account)),
            })
        })
    }

    type GetControlsMode = Audited;

    async fn get_controls(
        admin: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        _: tonic::Request<crate::grpc::whole::admin::GetControlsRequest>,
    ) -> Recorded<crate::proto::admin::GetControlsResponse> {
        let recorded = call.run(Ok(()), async |connection, permitted, ()| {
            features::operational_controls::get(connection, permitted).await.map(Ok)
        });
        recorded.await.map(|reported| {
            tonic::Response::new(controls_response(
                reported,
                &admin.0.operator_info,
                &admin.0.mint_limits,
                &admin.0.melt_limits,
            ))
        })
    }

    type SetControlsMode = StepUp;

    async fn set_controls(
        admin: std::sync::Arc<Admin<S>>,
        token: features::admin_sessions::Token,
        request: tonic::Request<crate::grpc::whole::admin::SetControlsRequest>,
    ) -> Result<tonic::Response<crate::proto::admin::SetControlsResponse>, tonic::Status> {
        let PreparedStepUp { database, keys, proof, payload: update } =
            admin.prepare_step_up(request, parse_controls_update)?;
        let set = features::operational_controls::set(database, &keys, &token, proof, update);
        let versioned = match set.await.map_err(|error| session_status(&error))? {
            features::operational_controls::SetOutcome::Set(versioned) => versioned,
            features::operational_controls::SetOutcome::Refused(refused) => {
                return Err(permission_refused_status(refused));
            },
        };
        admin.0.operational_controls.update(versioned.clone());
        let effective_motd = versioned.snapshot.effective_motd(&admin.0.operator_info);
        let effective_motd = effective_motd.map(|motd| motd.as_str().to_owned());
        Ok(tonic::Response::new(crate::proto::admin::SetControlsResponse {
            mint_disabled: versioned.snapshot.mint_disabled,
            melt_disabled: versioned.snapshot.melt_disabled,
            motd: versioned.snapshot.motd.map(|motd| motd.as_str().to_owned()),
            effective_motd,
        }))
    }

    type GetActivityMode = Audited;

    async fn get_activity(
        _: std::sync::Arc<Admin<S>>,
        call: crate::grpc::admin::audited::PermittedCall,
        _: tonic::Request<crate::grpc::whole::admin::GetActivityRequest>,
    ) -> Recorded<crate::proto::admin::GetActivityResponse> {
        let recorded = call.run(Ok(()), async |connection, permitted, ()| {
            features::activity::report_for_admin(connection, permitted).await.map(Ok)
        });
        recorded.await.map(|activity| {
            let days = activity
                .days
                .into_iter()
                .map(|day| crate::proto::admin::ActivityDay {
                    start: Some(timestamp(day.start)),
                    mints: day.mints,
                    minted_satoshis: day.minted_satoshis,
                    melts: day.melts,
                    melted_satoshis: day.melted_satoshis,
                    melt_fees_satoshis: day.melt_fees_satoshis,
                })
                .collect();
            let errors = crate::proto::admin::ActivityErrors {
                failed_cron_runs: activity.errors.failed_cron_runs,
                dead_messages: activity.errors.dead_messages,
                unavailable_payments: activity.errors.unavailable_payments,
            };
            tonic::Response::new(crate::proto::admin::GetActivityResponse {
                days,
                errors: Some(errors),
            })
        })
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
    let logged = Logged::<S, Handlers>::new(Admin(state), calls.clone());
    let admin = crate::proto::admin::admin_service_server::AdminServiceServer::new(logged)
        .max_decoding_message_size(features::admin_logs::BODY_BYTES_MAX);
    AdminRoutes { routes: tonic::service::Routes::new(admin), calls }
}

#[cfg(test)]
mod tests {
    fn details(status: &tonic::Status) -> (String, Vec<(String, String)>) {
        let info = tonic_types::StatusExt::get_details_error_info(status).unwrap();
        assert_eq!(info.domain, "serialmint.admin.v1.AdminService");
        let mut metadata: Vec<_> = info.metadata.into_iter().collect();
        metadata.sort();
        (info.reason, metadata)
    }

    fn expected(reason: &str, metadata: &[(&str, &str)]) -> (String, Vec<(String, String)>) {
        let metadata = metadata.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned()));
        (reason.to_owned(), metadata.collect())
    }

    #[test]
    fn an_invalid_field_is_named_in_the_details_and_still_in_the_message() {
        let reconcile = |id, pay_message_id, payment_hash: &str, reason: &str, settle| {
            crate::grpc::admin::parse_reconciliation(
                crate::grpc::whole::admin::ReconcileStuckMeltRequest {
                    id,
                    expected_pay_message_id: pay_message_id,
                    expected_payment_hash: payment_hash.to_owned(),
                    reason: reason.to_owned(),
                    resolution:
                        crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution::Settle(
                            settle,
                        ),
                    proof: step_up_proof(),
                },
            )
            .err()
            .unwrap()
        };
        let settle = |preimage: &str, fee_paid_satoshis| {
            let preimage = preimage.to_owned();
            crate::grpc::whole::admin::SettleStuckMelt { preimage, fee_paid_satoshis }
        };
        let hex = "11".repeat(32);
        let settled = || settle(&hex, Some(0));
        let public_id = "hunter2".to_owned();
        let unparsed: Result<database::types::Uuidv7, _> = crate::parse::parse!(public_id);
        let cases = [
            (reconcile(0, 1, &hex, "why", settled()), "id"),
            (reconcile(1, 0, &hex, "why", settled()), "expected_pay_message_id"),
            (reconcile(1, 1, "zz", "why", settled()), "expected_payment_hash"),
            (reconcile(1, 1, &hex, " ", settled()), "reason"),
            (reconcile(1, 1, &hex, &"a".repeat(1025), settled()), "reason"),
            (reconcile(1, 1, &hex, "why", settle("zz", Some(0))), "resolution.settle.preimage"),
            (
                reconcile(1, 1, &hex, "why", settle(&hex, None)),
                "resolution.settle.fee_paid_satoshis",
            ),
            (
                reconcile(1, 1, &hex, "why", settle(&hex, Some(u64::MAX))),
                "resolution.settle.fee_paid_satoshis",
            ),
            (crate::grpc::admin::invalid("set", &"empty"), "set"),
            (unparsed.unwrap_err().into(), "public_id"),
        ];
        for (status, field) in cases {
            assert_eq!(status.code(), tonic::Code::InvalidArgument, "{field}");
            assert!(status.message().starts_with(field), "{field}: {}", status.message());
            assert_eq!(details(&status), expected("INVALID_FIELD", &[("field", field)]));
        }
    }

    #[test]
    fn a_pending_melt_cursor_starts_at_the_epoch_and_a_log_bound_at_year_1() {
        let after = |seconds, nanos| {
            let pending_at = prost_types::Timestamp { seconds, nanos };
            let cursor = crate::grpc::whole::admin::PendingMeltCursor { pending_at, id: 7 };
            crate::grpc::admin::parse_pending_melt_cursor(
                crate::grpc::whole::admin::ListPendingMeltsRequest { after: Some(cursor) },
            )
        };
        let epoch = after(0, 0).unwrap().unwrap();
        assert_eq!((epoch.pending_at, *epoch.id), (time::OffsetDateTime::UNIX_EPOCH, 7));
        assert_eq!(*after(1, 0).unwrap().unwrap().id, 7);
        assert_eq!(after(-1, 0).unwrap_err().code(), tonic::Code::InvalidArgument);

        let from = |seconds| {
            crate::grpc::admin::parse_admin_log_page(
                crate::grpc::whole::admin::ListAdminLogsRequest {
                    after: None,
                    page_size: None,
                    before: None,
                    order: None,
                    methods: Vec::new(),
                    admin_public_id: None,
                    response_codes: Vec::new(),
                    from: Some(prost_types::Timestamp { seconds, nanos: 0 }),
                    to: None,
                    mutations_only: None,
                    redact_personal_data: None,
                },
            )
        };
        let year_1 = time::macros::datetime!(0001-01-01 00:00 UTC).unix_timestamp();
        let (_, personal) = from(year_1).unwrap();
        assert_eq!(personal, crate::grpc::admin::kept::PersonalData::Kept);
        assert_eq!(from(year_1 - 1).unwrap_err().code(), tonic::Code::InvalidArgument);
    }

    #[test]
    fn the_limits_on_the_wire_are_the_ones_the_mint_runs_with() {
        let minutes = std::time::Duration::from_mins;
        let cap = std::num::NonZeroU64::new(500_000);
        let mint = features::mint::MintLimits::new(2, 1_000, minutes(10)).unwrap();
        let mint = mint.with_liabilities_max(cap);
        let melt = features::melt::MeltLimits::new(3, 2_000, minutes(1), 2, 100).unwrap();
        let expected = crate::proto::admin::OperationalLimits {
            mint_min_satoshis: 2,
            mint_max_satoshis: 1_000,
            mint_quote_life: Some(prost_types::Duration { seconds: 600, nanos: 0 }),
            melt_min_satoshis: 3,
            melt_max_satoshis: 2_000,
            melt_quote_life: Some(prost_types::Duration { seconds: 60, nanos: 0 }),
            liabilities_max_satoshis: Some(500_000),
        };
        assert!(crate::grpc::admin::operational_limits(&mint, &melt) == expected);

        let uncapped =
            crate::grpc::admin::operational_limits(&mint.with_liabilities_max(None), &melt);
        assert_eq!(uncapped.liabilities_max_satoshis, None);
    }

    #[test]
    fn get_controls_reports_the_configured_motd_or_its_absence_under_any_override() {
        let minutes = std::time::Duration::from_mins;
        let mint = features::mint::MintLimits::new(1, 1_000, minutes(10)).unwrap();
        let melt = features::melt::MeltLimits::new(1, 1_000, minutes(1), 2, 100).unwrap();
        let motd = |text: &str| features::info::Motd::try_from(text.to_owned()).unwrap();
        let response = |override_motd: Option<&str>, startup_motd: Option<&str>| {
            let reported = features::operational_controls::Reported {
                snapshot: features::operational_controls::Snapshot {
                    mint_disabled: false,
                    melt_disabled: false,
                    motd: override_motd.map(motd),
                },
                last_change: None,
            };
            let operator = features::info::OperatorInfo {
                motd: startup_motd.map(motd),
                ..features::info::OperatorInfo::default()
            };
            crate::grpc::admin::controls_response(reported, &operator, &mint, &melt)
        };
        let text = |text: &str| {
            crate::proto::admin::get_controls_response::ConfiguredMotd::ConfiguredMotdText(
                text.to_owned(),
            )
        };
        let unset =
            crate::proto::admin::get_controls_response::ConfiguredMotd::ConfiguredMotdUnset(());

        let overridden = response(Some("Maintenance pause"), Some("Welcome"));
        assert_eq!(overridden.motd.as_deref(), Some("Maintenance pause"));
        assert_eq!(overridden.effective_motd.as_deref(), Some("Maintenance pause"));
        assert!(overridden.configured_motd == Some(text("Welcome")));

        let fallback = response(None, Some("Welcome"));
        assert_eq!(fallback.motd, None);
        assert_eq!(fallback.effective_motd.as_deref(), Some("Welcome"));
        assert!(fallback.configured_motd == Some(text("Welcome")));

        let override_only = response(Some("Maintenance pause"), None);
        assert_eq!(override_only.motd.as_deref(), Some("Maintenance pause"));
        assert_eq!(override_only.effective_motd.as_deref(), Some("Maintenance pause"));
        assert!(override_only.configured_motd == Some(unset.clone()));

        let empty = response(None, None);
        assert_eq!(empty.motd, None);
        assert_eq!(empty.effective_motd, None);
        assert!(empty.configured_motd == Some(unset));
    }

    #[test]
    fn a_reason_and_a_timestamp_are_refused_just_past_their_limits() {
        let reason = "a".repeat(crate::grpc::admin::RECONCILE_REASON_BYTES_MAX);
        crate::grpc::admin::check_audit_reason(&reason).unwrap();
        let refused = crate::grpc::admin::check_audit_reason(&format!("{reason}a")).unwrap_err();
        assert_eq!(refused.message(), "reason: must be at most 1024 bytes");

        let at = |nanos| {
            let timestamp = prost_types::Timestamp { seconds: 0, nanos };
            crate::grpc::admin::parse_exact_timestamp("from", timestamp)
        };
        assert_eq!(at(999_999_999).unwrap().nanosecond(), 999_999_999);
        for nanos in [-1, 1_000_000_000] {
            let refused = at(nanos).unwrap_err();
            assert_eq!(refused.message(), "from: nanos is from 0 to 999999999");
            assert_eq!(details(&refused), expected("INVALID_FIELD", &[("field", "from")]));
        }
    }

    #[test]
    fn a_refusal_carries_its_reason_and_what_recovers_from_it() {
        let permission = features::admin_permissions::Permission::ROTATE_KEYSET;
        let forbidden = "/serialmint.admin.v1.AdminService/RotateKeyset";
        let addresses = ["melt-pay-requested", "a-queue"].map(features::outbox::Address::new);
        let cases = [
            (
                crate::grpc::admin::permission_refused_status(
                    features::admin_permissions::Refused::Forbidden(permission),
                ),
                tonic::Code::PermissionDenied,
                crate::grpc::admin::FORBIDDEN,
                expected("FORBIDDEN", &[("permission", forbidden)]),
            ),
            (
                crate::grpc::admin::permission_recheck_status(
                    features::admin_permissions::PermissionRefused::Forbidden(permission),
                ),
                tonic::Code::PermissionDenied,
                crate::grpc::admin::FORBIDDEN,
                expected("FORBIDDEN", &[("permission", forbidden)]),
            ),
            (
                crate::grpc::admin::refused_status(
                    features::admin_step_up::Refused::MustChangePassword,
                ),
                tonic::Code::PermissionDenied,
                crate::grpc::admin::MUST_CHANGE,
                expected("MUST_CHANGE_PASSWORD", &[]),
            ),
            (
                crate::grpc::admin::refusal::Refusal::ActiveKeysetChanged.status(),
                tonic::Code::FailedPrecondition,
                crate::grpc::admin::ACTIVE_KEYSET_CHANGED,
                expected("ACTIVE_KEYSET_CHANGED", &[("field", "expected_active_keyset_id")]),
            ),
            (
                crate::grpc::admin::refusal::Refusal::MeltPaymentHashMismatch.status(),
                tonic::Code::FailedPrecondition,
                crate::grpc::admin::MELT_PAYMENT_HASH_MISMATCH,
                expected("MELT_PAYMENT_HASH_MISMATCH", &[("field", "expected_payment_hash")]),
            ),
            (
                crate::grpc::admin::refusal::not_an_outbox_address(&addresses),
                tonic::Code::InvalidArgument,
                crate::grpc::admin::NOT_AN_OUTBOX_ADDRESS,
                expected(
                    "NOT_AN_OUTBOX_ADDRESS",
                    &[("field", "address"), ("outbox_addresses", "melt-pay-requested,a-queue")],
                ),
            ),
        ];
        for (status, code, message, detail) in cases {
            assert_eq!((status.code(), status.message()), (code, message));
            assert_eq!(details(&status), detail, "{message}");
        }
    }

    #[test]
    fn a_refused_credential_carries_no_details() {
        let wrong = |refused| crate::grpc::admin::refused_status(refused);
        for (status, message) in [
            (crate::grpc::admin::sign_in_refused(), crate::grpc::admin::REFUSED),
            (
                wrong(features::admin_step_up::Refused::WrongCredentials),
                crate::grpc::admin::FRESH_REFUSED,
            ),
            (
                wrong(features::admin_step_up::Refused::WrongPasskey),
                crate::grpc::admin::WRONG_PASSKEY,
            ),
        ] {
            assert_eq!(status.message(), message);
            assert!(status.details().is_empty(), "{message}");
        }
    }

    #[test]
    fn permission_recheck_preserves_each_refusal_code_and_message() {
        let cases = [
            (
                features::admin_permissions::PermissionRefused::NoSession,
                tonic::Code::Unauthenticated,
                crate::grpc::admin::NO_SESSION,
            ),
            (
                features::admin_permissions::PermissionRefused::MustChangePassword,
                tonic::Code::PermissionDenied,
                crate::grpc::admin::MUST_CHANGE,
            ),
            (
                features::admin_permissions::PermissionRefused::Forbidden(
                    features::admin_permissions::Permission::LIST_KEYSETS,
                ),
                tonic::Code::PermissionDenied,
                crate::grpc::admin::FORBIDDEN,
            ),
        ];
        for (refused, code, message) in cases {
            let status = crate::grpc::admin::permission_recheck_status(refused);
            assert_eq!(status.code(), code);
            assert_eq!(status.message(), message);
        }
    }

    #[test]
    fn log_bounds_preserve_the_fraction_that_stored_timestamps_drop() {
        let timestamp = prost_types::Timestamp { seconds: 1, nanos: 123_456_789 };
        let exact = crate::grpc::admin::parse_exact_timestamp("from", timestamp).unwrap();
        let stored = crate::grpc::admin::parse_timestamp("expires_at", timestamp).unwrap();
        assert_eq!(exact.unix_timestamp_nanos(), 1_123_456_789);
        assert_eq!(stored.unix_timestamp_nanos(), 1_123_456_000);
    }

    #[test]
    fn logged_requests_fit_the_limit_after_protobuf_encoding() {
        use prost::Message as _;

        let limit = features::admin_logs::BODY_BYTES_MAX;
        let request = crate::proto::admin::ListAdminLogsRequest {
            response_codes: vec![0; limit - 4],
            ..Default::default()
        };
        assert_eq!(request.encoded_len(), limit);
        let log = crate::grpc::admin::LogCall::from_request(&tonic::Request::new(request)).unwrap();
        assert_eq!(log.body.len(), limit);

        let wire = [0x38, 0xff, 0xff, 0xff, 0xff, 0x0f].repeat(limit / 6);
        let request = crate::proto::admin::ListAdminLogsRequest::decode(&wire[..]).unwrap();
        assert!(wire.len() <= limit);
        assert!(request.encoded_len() > limit);
        let error =
            crate::grpc::admin::LogCall::from_request(&tonic::Request::new(request)).err().unwrap();
        assert_eq!(error.code(), tonic::Code::ResourceExhausted);
    }

    #[test]
    fn admin_logs_resume_at_the_last_row_that_fits_in_either_direction() {
        let mut log = crate::proto::admin::AdminLog {
            id: 1,
            request_body: vec![1; features::admin_logs::BODY_BYTES_MAX],
            ..Default::default()
        };
        let row_bytes = crate::grpc::admin::PAGE_RESPONSE_BYTES_MAX / 64;
        let excess = prost::encoding::message::encoded_len(1, &log) - row_bytes;
        log.request_body.truncate(log.request_body.len() - excess);
        assert_eq!(prost::encoding::message::encoded_len(1, &log), row_bytes);
        let row = |id| crate::proto::admin::AdminLog { id, ..log.clone() };
        let asc = database::queries::admin_logs::Order::Asc { after: None };
        let desc = database::queries::admin_logs::Order::Desc { before: None };
        let forward = crate::grpc::admin::admin_logs_response(
            (1..=100_u16).map(i64::from).map(row),
            asc,
            false,
        )
        .unwrap();
        assert_eq!(forward.logs.len(), 63);
        assert_eq!(forward.next_after, Some(63));
        assert_eq!(forward.next_before, None);
        let reverse = crate::grpc::admin::admin_logs_response(
            (1..=100_u16).rev().map(i64::from).map(row),
            desc,
            false,
        )
        .unwrap();
        assert_eq!(reverse.logs.len(), 63);
        assert_eq!(reverse.next_after, None);
        assert_eq!(reverse.next_before, Some(38));
        let last =
            crate::grpc::admin::admin_logs_response([row(37)].into_iter(), desc, false).unwrap();
        assert_eq!(last.next_before, None);
        let more =
            crate::grpc::admin::admin_logs_response([row(64)].into_iter(), asc, true).unwrap();
        assert_eq!(more.next_after, Some(64));

        let oversized = crate::proto::admin::AdminLog {
            id: 1,
            request_body: vec![0; crate::grpc::admin::PAGE_RESPONSE_BYTES_MAX],
            ..Default::default()
        };
        let error = crate::grpc::admin::admin_logs_response([oversized].into_iter(), asc, false)
            .err()
            .unwrap();
        assert_eq!(error.code(), tonic::Code::ResourceExhausted);
    }

    #[test]
    fn empty_admin_logs_page_emits_no_continuation_cursors() {
        for order in [
            database::queries::admin_logs::Order::Asc { after: None },
            database::queries::admin_logs::Order::Desc { before: None },
        ] {
            for more in [false, true] {
                let response =
                    crate::grpc::admin::admin_logs_response(std::iter::empty(), order, more)
                        .unwrap();
                assert!(response.logs.is_empty());
                assert_eq!(response.next_after, None);
                assert_eq!(response.next_before, None);
            }
        }
    }

    #[test]
    #[should_panic(expected = "continuation cursor id must be positive")]
    fn bidirectional_page_rejects_non_positive_continuation_cursor() {
        let log = crate::proto::admin::AdminLog { id: 0, ..Default::default() };
        let order = database::queries::admin_logs::Order::Asc { after: None };
        let _ = crate::grpc::admin::admin_logs_response([log].into_iter(), order, true);
    }

    #[test]
    fn dead_messages_resume_after_the_last_payload_that_fits() {
        let mut message = crate::proto::admin::DeadMessage {
            id: 1,
            payload: "a".repeat(database::queries::outbox::PAYLOAD_SIZE_MAX),
            ..Default::default()
        };
        let row_bytes = crate::grpc::admin::PAGE_RESPONSE_BYTES_MAX / 64;
        let excess = prost::encoding::message::encoded_len(1, &message) - row_bytes;
        message.payload.truncate(message.payload.len() - excess);
        assert_eq!(prost::encoding::message::encoded_len(1, &message), row_bytes);
        let row = |id| crate::proto::admin::DeadMessage { id, ..message.clone() };
        let page = crate::grpc::admin::dead_messages_response(
            (1..=100_u16).map(i64::from).map(row),
            Some(100),
        )
        .unwrap();
        assert_eq!(page.messages.len(), 63);
        assert_eq!(page.next_after, Some(63));
        assert!(prost::Message::encoded_len(&page) < 4 * 1024 * 1024);
        let next =
            crate::grpc::admin::dead_messages_response([row(64)].into_iter(), Some(64)).unwrap();
        assert_eq!(next.messages.len(), 1);
        assert_eq!(next.messages[0].id, 64);
        assert_eq!(next.next_after, Some(64));
        let done = crate::grpc::admin::dead_messages_response([row(64)].into_iter(), None).unwrap();
        assert_eq!(done.messages.len(), 1);
        assert_eq!(done.next_after, None);

        let oversized = crate::proto::admin::DeadMessage {
            id: 1,
            payload: "a".repeat(crate::grpc::admin::PAGE_RESPONSE_BYTES_MAX),
            ..Default::default()
        };
        let error = crate::grpc::admin::dead_messages_response([oversized].into_iter(), None)
            .err()
            .unwrap();
        assert_eq!(error.code(), tonic::Code::ResourceExhausted);
        assert_eq!(error.message(), "dead message exceeds the response size limit");
    }

    fn step_up_proof() -> crate::grpc::whole::admin::StepUpProof {
        let second_factor = crate::grpc::whole::admin::password_proof::SecondFactor::None(());
        let password = crate::grpc::whole::admin::PasswordProof {
            password: String::from("pw"),
            second_factor,
        };
        crate::grpc::whole::admin::StepUpProof {
            by: crate::grpc::whole::admin::step_up_proof::By::Password(password),
        }
    }

    #[test]
    fn parse_reconciliation_maps_all_resolution_variants() {
        let request = |resolution| crate::grpc::whole::admin::ReconcileStuckMeltRequest {
            id: 7,
            expected_pay_message_id: 11,
            expected_payment_hash: "11".repeat(32),
            reason: String::from("manual reconcile"),
            resolution,
            proof: step_up_proof(),
        };
        let preimage_hex = "22".repeat(32);
        let expected_preimage =
            database::queries::melt_quotes::PaymentPreimage::from_hex(&preimage_hex).unwrap();
        let expected_fee = database::types::NonNegativeBigint::try_from(5_i64).unwrap();

        let (settled, _) = crate::grpc::admin::parse_reconciliation(request(
            crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution::Settle(
                crate::grpc::whole::admin::SettleStuckMelt {
                    preimage: preimage_hex,
                    fee_paid_satoshis: Some(5),
                },
            ),
        ))
        .unwrap();
        assert_eq!(
            settled.resolution,
            features::melt::ReconcileResolution::Settle {
                preimage: expected_preimage,
                fee_paid_satoshis: expected_fee,
            }
        );

        let (dead, _) = crate::grpc::admin::parse_reconciliation(request(
            crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(
                3,
            ),
        ))
        .unwrap();
        assert_eq!(
            dead.resolution,
            features::melt::ReconcileResolution::Fail(features::melt::InactiveDispatch::Dead {
                revivals: 3,
            })
        );

        let (expired, _) = crate::grpc::admin::parse_reconciliation(request(
            crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution::FailExpired(()),
        ))
        .unwrap();
        assert_eq!(
            expired.resolution,
            features::melt::ReconcileResolution::Fail(features::melt::InactiveDispatch::Expired)
        );

        let (finished, _) = crate::grpc::admin::parse_reconciliation(request(
            crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
        ))
        .unwrap();
        assert_eq!(
            finished.resolution,
            features::melt::ReconcileResolution::Fail(features::melt::InactiveDispatch::Finished)
        );

        let missing_fee = crate::grpc::admin::parse_reconciliation(request(
            crate::grpc::whole::admin::reconcile_stuck_melt_request::Resolution::Settle(
                crate::grpc::whole::admin::SettleStuckMelt {
                    preimage: "22".repeat(32),
                    fee_paid_satoshis: None,
                },
            ),
        ))
        .err()
        .unwrap();
        assert_eq!(missing_fee.code(), tonic::Code::InvalidArgument);
    }

    #[test]
    fn a_handler_s_code_is_logged_as_its_wire_number() {
        for number in 0..17 {
            let code = crate::grpc::admin::logged_code(tonic::Code::from(number));
            assert_eq!(i32::from(i16::from(code)), number);
        }
    }

    #[test]
    fn a_fixed_budget_holds_the_transactions_it_is_made_of_up_to_each_bound() {
        for transactions in
            [crate::grpc::admin::TRANSACTIONS_LOGGED, crate::grpc::admin::TRANSACTIONS_MAX]
        {
            let budget = crate::grpc::admin::fixed_budget(transactions);
            assert_eq!(budget.transactions(), transactions);
        }
    }

    #[test]
    #[should_panic = "every admin RPC opens and answers a log"]
    fn a_fixed_budget_rejects_below_the_logged_minimum() {
        crate::grpc::admin::fixed_budget(crate::grpc::admin::TRANSACTIONS_LOGGED - 1);
    }

    #[test]
    #[should_panic = "every admin RPC is within the max budget"]
    fn a_fixed_budget_rejects_above_the_max() {
        crate::grpc::admin::fixed_budget(crate::grpc::admin::TRANSACTIONS_MAX + 1);
    }

    #[test]
    fn parse_mcp_call_page_validates_cursors_and_filters() {
        let valid = crate::grpc::admin::parse_mcp_call_page(
            crate::grpc::whole::admin::ListMcpCallsRequest {
                after: None,
                page_size: Some(10),
                before: Some(42),
                order: Some(crate::grpc::whole::admin::AdminLogOrder {
                    direction: crate::grpc::whole::admin::admin_log_order::Direction::Desc(()),
                }),
                token_public_id: Some("01955555-5555-7555-8555-555555555555".to_owned()),
                tools: vec![
                    "get_solvency".to_owned(),
                    "get_controls".to_owned(),
                    "get_solvency".to_owned(),
                ],
                outcomes: vec![
                    crate::grpc::whole::admin::McpCallOutcome {
                        kind: crate::grpc::whole::admin::mcp_call_outcome::Kind::Answered(()),
                    },
                    crate::grpc::whole::admin::McpCallOutcome {
                        kind: crate::grpc::whole::admin::mcp_call_outcome::Kind::InvalidArguments(
                            (),
                        ),
                    },
                    crate::grpc::whole::admin::McpCallOutcome {
                        kind: crate::grpc::whole::admin::mcp_call_outcome::Kind::Refused(()),
                    },
                    crate::grpc::whole::admin::McpCallOutcome {
                        kind: crate::grpc::whole::admin::mcp_call_outcome::Kind::Forbidden(()),
                    },
                    crate::grpc::whole::admin::McpCallOutcome {
                        kind: crate::grpc::whole::admin::mcp_call_outcome::Kind::Failed(()),
                    },
                    crate::grpc::whole::admin::McpCallOutcome {
                        kind: crate::grpc::whole::admin::mcp_call_outcome::Kind::Forbidden(()),
                    },
                ],
                from: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
                to: Some(prost_types::Timestamp { seconds: 1_700_000_100, nanos: 0 }),
            },
        )
        .unwrap();
        assert_eq!(
            valid.tools,
            vec![
                database::queries::mcp_calls::ToolName::parse("get_controls").unwrap(),
                database::queries::mcp_calls::ToolName::parse("get_solvency").unwrap(),
            ],
        );
        assert_eq!(valid.outcomes, database::queries::mcp_calls::Outcome::ALL.to_vec());
        assert!(matches!(
            valid.order,
            database::queries::mcp_calls::Order::Desc { before: Some(id) } if *id == 42
        ));

        let year_1 = time::macros::datetime!(0001-01-01 00:00 UTC).unix_timestamp();
        let asc_and_year_1 = crate::grpc::admin::parse_mcp_call_page(
            crate::grpc::whole::admin::ListMcpCallsRequest {
                after: Some(5),
                page_size: None,
                before: None,
                order: Some(crate::grpc::whole::admin::AdminLogOrder {
                    direction: crate::grpc::whole::admin::admin_log_order::Direction::Asc(()),
                }),
                token_public_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                from: Some(prost_types::Timestamp { seconds: year_1, nanos: 0 }),
                to: Some(prost_types::Timestamp { seconds: year_1, nanos: 0 }),
            },
        )
        .unwrap();
        assert!(matches!(
            asc_and_year_1.order,
            database::queries::mcp_calls::Order::Asc { after: Some(id) } if *id == 5
        ));
        assert_eq!(asc_and_year_1.page_size, database::queries::admin_logs::PageSize::DEFAULT);

        let empty = || crate::grpc::whole::admin::ListMcpCallsRequest {
            after: None,
            page_size: None,
            before: None,
            order: None,
            token_public_id: None,
            tools: Vec::new(),
            outcomes: Vec::new(),
            from: None,
            to: None,
        };
        let bad_requests = [
            crate::grpc::whole::admin::ListMcpCallsRequest {
                after: Some(1),
                before: Some(2),
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest { before: Some(2), ..empty() },
            crate::grpc::whole::admin::ListMcpCallsRequest { after: Some(0), ..empty() },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                after: Some(1),
                order: Some(crate::grpc::whole::admin::AdminLogOrder {
                    direction: crate::grpc::whole::admin::admin_log_order::Direction::Desc(()),
                }),
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                before: Some(0),
                order: Some(crate::grpc::whole::admin::AdminLogOrder {
                    direction: crate::grpc::whole::admin::admin_log_order::Direction::Desc(()),
                }),
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest { page_size: Some(0), ..empty() },
            crate::grpc::whole::admin::ListMcpCallsRequest { page_size: Some(101), ..empty() },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                token_public_id: Some("bad".to_owned()),
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                tools: vec!["not a tool".to_owned()],
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                from: Some(prost_types::Timestamp { seconds: year_1 - 1, nanos: 0 }),
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                to: Some(prost_types::Timestamp { seconds: year_1 - 1, nanos: 0 }),
                ..empty()
            },
            crate::grpc::whole::admin::ListMcpCallsRequest {
                from: Some(prost_types::Timestamp { seconds: 1_700_000_100, nanos: 0 }),
                to: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
                ..empty()
            },
        ];
        for request in bad_requests {
            let err = crate::grpc::admin::parse_mcp_call_page(request).unwrap_err();
            assert_eq!(err.code(), tonic::Code::InvalidArgument);
        }
    }

    #[test]
    fn mcp_calls_resume_at_the_last_row_that_fits_in_either_direction() {
        for (outcome, expected_kind) in [
            (
                database::queries::mcp_calls::Outcome::Answered,
                crate::proto::admin::mcp_call_outcome::Kind::Answered(()),
            ),
            (
                database::queries::mcp_calls::Outcome::InvalidArguments,
                crate::proto::admin::mcp_call_outcome::Kind::InvalidArguments(()),
            ),
            (
                database::queries::mcp_calls::Outcome::Refused,
                crate::proto::admin::mcp_call_outcome::Kind::Refused(()),
            ),
            (
                database::queries::mcp_calls::Outcome::Forbidden,
                crate::proto::admin::mcp_call_outcome::Kind::Forbidden(()),
            ),
            (
                database::queries::mcp_calls::Outcome::Failed,
                crate::proto::admin::mcp_call_outcome::Kind::Failed(()),
            ),
        ] {
            assert!(
                crate::grpc::admin::proto_mcp_call_outcome(outcome).kind == Some(expected_kind)
            );
        }

        let mut call = crate::proto::admin::McpCall {
            id: 1,
            arguments: vec![1; features::admin_logs::BODY_BYTES_MAX],
            ..Default::default()
        };
        let row_bytes = crate::grpc::admin::PAGE_RESPONSE_BYTES_MAX / 64;
        let excess = prost::encoding::message::encoded_len(1, &call) - row_bytes;
        call.arguments.truncate(call.arguments.len() - excess);
        assert_eq!(prost::encoding::message::encoded_len(1, &call), row_bytes);
        let row = |id| crate::proto::admin::McpCall { id, ..call.clone() };
        let asc = database::queries::mcp_calls::Order::Asc { after: None };
        let desc = database::queries::mcp_calls::Order::Desc { before: None };

        let forward = crate::grpc::admin::mcp_calls_response(
            (1..=100_u16).map(i64::from).map(row),
            asc,
            false,
        )
        .unwrap();
        assert_eq!(forward.calls.len(), 63);
        assert_eq!(forward.next_after, Some(63));
        assert_eq!(forward.next_before, None);

        let reverse = crate::grpc::admin::mcp_calls_response(
            (1..=100_u16).rev().map(i64::from).map(row),
            desc,
            false,
        )
        .unwrap();
        assert_eq!(reverse.calls.len(), 63);
        assert_eq!(reverse.next_after, None);
        assert_eq!(reverse.next_before, Some(38));

        let last =
            crate::grpc::admin::mcp_calls_response([row(37)].into_iter(), desc, false).unwrap();
        assert_eq!(last.next_before, None);
        assert_eq!(last.next_after, None);

        let more =
            crate::grpc::admin::mcp_calls_response([row(64)].into_iter(), asc, true).unwrap();
        assert_eq!(more.next_after, Some(64));
        assert_eq!(more.next_before, None);

        let oversized = crate::proto::admin::McpCall {
            id: 1,
            arguments: vec![0; crate::grpc::admin::PAGE_RESPONSE_BYTES_MAX],
            ..Default::default()
        };
        let error = crate::grpc::admin::mcp_calls_response([oversized].into_iter(), asc, false)
            .err()
            .unwrap();
        assert_eq!(error.code(), tonic::Code::ResourceExhausted);
    }
}
