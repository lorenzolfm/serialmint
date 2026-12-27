use opentelemetry::trace::TracerProvider as _;
use prost::Message as _;
use seal::Open as _;
use tracing_subscriber::layer::SubscriberExt as _;

const EMAIL: &str = "admin@example.com";

const NEW: &str = "correct horse battery staple";

const NO_FACTOR_TO_SIGN_IN: Option<crate::proto::admin::sign_in_request::SecondFactor> =
    Some(crate::proto::admin::sign_in_request::SecondFactor::None(()));

const NO_FACTOR_TO_CHANGE: Option<crate::proto::admin::change_password_request::SecondFactor> =
    Some(crate::proto::admin::change_password_request::SecondFactor::None(()));

const NO_FACTOR_TO_STEP_UP: Option<crate::proto::admin::password_proof::SecondFactor> =
    Some(crate::proto::admin::password_proof::SecondFactor::None(()));

async fn admin_of(served: &crate::testing::Served, email: &str) -> String {
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        served.test_database.database_url(),
        crate::databases::COMMAND,
        database::Budgeting::WhenScoped,
    );
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
    let email = features::admins::Email::try_from(email.to_owned()).unwrap();
    let pool = database.pool();
    let prepared = features::admins::prepare(&pool, &hasher, &cipher, &indexes, &email);
    let features::admins::PrepareOutcome::Prepared(prepared) = prepared.await.unwrap() else {
        panic!("the email is taken");
    };
    let password = prepared.password().expose().to_owned();
    let host =
        database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())
            .unwrap();
    let created = features::admins::create(&pool, prepared, &host).await.unwrap();
    assert!(matches!(created, features::admins::CreateOutcome::Created(_)));
    password
}

pub(crate) type Client =
    crate::proto::admin::admin_service_client::AdminServiceClient<tonic::transport::Channel>;

pub(crate) async fn client(url: &str) -> Client {
    Client::connect(url.to_owned()).await.unwrap()
}

pub(crate) fn with_token<T>(message: T, token: &str) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    let value = format!("{}{token}", handlers::grpc::admin::BEARER).parse().unwrap();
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
        second_factor: NO_FACTOR_TO_SIGN_IN,
    };
    client.sign_in(request).await.map(tonic::Response::into_inner)
}

pub(crate) async fn who_am_i(client: &mut Client, token: &str) -> Result<String, tonic::Status> {
    let request = with_token(crate::proto::admin::WhoAmIRequest {}, token);
    let response = client.who_am_i(request).await?;
    Ok(response.into_inner().public_id)
}

pub(crate) fn assert_status(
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
    let password = admin_of(&served, EMAIL).await;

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
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;

    let signed_in = sign_in(&mut client, EMAIL, &password).await.unwrap();

    assert!(signed_in.password_must_change);
    let token = signed_in.session_token;
    assert_eq!(token.len(), features::admin_sessions::TOKEN_TEXT_BYTES);
    let early = client
        .who_am_i(with_token(crate::proto::admin::WhoAmIRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(early.password_must_change);
    assert_eq!(uuid::Uuid::parse_str(&early.public_id).unwrap().get_version_num(), 7);
    let refused = client
        .list_permissions(with_token(
            crate::proto::admin::ListPermissionsRequest {
                public_id: early.public_id.clone(),
                after: None,
                status: None,
            },
            &token,
        ))
        .await;
    let must_change = handlers::grpc::admin::MUST_CHANGE;
    assert_status(refused, tonic::Code::PermissionDenied, must_change, &[&token]);
    let change = crate::proto::admin::ChangePasswordRequest {
        current_password: password.clone(),
        new_password: NEW.to_owned(),
        second_factor: NO_FACTOR_TO_CHANGE,
    };
    client.change_password(with_token(change, &token)).await.unwrap();
    let after_change = client
        .who_am_i(with_token(crate::proto::admin::WhoAmIRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(!after_change.password_must_change);
    let public_id = after_change.public_id;
    assert_eq!(public_id, early.public_id);
    let signed_in = sign_in(&mut client, EMAIL, NEW).await.unwrap();
    assert!(!signed_in.password_must_change);
    let ended = who_am_i(&mut client, &token).await;
    assert_status(ended, tonic::Code::Unauthenticated, handlers::grpc::admin::NO_SESSION, &[]);
    let token = signed_in.session_token;
    assert_eq!(who_am_i(&mut client, &token).await.unwrap(), public_id);

    let request = with_token(crate::proto::admin::SignOutRequest {}, &token);
    client.sign_out(request).await.unwrap();

    let refused = who_am_i(&mut client, &token).await;
    assert_status(refused, tonic::Code::Unauthenticated, handlers::grpc::admin::NO_SESSION, &[]);
    let request = with_token(crate::proto::admin::SignOutRequest {}, &token);
    let refused = client.sign_out(request).await;
    assert_status(refused, tonic::Code::Unauthenticated, handlers::grpc::admin::NO_SESSION, &[]);
}

#[tokio::test]
async fn who_am_i_of_a_session_last_seen_a_step_ago_sees_it_again() {
    let served = crate::testing::Served::start().await.unwrap();
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;
    let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
    let look = served.look().await.unwrap();
    let back = "WITH earlier AS (
                  INSERT INTO admin_user_auth_attempts (
                    admin_user_id, email_blind_index, kind, method, outcome, client_address, at
                  )
                  SELECT admin_user_id, email_blind_index, kind, method, outcome,
                    client_address, at - interval '2 minutes'
                  FROM admin_user_auth_attempts
                  RETURNING id, at
                )
                UPDATE admin_sessions
                SET sign_in_attempt_id = earlier.id, created_at = earlier.at,
                  last_seen_at = earlier.at
                FROM earlier";
    assert_eq!(look.execute(back, &[]).await.unwrap(), 1);

    let early = client
        .who_am_i(with_token(crate::proto::admin::WhoAmIRequest {}, &token))
        .await
        .unwrap()
        .into_inner();

    assert!(early.password_must_change);
    let seen = "SELECT last_seen_at - created_at >= interval '2 minutes' FROM admin_sessions";
    assert!(look.query_one(seen, &[]).await.unwrap().get::<_, bool>(0));
}

#[tokio::test]
async fn a_wrong_password_and_an_unknown_email_get_one_error_that_holds_neither() {
    let served = crate::testing::Served::start().await.unwrap();
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;

    let wrong = sign_in(&mut client, EMAIL, "not the password").await;
    let unknown = sign_in(&mut client, "other@example.com", &password).await;

    let refused = handlers::grpc::admin::REFUSED;
    let secrets = ["not the password", password.as_str(), "example.com"];
    assert_status(wrong, tonic::Code::Unauthenticated, refused, &secrets);
    assert_status(unknown, tonic::Code::Unauthenticated, refused, &secrets);
}

#[tokio::test]
async fn a_request_with_no_session_token_or_another_kind_of_one_is_refused() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let no_session = handlers::grpc::admin::NO_SESSION;

    let refused = client.who_am_i(crate::proto::admin::WhoAmIRequest {}).await;
    assert_status(refused, tonic::Code::Unauthenticated, no_session, &[]);
    let token = "A".repeat(features::admin_sessions::TOKEN_TEXT_BYTES);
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
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;
    let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
    let mut change = async |current: &str, new: &str| {
        let request = crate::proto::admin::ChangePasswordRequest {
            current_password: current.to_owned(),
            new_password: new.to_owned(),
            second_factor: NO_FACTOR_TO_CHANGE,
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
    let not_it = handlers::grpc::admin::FRESH_REFUSED;
    assert_status(wrong, tonic::Code::PermissionDenied, not_it, &secrets);
}

#[tokio::test]
async fn a_locked_out_admin_s_password_change_is_refused_as_locked_out() {
    let served = crate::testing::Served::start().await.unwrap();
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;
    let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
    for _ in 1..=5 {
        let wrong = sign_in(&mut client, EMAIL, "not the password").await;
        let refused = handlers::grpc::admin::REFUSED;
        assert_status(wrong, tonic::Code::Unauthenticated, refused, &[]);
    }
    let request = crate::proto::admin::ChangePasswordRequest {
        current_password: password.clone(),
        new_password: NEW.to_owned(),
        second_factor: NO_FACTOR_TO_CHANGE,
    };

    let refused = client.change_password(with_token(request, &token)).await;

    let locked_out = handlers::grpc::admin::LOCKED_OUT;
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
        second_factor: NO_FACTOR_TO_SIGN_IN,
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
    let password = admin_of(&served, EMAIL).await;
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
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;

    let token = sign_in_from(&mut client, &password, &["192.0.2.1, 198.51.100.4"]).await.unwrap();
    let change = crate::proto::admin::ChangePasswordRequest {
        current_password: "not the password".to_owned(),
        new_password: NEW.to_owned(),
        second_factor: NO_FACTOR_TO_CHANGE,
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
    assert_eq!(addresses(&served).await, ["198.51.100.4", "2001:db8::9", "127.0.0.1", "127.0.0.1"]);
}

fn totp_code(secret: &totp::Secret, offset: i64) -> String {
    #[expect(clippy::disallowed_methods, reason = "the server's wall clock, as an app reads it")]
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    let step = totp::Step::at(i64::try_from(now.as_secs()).unwrap()).unwrap();
    let step = totp::Step::new(step.get().checked_add_signed(offset).unwrap());
    totp::testing::code_text(secret, step)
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

pub(crate) async fn changed_as(
    served: &crate::testing::Served,
    client: &mut Client,
    email: &str,
) -> String {
    let password = admin_of(served, email).await;
    let token = sign_in(client, email, &password).await.unwrap().session_token;
    let change = crate::proto::admin::ChangePasswordRequest {
        current_password: password,
        new_password: NEW.to_owned(),
        second_factor: NO_FACTOR_TO_CHANGE,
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

fn by_password(
    second_factor: Option<crate::proto::admin::password_proof::SecondFactor>,
) -> crate::proto::admin::PasswordProof {
    crate::proto::admin::PasswordProof { password: NEW.to_owned(), second_factor }
}

pub(crate) fn password_proof() -> crate::proto::admin::StepUpProof {
    let password = by_password(NO_FACTOR_TO_STEP_UP);
    crate::proto::admin::StepUpProof {
        by: Some(crate::proto::admin::step_up_proof::By::Password(password)),
    }
}

async fn remove(
    client: &mut Client,
    token: &str,
    second_factor: Option<crate::proto::admin::password_proof::SecondFactor>,
) -> Result<(), tonic::Status> {
    let password = by_password(second_factor);
    let request = crate::proto::admin::RemoveTotpRequest {
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(password)),
        }),
    };
    client.remove_totp(with_token(request, token)).await.map(drop)
}

#[tokio::test]
async fn an_admin_turns_totp_on_then_signs_in_with_a_code_once_and_turns_it_off() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;

    let uri = enrol(&mut client, &token).await.unwrap();
    let secret = totp::testing::secret_of_uri(&uri);
    let codes = confirm(&mut client, &token, NEW, &totp_code(&secret, 0)).await.unwrap();

    assert!(uri.starts_with("otpauth://totp/serialmint:admin@example.com?secret="), "{uri}");
    assert_eq!(codes.len(), 10);
    let secrets: Vec<&str> = codes.iter().map(String::as_str).chain([NEW, uri.as_str()]).collect();
    let alone = sign_in_with(&mut client, NEW, NO_FACTOR_TO_SIGN_IN).await;
    assert_status(alone, tonic::Code::Unauthenticated, handlers::grpc::admin::REFUSED, &secrets);
    let ahead = totp_code(&secret, 1);
    let code = || Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(ahead.clone()));
    sign_in_with(&mut client, NEW, code()).await.unwrap();
    let again = sign_in_with(&mut client, NEW, code()).await;
    assert_status(again, tonic::Code::Unauthenticated, handlers::grpc::admin::REFUSED, &secrets);
    let recovery =
        Some(crate::proto::admin::sign_in_request::SecondFactor::RecoveryCode(codes[0].clone()));
    let token = sign_in_with(&mut client, NEW, recovery).await.unwrap().session_token;
    let on = enrol(&mut client, &token).await;
    assert_status(on, tonic::Code::FailedPrecondition, handlers::grpc::admin::TOTP_ON, &[]);
    let recovery =
        crate::proto::admin::password_proof::SecondFactor::RecoveryCode(codes[1].clone());
    remove(&mut client, &token, Some(recovery)).await.unwrap();
    let off = remove(&mut client, &token, NO_FACTOR_TO_STEP_UP).await;
    assert_status(off, tonic::Code::FailedPrecondition, handlers::grpc::admin::TOTP_OFF, &[]);
    sign_in_with(&mut client, NEW, NO_FACTOR_TO_SIGN_IN).await.unwrap();
}

async fn begin_adding(
    client: &mut Client,
    token: &str,
) -> Result<crate::proto::admin::BeginAddPasskeyResponse, tonic::Status> {
    let request = with_token(crate::proto::admin::BeginAddPasskeyRequest {}, token);
    Ok(client.begin_add_passkey(request).await?.into_inner())
}

async fn finish_adding(
    client: &mut Client,
    token: &str,
    name: &str,
    challenge: &[u8],
    authenticator: &webauthn::testing::Authenticator,
    recovery_code: &str,
) -> Result<(), tonic::Status> {
    let registered = webauthn::Challenge::from_bytes(challenge).map_or_else(
        |_| webauthn::testing::RegistrationResponse {
            client_data_json: Vec::new(),
            attestation_object: Vec::new(),
        },
        |challenge| authenticator.register(&crate::testing::relying_party(), &challenge),
    );
    let request = crate::proto::admin::FinishAddPasskeyRequest {
        name: name.to_owned(),
        challenge: challenge.to_vec(),
        client_data_json: registered.client_data_json,
        attestation_object: registered.attestation_object,
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(Some(
                crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    recovery_code.to_owned(),
                ),
            )))),
        }),
    };
    client.finish_add_passkey(with_token(request, token)).await.map(drop)
}

async fn passkeys(client: &mut Client, token: &str) -> Vec<crate::proto::admin::Passkey> {
    let request = with_token(crate::proto::admin::ListPasskeysRequest {}, token);
    client.list_passkeys(request).await.unwrap().into_inner().passkeys
}

async fn remove_passkey(
    client: &mut Client,
    token: &str,
    credential_id: &[u8],
    recovery_code: &str,
) -> Result<(), tonic::Status> {
    let request = crate::proto::admin::RemovePasskeyRequest {
        credential_id: credential_id.to_vec(),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(Some(
                crate::proto::admin::password_proof::SecondFactor::RecoveryCode(
                    recovery_code.to_owned(),
                ),
            )))),
        }),
    };
    client.remove_passkey(with_token(request, token)).await.map(drop)
}

#[tokio::test]
async fn an_admin_adds_lists_and_removes_a_named_passkey() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    let uri = enrol(&mut client, &token).await.unwrap();
    let secret = totp::testing::secret_of_uri(&uri);
    let codes = confirm(&mut client, &token, NEW, &totp_code(&secret, 0)).await.unwrap();
    let laptop = webauthn::testing::Authenticator::new(webauthn::Algorithm::Ed25519);

    let begun = begin_adding(&mut client, &token).await.unwrap();
    let finished =
        finish_adding(&mut client, &token, "Laptop", &begun.challenge, &laptop, &codes[0]);
    finished.await.unwrap();

    let public_id = who_am_i(&mut client, &token).await.unwrap();
    let public_id = uuid::Uuid::parse_str(&public_id).unwrap();
    assert_eq!(begun.challenge.len(), webauthn::CHALLENGE_BYTES);
    assert_eq!(begun.relying_party_id, crate::testing::RELYING_PARTY_ID);
    assert_eq!(begun.user_handle, public_id.as_bytes());
    assert!(begun.resident_key_required, "a passkey is one that signs in by itself");
    assert_eq!(begun.user_name, EMAIL);
    assert_eq!(begun.excluded_credential_ids, Vec::<Vec<u8>>::new());
    assert_eq!(begun.algorithms, [-7, -8]);
    assert_eq!(begun.timeout_milliseconds, 300_000);
    let listed = passkeys(&mut client, &token).await;
    let named: Vec<_> =
        listed.iter().map(|passkey| (passkey.name.as_str(), &*passkey.credential_id)).collect();
    assert_eq!(named, [("Laptop", laptop.credential_id())]);
    assert!(listed[0].added_at.is_some());
    let replayed =
        finish_adding(&mut client, &token, "Phone", &begun.challenge, &laptop, &codes[1]);
    let replayed = replayed.await;
    let no_challenge = handlers::grpc::admin::NO_CHALLENGE;
    assert_status(replayed, tonic::Code::FailedPrecondition, no_challenge, &[NEW]);
    let next = begin_adding(&mut client, &token).await.unwrap();
    assert_eq!(next.excluded_credential_ids, [laptop.credential_id().to_vec()]);
    let phone = webauthn::testing::Authenticator::new(webauthn::Algorithm::Es256);
    let same_name =
        finish_adding(&mut client, &token, "Laptop", &next.challenge, &phone, &codes[1]);
    let same_name = same_name.await;
    let name_taken = handlers::grpc::admin::NAME_TAKEN;
    assert_status(same_name, tonic::Code::AlreadyExists, name_taken, &[NEW]);
    let short = finish_adding(&mut client, &token, "Phone", &[7; 31], &phone, &codes[1]).await;
    assert_status(
        short,
        tonic::Code::InvalidArgument,
        &format!("challenge: {}", webauthn::NotAChallenge(31)),
        &[NEW],
    );
    let next = begin_adding(&mut client, &token).await.unwrap();
    let unnamed = finish_adding(&mut client, &token, "", &next.challenge, &phone, &codes[1]);
    let unnamed = unnamed.await;
    let empty = database::queries::admin_user_passkeys::NotAName::Empty;
    assert_status(unnamed, tonic::Code::InvalidArgument, &format!("name: {empty}"), &[NEW]);
    let empty = remove_passkey(&mut client, &token, &[], &codes[1]).await;
    assert_status(
        empty,
        tonic::Code::InvalidArgument,
        &format!("credential_id: {}", webauthn::NotACredentialId(0)),
        &[NEW],
    );
    remove_passkey(&mut client, &token, laptop.credential_id(), &codes[1]).await.unwrap();
    assert!(passkeys(&mut client, &token).await.is_empty(), "the removed passkey is gone");
    let again = remove_passkey(&mut client, &token, laptop.credential_id(), &codes[2]).await;
    assert_status(again, tonic::Code::NotFound, handlers::grpc::admin::NO_PASSKEY, &[NEW]);
    for (method, body) in bodies(&served).await {
        for secret in codes.iter().map(String::as_str).chain([NEW]) {
            let found = body.windows(secret.len()).any(|window| window == secret.as_bytes());
            assert!(!found, "{method}: the password or a recovery code");
        }
    }
}

async fn first_passkey(client: &mut Client, token: &str) -> webauthn::testing::Authenticator {
    let begun = begin_adding(client, token).await.unwrap();
    let authenticator = webauthn::testing::Authenticator::new(webauthn::Algorithm::Es256)
        .naming(&begun.user_handle);
    let challenge = webauthn::Challenge::from_bytes(&begun.challenge).unwrap();
    let registered = authenticator.register(&crate::testing::relying_party(), &challenge);
    let request = crate::proto::admin::FinishAddPasskeyRequest {
        name: "Laptop".to_owned(),
        challenge: begun.challenge,
        client_data_json: registered.client_data_json,
        attestation_object: registered.attestation_object,
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(
                NO_FACTOR_TO_STEP_UP,
            ))),
        }),
    };
    client.finish_add_passkey(with_token(request, token)).await.unwrap();
    authenticator
}

fn assertion(
    authenticator: &mut webauthn::testing::Authenticator,
    challenge: &[u8],
) -> crate::proto::admin::PasskeyAssertion {
    let challenge = webauthn::Challenge::from_bytes(challenge).unwrap();
    let response = authenticator.assert(&crate::testing::relying_party(), &challenge);
    crate::proto::admin::PasskeyAssertion {
        challenge: challenge.expose().to_vec(),
        credential_id: response.credential_id,
        client_data_json: response.client_data_json,
        authenticator_data: response.authenticator_data,
        signature: response.signature,
        user_handle: response.user_handle,
    }
}

async fn begin_signing_in(
    client: &mut Client,
) -> Result<crate::proto::admin::BeginPasskeySignInResponse, tonic::Status> {
    let request = crate::proto::admin::BeginPasskeySignInRequest {};
    Ok(client.begin_passkey_sign_in(request).await?.into_inner())
}

async fn finish_signing_in(
    client: &mut Client,
    assertion: Option<crate::proto::admin::PasskeyAssertion>,
) -> Result<crate::proto::admin::FinishPasskeySignInResponse, tonic::Status> {
    let request = crate::proto::admin::FinishPasskeySignInRequest { assertion };
    Ok(client.finish_passkey_sign_in(request).await?.into_inner())
}

async fn begin_stepping_up(
    client: &mut Client,
    token: &str,
) -> Result<crate::proto::admin::BeginPasskeyStepUpResponse, tonic::Status> {
    let request = with_token(crate::proto::admin::BeginPasskeyStepUpRequest {}, token);
    Ok(client.begin_passkey_step_up(request).await?.into_inner())
}

#[tokio::test]
async fn an_admin_signs_in_with_a_passkey_alone_then_steps_up_with_it_to_remove_it() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    let mut laptop = first_passkey(&mut client, &token).await;

    let begun = begin_signing_in(&mut client).await.unwrap();
    let asserted = assertion(&mut laptop, &begun.challenge);
    let signed_in = finish_signing_in(&mut client, Some(asserted)).await.unwrap();

    assert_eq!(begun.relying_party_id, crate::testing::RELYING_PARTY_ID);
    assert_eq!(begun.timeout_milliseconds, 300_000);
    assert!(!signed_in.password_must_change, "the password was chosen");
    let token = signed_in.session_token;
    who_am_i(&mut client, &token).await.unwrap();
    let alone = sign_in_with(&mut client, NEW, NO_FACTOR_TO_SIGN_IN).await;
    assert_status(alone, tonic::Code::Unauthenticated, handlers::grpc::admin::REFUSED, &[NEW]);
    let stepping_up = begin_stepping_up(&mut client, &token).await.unwrap();
    assert_eq!(stepping_up.allowed_credential_ids, [laptop.credential_id().to_vec()]);
    let request = crate::proto::admin::RemovePasskeyRequest {
        credential_id: laptop.credential_id().to_vec(),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Passkey(assertion(
                &mut laptop,
                &stepping_up.challenge,
            ))),
        }),
    };
    client.remove_passkey(with_token(request, &token)).await.unwrap();
    let none = begin_stepping_up(&mut client, &token).await;
    let no_passkey = handlers::grpc::admin::NO_LIVE_PASSKEY;
    assert_status(none, tonic::Code::FailedPrecondition, no_passkey, &[]);
    sign_in_with(&mut client, NEW, NO_FACTOR_TO_SIGN_IN).await.unwrap();
    let service = "/serialmint.admin.v1.AdminService/";
    let logged = bodies(&served).await;
    let methods: Vec<&str> = logged.iter().map(|(method, _)| method.as_str()).collect();
    for method in ["BeginPasskeySignIn", "FinishPasskeySignIn", "BeginPasskeyStepUp"] {
        assert!(methods.contains(&format!("{service}{method}").as_str()), "{method}: logged");
    }
}

#[tokio::test]
async fn a_passkey_sign_in_names_no_one_and_refuses_an_unknown_or_wrong_passkey_alike() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    let mut laptop = first_passkey(&mut client, &token).await;

    let first = begin_signing_in(&mut client).await.unwrap();
    let second = begin_signing_in(&mut client).await.unwrap();
    let mut stranger = webauthn::testing::Authenticator::new(webauthn::Algorithm::Es256);
    let unknown = assertion(&mut stranger, &first.challenge);
    let unknown = finish_signing_in(&mut client, Some(unknown)).await;
    let mut wrong = assertion(&mut laptop, &second.challenge);
    let last = wrong.signature.len() - 1;
    wrong.signature[last] ^= 1;
    let wrong = finish_signing_in(&mut client, Some(wrong)).await;

    assert_ne!(first.challenge, second.challenge);
    let refused = handlers::grpc::admin::PASSKEY_REFUSED;
    assert_status(unknown, tonic::Code::Unauthenticated, refused, &[EMAIL]);
    assert_status(wrong, tonic::Code::Unauthenticated, refused, &[EMAIL]);
    let next = begin_signing_in(&mut client).await.unwrap();
    let mut short = assertion(&mut laptop, &next.challenge);
    short.challenge.pop();
    let short = finish_signing_in(&mut client, Some(short)).await;
    let said = format!("passkey.challenge: {}", webauthn::NotAChallenge(31));
    assert_status(short, tonic::Code::InvalidArgument, &said, &[]);
    let mut empty = assertion(&mut laptop, &next.challenge);
    empty.credential_id.clear();
    let empty = finish_signing_in(&mut client, Some(empty)).await;
    let said = format!("passkey.credential_id: {}", webauthn::NotACredentialId(0));
    assert_status(empty, tonic::Code::InvalidArgument, &said, &[]);
}

#[tokio::test]
async fn a_code_that_isnt_one_is_refused_without_its_text() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;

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
    let token = changed_as(&served, &mut client, EMAIL).await;
    let none = confirm(&mut client, &token, NEW, "123456").await;
    let uri = enrol(&mut client, &token).await.unwrap();
    let secret = totp::testing::secret_of_uri(&uri);
    let wrong = totp_code(&secret, -5);

    let refused = confirm(&mut client, &token, NEW, &wrong).await;
    let wrong_password =
        confirm(&mut client, &token, "not the password", &totp_code(&secret, 0)).await;

    let pending = handlers::grpc::admin::NO_ENROLMENT;
    assert_status(none, tonic::Code::FailedPrecondition, pending, &[NEW]);
    let fresh = handlers::grpc::admin::FRESH_REFUSED;
    let secrets = [uri.as_str(), &uri[uri.find("secret=").unwrap() + 7..][..32], &wrong, NEW];
    assert_status(refused, tonic::Code::PermissionDenied, fresh, &secrets);
    assert_status(wrong_password, tonic::Code::PermissionDenied, fresh, &secrets);
}

#[tokio::test]
async fn a_password_change_with_totp_on_takes_a_code_too() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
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

    let alone = change(NO_FACTOR_TO_CHANGE).await;
    let code =
        crate::proto::admin::change_password_request::SecondFactor::TotpCode(totp_code(&secret, 1));
    let changed = change(Some(code)).await;

    let fresh = handlers::grpc::admin::FRESH_REFUSED;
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

pub(crate) async fn bodies(served: &crate::testing::Served) -> Vec<(String, Vec<u8>)> {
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
    let descriptors = handlers::proto::admin::FILE_DESCRIPTOR_SET;
    let methods: Vec<String> = crate::serve::methods(&[descriptors])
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

    assert_eq!(methods.len(), 36, "{methods:?}");
    assert_eq!(logs(&served).await, answered);
    assert!(answered.iter().any(|(_, _, code)| *code != Some(0)), "{answered:?}");
}

#[tokio::test]
async fn each_method_that_takes_a_session_logs_the_session_of_its_token() {
    let served = crate::testing::Served::start().await.unwrap();
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;
    let channel = tonic::transport::Channel::from_shared(served.admin_url.clone()).unwrap();
    let mut grpc = tonic::client::Grpc::new(channel.connect().await.unwrap());
    let descriptors = handlers::proto::admin::FILE_DESCRIPTOR_SET;
    let methods: Vec<String> = crate::serve::methods(&[descriptors])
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
        let without_session = ["SignIn", "BeginPasskeySignIn", "FinishPasskeySignIn"];
        let without_session = without_session
            .map(|name| format!("/{}/{name}", database::queries::admin_logs::SERVICE));
        let named = (!without_session.contains(&path)).then_some(session);
        logged.push((named, path, Some(code_of(&result))));
    }

    assert_eq!(methods.len(), 36, "{methods:?}");
    assert_eq!(logs(&served).await, logged);
}

#[tokio::test]
async fn a_log_holds_the_trace_id_of_its_request() {
    const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
    let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
    let subscriber = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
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
    drop(subscriber);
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
    let path = "/serialmint.admin.v1.AdminService/WhoAmI".to_owned();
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
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;

    let token = sign_in(&mut client, EMAIL, &password).await.unwrap().session_token;
    let session = Some(open_session_id(&served).await);
    let identified = who_am_i(&mut client, &token).await;
    let other = who_am_i(&mut client, &"A".repeat(43)).await;
    let not_a_token = who_am_i(&mut client, "not a token").await;
    let signed_out =
        client.sign_out(with_token(crate::proto::admin::SignOutRequest {}, &token)).await;
    let after = who_am_i(&mut client, &token).await;

    let path = |name: &str| format!("/serialmint.admin.v1.AdminService/{name}");
    assert_eq!(
        logs(&served).await,
        [
            (None, path("SignIn"), Some(0)),
            (session, path("WhoAmI"), Some(code_of(&identified))),
            (None, path("WhoAmI"), Some(code_of(&other))),
            (None, path("WhoAmI"), Some(code_of(&not_a_token))),
            (session, path("SignOut"), Some(code_of(&signed_out))),
            (None, path("WhoAmI"), Some(code_of(&after))),
        ]
    );
    assert_eq!(code_of(&identified), 0);
    assert_eq!(code_of(&signed_out), 0);
}

#[tokio::test]
async fn a_logged_body_keeps_what_was_asked_and_no_password_code_or_token() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = admin_of(&served, EMAIL).await;
    let typo = sign_in(&mut client, EMAIL, "hunter2! hunter2!").await;
    let token = sign_in(&mut client, EMAIL, &first).await.unwrap().session_token;
    let change = crate::proto::admin::ChangePasswordRequest {
        current_password: first.clone(),
        new_password: NEW.to_owned(),
        second_factor: NO_FACTOR_TO_CHANGE,
    };
    client.change_password(with_token(change, &token)).await.unwrap();
    let uri = enrol(&mut client, &token).await.unwrap();
    let secret = totp::testing::secret_of_uri(&uri);
    let confirmed_with = totp_code(&secret, 0);
    let codes = confirm(&mut client, &token, NEW, &confirmed_with).await.unwrap();
    let signed_in_with = totp_code(&secret, 1);
    let code = crate::proto::admin::sign_in_request::SecondFactor::TotpCode(signed_in_with.clone());
    let second = sign_in_with(&mut client, NEW, Some(code)).await.unwrap().session_token;
    let recovery =
        crate::proto::admin::password_proof::SecondFactor::RecoveryCode(codes[0].clone());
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
    let service = "/serialmint.admin.v1.AdminService/";
    let methods: Vec<&str> =
        bodies.iter().map(|(method, _)| method.strip_prefix(service).unwrap()).collect();
    assert_eq!(
        methods,
        ["SignIn", "SignIn", "ChangePassword", "EnrolTotp", "ConfirmTotp", "SignIn", "RemoveTotp"]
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
    let recovery = crate::proto::admin::password_proof::SecondFactor::RecoveryCode(String::new());
    let kept = crate::proto::admin::PasswordProof {
        password: String::new(),
        second_factor: Some(recovery),
    };
    let proof = Some(crate::proto::admin::StepUpProof {
        by: Some(crate::proto::admin::step_up_proof::By::Password(kept)),
    });
    assert!(removed.unwrap().proof == proof, "a recovery code was given");
    assert!(bodies[3].1.is_empty(), "an enrolment asks nothing");
}

#[tokio::test]
async fn a_request_whose_log_cant_be_written_is_refused_and_its_handler_never_runs() {
    let served = crate::testing::Served::start().await.unwrap();
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;
    let look = served.look().await.unwrap();
    let refuse = "ALTER TABLE admin_logs ADD CONSTRAINT admin_logs_refused CHECK (FALSE) NOT VALID";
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
    let password = admin_of(&served, EMAIL).await;
    let mut client = client(&served.admin_url).await;
    let look = served.look().await.unwrap();
    let refuse = "ALTER TABLE admin_log_answers
                    ADD CONSTRAINT admin_log_answers_refused CHECK (FALSE) NOT VALID";
    look.batch_execute(refuse).await.unwrap();

    let signed_in = sign_in(&mut client, EMAIL, &password).await.unwrap();
    let wrong = sign_in(&mut client, EMAIL, "not the password").await;

    assert!(signed_in.password_must_change);
    assert_status(wrong, tonic::Code::Unauthenticated, handlers::grpc::admin::REFUSED, &[]);
    let path = "/serialmint.admin.v1.AdminService/SignIn".to_owned();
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
            second_factor: NO_FACTOR_TO_SIGN_IN,
        };
        client.sign_in(request).await.map(drop)
    };

    let over = ask(&mut client, bound).await;
    let under = ask(&mut client, bound - 8).await;

    assert_eq!(over.unwrap_err().code(), tonic::Code::OutOfRange);
    assert_eq!(under.unwrap_err().code(), tonic::Code::InvalidArgument);
    let path = "/serialmint.admin.v1.AdminService/SignIn".to_owned();
    assert_eq!(logs(&served).await, [(None, path, Some(3))]);
}

const OTHER: &str = "other@example.com";

pub(crate) fn path(name: &str) -> String {
    format!("/{}/{name}", database::queries::admin_logs::SERVICE)
}

const NEVER: Option<crate::proto::admin::grant_permission_request::Expiry> =
    Some(crate::proto::admin::grant_permission_request::Expiry::Never(()));

const fn at(
    expires_at: prost_types::Timestamp,
) -> crate::proto::admin::grant_permission_request::Expiry {
    crate::proto::admin::grant_permission_request::Expiry::ExpiresAt(expires_at)
}

fn grant_request(
    public_id: &str,
    method: &str,
    expiry: Option<crate::proto::admin::grant_permission_request::Expiry>,
) -> crate::proto::admin::GrantPermissionRequest {
    crate::proto::admin::GrantPermissionRequest {
        public_id: public_id.to_owned(),
        method: method.to_owned(),
        expiry,
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(
                NO_FACTOR_TO_STEP_UP,
            ))),
        }),
    }
}

pub(crate) async fn grant(
    client: &mut Client,
    token: &str,
    public_id: &str,
    name: &str,
) -> Result<tonic::Response<crate::proto::admin::GrantPermissionResponse>, tonic::Status> {
    let request = grant_request(public_id, &path(name), NEVER);
    client.grant_permission(with_token(request, token)).await
}

async fn list(
    client: &mut Client,
    token: &str,
    public_id: &str,
) -> Result<Vec<crate::proto::admin::Permission>, tonic::Status> {
    let request = crate::proto::admin::ListPermissionsRequest {
        public_id: public_id.to_owned(),
        after: None,
        status: None,
    };
    let listed = client.list_permissions(with_token(request, token)).await?.into_inner();
    assert_eq!(listed.next_after, None);
    Ok(listed.permissions)
}

fn in_an_hour() -> prost_types::Timestamp {
    #[expect(clippy::disallowed_methods, reason = "the server's wall clock, as an app reads it")]
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    prost_types::Timestamp { seconds: i64::try_from(now.as_secs()).unwrap() + 3600, nanos: 0 }
}

async fn count(served: &crate::testing::Served, table: &str) -> i64 {
    let look = served.look().await.unwrap();
    let select = format!("SELECT count(*) FROM {table}");
    look.query_one(&select, &[]).await.unwrap().get(0)
}

#[tokio::test]
async fn a_permissioned_rpc_without_a_live_grant_is_logged_forbidden_and_never_handled() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let first_id = who_am_i(&mut client, &first).await.unwrap();
    let attempts = count(&served, "admin_user_auth_attempts").await;
    let logged = logs(&served).await.len();

    let unparsed = grant_request("not a public id", "not a method", NEVER);
    let granted = client.grant_permission(with_token(unparsed, &other)).await;
    let request = crate::proto::admin::RevokePermissionRequest {
        public_id: "not a public id".to_owned(),
        method: String::new(),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(
                NO_FACTOR_TO_STEP_UP,
            ))),
        }),
    };
    let revoked = client.revoke_permission(with_token(request, &other)).await;
    let listed = list(&mut client, &other, "not a public id").await;
    let by_the_granter = list(&mut client, &first, &first_id).await;

    let forbidden = handlers::grpc::admin::FORBIDDEN;
    assert_status(granted, tonic::Code::PermissionDenied, forbidden, &[NEW]);
    assert_status(revoked, tonic::Code::PermissionDenied, forbidden, &[NEW]);
    assert_status(listed, tonic::Code::PermissionDenied, forbidden, &[]);
    assert_status(by_the_granter, tonic::Code::PermissionDenied, forbidden, &[]);
    assert_eq!(count(&served, "admin_user_auth_attempts").await, attempts);
    assert_eq!(count(&served, "admin_user_permissions").await, 1);
    let look = served.look().await.unwrap();
    let select = "SELECT id FROM admin_sessions WHERE ended_at IS NULL AND admin_user_id = 2";
    let session = Some(look.query_one(select, &[]).await.unwrap().get(0));
    let logs = logs(&served).await;
    let refused: Vec<_> =
        logs[logged..].iter().map(|(_, method, code)| (method.clone(), *code)).collect();
    assert_eq!(
        refused,
        [
            (path("GrantPermission"), Some(7)),
            (path("RevokePermission"), Some(7)),
            (path("ListPermissions"), Some(7)),
            (path("ListPermissions"), Some(7)),
        ]
    );
    assert!(logs[logged..logged + 3].iter().all(|(id, _, _)| *id == session), "{logs:?}");
}

#[tokio::test]
async fn an_admin_grants_lists_and_revokes_over_the_api_each_from_the_next_request() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let first_id = who_am_i(&mut client, &first).await.unwrap();
    let other_id = who_am_i(&mut client, &other).await.unwrap();

    let expiry = prost_types::Timestamp { nanos: 123_456_789, ..in_an_hour() };
    let expires = grant_request(&other_id, &path("GrantPermission"), Some(at(expiry)));
    client.grant_permission(with_token(expires, &first)).await.unwrap();
    grant(&mut client, &other, &first_id, "RevokePermission").await.unwrap();
    grant(&mut client, &other, &first_id, "ListPermissions").await.unwrap();
    let of_other = list(&mut client, &first, &other_id).await.unwrap();
    let of_first = list(&mut client, &first, &first_id).await.unwrap();
    let request = crate::proto::admin::RevokePermissionRequest {
        public_id: other_id.clone(),
        method: path("GrantPermission"),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(
                NO_FACTOR_TO_STEP_UP,
            ))),
        }),
    };
    client.revoke_permission(with_token(request.clone(), &first)).await.unwrap();
    let after_revoke = grant(&mut client, &other, &first_id, "GrantPermission").await;
    let twice = client.revoke_permission(with_token(request, &first)).await;
    let revoked = list(&mut client, &first, &other_id).await.unwrap();
    grant(&mut client, &first, &other_id, "ListPermissions").await.unwrap();
    let again = grant(&mut client, &first, &other_id, "ListPermissions").await;
    let oneself = grant(&mut client, &first, &first_id, "ListPermissions").await;

    let [granted] = of_other.as_slice() else {
        panic!("{} grants", of_other.len());
    };
    assert_eq!(granted.method, path("GrantPermission"));
    let granted_by = |public_id: &str, expiry| {
        let by = public_id.to_owned();
        let granted_by = crate::proto::admin::GrantedBy { by, expiry: Some(expiry) };
        Some(crate::proto::admin::permission::Granter::GrantedBy(granted_by))
    };
    let floored = prost_types::Timestamp { nanos: 123_456_000, ..expiry };
    let floored = crate::proto::admin::granted_by::Expiry::ExpiresAt(floored);
    assert!(
        granted.granter == granted_by(&first_id, floored),
        "the grant is by the first admin, and expires at the microsecond asked"
    );
    assert!(granted.granted_at.is_some() && granted.revocation.is_none());
    let methods: Vec<_> = of_first.iter().map(|grant| grant.method.clone()).collect();
    assert_eq!(methods, ["GrantPermission", "RevokePermission", "ListPermissions"].map(path));
    let by: Vec<_> = of_first.iter().map(|grant| grant.granter.clone()).collect();
    let at_creation = Some(crate::proto::admin::permission::Granter::AtCreation(()));
    let never = || crate::proto::admin::granted_by::Expiry::Never(());
    let expected = [at_creation, granted_by(&other_id, never()), granted_by(&other_id, never())];
    assert!(by == expected, "the first admin's grants are at creation, then by the other");
    assert_status(
        after_revoke,
        tonic::Code::PermissionDenied,
        handlers::grpc::admin::FORBIDDEN,
        &[],
    );
    let no_live = handlers::grpc::admin::NO_LIVE_GRANT;
    assert_status(twice, tonic::Code::NotFound, no_live, &[NEW]);
    let Some(revocation) = &revoked[0].revocation else {
        panic!("the grant is revoked");
    };
    assert_eq!(revocation.by, first_id);
    assert!(revocation.at.is_some());
    let already = handlers::grpc::admin::ALREADY_GRANTED;
    assert_status(again, tonic::Code::AlreadyExists, already, &[NEW]);
    let to_oneself = handlers::grpc::admin::TO_ONESELF;
    assert_status(oneself, tonic::Code::InvalidArgument, to_oneself, &[NEW]);
}

#[tokio::test]
async fn a_retired_grant_is_listed_as_such_and_is_none_of_its_admin_s_permissions() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();
    for name in ["ListPermissions", "ReconcileStuckMelt"] {
        grant(&mut client, &first, &other_id, name).await.unwrap();
    }
    let look = served.look().await.unwrap();
    let retire = "UPDATE admin_user_permissions SET method = $1::text WHERE method = $2::text";
    let paths = [path("ResolvePendingMelt"), path("ReconcileStuckMelt")];
    assert_eq!(look.execute(retire, &[&paths[0], &paths[1]]).await.unwrap(), 1);

    let listed = list(&mut client, &other, &other_id).await.unwrap();
    let who = client.who_am_i(with_token(crate::proto::admin::WhoAmIRequest {}, &other)).await;

    let listed: Vec<_> =
        listed.into_iter().map(|granted| (granted.method, granted.retired)).collect();
    assert_eq!(listed, [(path("ListPermissions"), false), (path("ResolvePendingMelt"), true)]);
    assert_eq!(who.unwrap().into_inner().permissions, [path("ListPermissions")]);
}

#[tokio::test]
async fn a_grant_of_no_permission_no_admin_or_an_expiry_out_of_bounds_is_refused_as_such() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();
    let attempts = count(&served, "admin_user_auth_attempts").await;
    let list = path("ListPermissions");
    let at = |seconds: i64, nanos: i32| Some(at(prost_types::Timestamp { seconds, nanos }));
    let a_year_on = in_an_hour().seconds + 8760 * 3600;

    let mut answered = Vec::new();
    for request in [
        grant_request(&other_id, &path("SignIn"), NEVER),
        grant_request(&other_id, "ListPermissions", NEVER),
        grant_request("not a public id", &list, NEVER),
        grant_request("01900000-0000-7000-8000-000000000000", &list, NEVER),
        grant_request(&other_id, &list, at(1_700_000_000, 0)),
        grant_request(&other_id, &list, at(a_year_on, 0)),
        grant_request(&other_id, &list, at(a_year_on, -1)),
        grant_request(&other_id, &list, at(a_year_on, 1_000_000_000)),
        grant_request(&other_id, &list, at(a_year_on, i32::MIN)),
        grant_request(&other_id, &list, at(a_year_on, i32::MAX)),
    ] {
        let granted = client.grant_permission(with_token(request, &first)).await;
        let Err(status) = granted else {
            panic!("granted");
        };
        answered.push((status.code(), status.message().to_owned()));
    }

    let invalid = tonic::Code::InvalidArgument;
    let nanos = "expires_at: nanos is from 0 to 999999999";
    let no_rpc =
        "method: a permission is the path of an RPC, /serialmint.admin.v1.AdminService/Name";
    assert_eq!(
        answered,
        [
            (invalid, "method: every signed-in admin may call that RPC, so it is no grant"),
            (invalid, no_rpc),
            (invalid, "public_id is not a uuid"),
            (tonic::Code::NotFound, handlers::grpc::admin::NO_ACTIVE_ADMIN),
            (invalid, "expires_at: a grant expires after it is made"),
            (invalid, "expires_at: a grant expires at most 8760 hours after it is made"),
            (invalid, nanos),
            (invalid, nanos),
            (invalid, nanos),
            (invalid, nanos),
        ]
        .map(|(code, message)| (code, message.to_owned()))
    );
    assert_eq!(count(&served, "admin_user_auth_attempts").await, attempts);
    assert_eq!(count(&served, "admin_user_permissions").await, 1);
}

const MESSAGE_DEPTH_MAX: usize = 8;

type Described = std::collections::BTreeMap<String, prost_types::DescriptorProto>;

fn oneofs_in<'set>(described: &'set Described, request: &'set str) -> Vec<String> {
    let mut oneofs = Vec::new();
    let mut held = vec![(String::new(), request, 0_usize)];
    while let Some((prefix, name, depth)) = held.pop() {
        assert!(depth < MESSAGE_DEPTH_MAX, "{request}: more than {MESSAGE_DEPTH_MAX} deep");
        let message = &described[name];
        for (index, oneof) in message.oneof_decl.iter().enumerate() {
            let index = Some(i32::try_from(index).unwrap());
            let mut arms = message.field.iter().filter(|field| field.oneof_index == index);
            if arms.any(|field| !field.proto3_optional()) {
                oneofs.push(format!("{prefix}{}", oneof.name()));
            }
        }
        for field in &message.field {
            if field.r#type() == prost_types::field_descriptor_proto::Type::Message {
                let inner = format!("{prefix}{}.", field.name());
                held.push((inner, field.type_name(), depth + 1));
            }
        }
    }
    oneofs
}

type Oneofs = Vec<(String, String)>;

fn oneofs_of_each_method(descriptors: &[u8]) -> (Oneofs, Oneofs) {
    let set = prost_types::FileDescriptorSet::decode(descriptors).unwrap();
    let mut described = Described::new();
    for file in &set.file {
        let scoped = |scope: &str, message: &prost_types::DescriptorProto| {
            (format!("{scope}.{}", message.name()), message.clone())
        };
        let package = format!(".{}", file.package());
        let mut unscoped: Vec<_> =
            file.message_type.iter().map(|message| scoped(&package, message)).collect();
        while let Some((name, message)) = unscoped.pop() {
            unscoped.extend(message.nested_type.iter().map(|nested| scoped(&name, nested)));
            assert!(described.insert(name.clone(), message).is_none(), "{name}: twice");
        }
    }
    let (mut asked, mut answered) = (Vec::new(), Vec::new());
    for file in &set.file {
        for service in &file.service {
            for method in &service.method {
                let name = format!("/{}.{}/{}", file.package(), service.name(), method.name());
                let named = |oneof| (name.clone(), oneof);
                let input = oneofs_in(&described, method.input_type());
                asked.extend(input.into_iter().map(named));
                let output = oneofs_in(&described, method.output_type());
                answered.extend(output.into_iter().map(named));
            }
        }
    }
    (asked, answered)
}

#[test]
fn the_oneofs_of_a_response_are_a_permission_s_a_cron_s_and_a_keyset_s_unit() {
    let (_, answered) = oneofs_of_each_method(handlers::proto::admin::FILE_DESCRIPTOR_SET);
    let (_, public) = oneofs_of_each_method(handlers::proto::FILE_DESCRIPTOR_SET);

    assert_eq!(
        answered,
        [
            (path("ListPermissions"), "permissions.granter".to_owned()),
            (path("ListPermissions"), "permissions.granted_by.expiry".to_owned()),
            (path("ListCrons"), "crons.switch".to_owned()),
            (path("RotateKeyset"), "unit".to_owned()),
            (path("ReconcileStuckMelt"), "outcome".to_owned()),
            (path("ListKeysets"), "keysets.unit".to_owned()),
            (path("ListKeysets"), "keysets.status".to_owned()),
            (path("GetSolvency"), "channel_balance".to_owned()),
            (path("GetSolvency"), "paying_account".to_owned()),
            (path("GetControls"), "configured_motd".to_owned()),
            (path("ListMcpTokens"), "tokens.state".to_owned()),
            (path("ListMcpCalls"), "calls.outcome.kind".to_owned()),
        ]
    );
    assert_eq!(public, []);
}

#[tokio::test]
async fn an_unset_oneof_or_message_is_refused_by_its_path_and_logged_before_any_handler() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();
    let attempts = count(&served, "admin_user_auth_attempts").await;
    let logged = logs(&served).await.len();

    let mut answered = Vec::new();
    let request = crate::proto::admin::SignInRequest {
        email: EMAIL.to_owned(),
        password: NEW.to_owned(),
        second_factor: None,
    };
    answered.push(client.sign_in(request).await.map(drop));
    answered.push(finish_signing_in(&mut client, None).await.map(drop));
    let request = crate::proto::admin::RemoveTotpRequest { proof: None };
    answered.push(client.remove_totp(with_token(request, &first)).await.map(drop));
    let empty = Some(crate::proto::admin::StepUpProof { by: None });
    let request = crate::proto::admin::RemoveTotpRequest { proof: empty };
    answered.push(client.remove_totp(with_token(request, &first)).await.map(drop));
    let unset =
        crate::proto::admin::PasswordProof { password: NEW.to_owned(), second_factor: None };
    let request = crate::proto::admin::RemoveTotpRequest {
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(unset)),
        }),
    };
    answered.push(client.remove_totp(with_token(request, &first)).await.map(drop));
    let request = crate::proto::admin::GrantPermissionRequest {
        expiry: None,
        ..grant_request(&other_id, &path("ListPermissions"), NEVER)
    };
    answered.push(client.grant_permission(with_token(request, &first)).await.map(drop));

    let refusals: Vec<_> = answered
        .into_iter()
        .map(|answer| {
            let status = answer.err().unwrap();
            (status.code(), status.message().to_owned())
        })
        .collect();
    let factors = "a request sets one of totp_code, recovery_code or none";
    assert_eq!(
        refusals,
        [
            format!("second_factor: {factors}"),
            "assertion: a request sets it".to_owned(),
            "proof: a request sets it".to_owned(),
            "proof.by: a request sets one of password or passkey".to_owned(),
            format!("proof.password.second_factor: {factors}"),
            "expiry: a request sets one of expires_at or never".to_owned(),
        ]
        .map(|said| (tonic::Code::InvalidArgument, said))
    );
    let methods = [
        "SignIn",
        "FinishPasskeySignIn",
        "RemoveTotp",
        "RemoveTotp",
        "RemoveTotp",
        "GrantPermission",
    ];
    let answers: Vec<_> = logs(&served).await[logged..]
        .iter()
        .map(|(_, method, code)| (method.clone(), *code))
        .collect();
    assert_eq!(answers, methods.map(|method| (path(method), Some(3))));
    assert_eq!(count(&served, "admin_user_auth_attempts").await, attempts);
}

fn cron_switch(enabled: bool) -> crate::proto::admin::set_cron_enabled_request::Switch {
    if enabled {
        crate::proto::admin::set_cron_enabled_request::Switch::On(())
    } else {
        crate::proto::admin::set_cron_enabled_request::Switch::Off(())
    }
}

async fn set_cron(
    client: &mut Client,
    token: &str,
    key: &str,
    enabled: Option<bool>,
) -> Result<(), tonic::Status> {
    let switch = enabled.map(cron_switch);
    let request = crate::proto::admin::SetCronEnabledRequest { key: key.to_owned(), switch };
    client.set_cron_enabled(with_token(request, token)).await.map(drop)
}

async fn crons(
    client: &mut Client,
    token: &str,
) -> Result<Vec<crate::proto::admin::Cron>, tonic::Status> {
    let request = with_token(crate::proto::admin::ListCronsRequest {}, token);
    Ok(client.list_crons(request).await?.into_inner().crons)
}

#[tokio::test]
async fn an_admin_with_the_grants_switches_a_cron_and_lists_each_cron_with_its_switch() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();
    grant(&mut client, &first, &other_id, "SetCronEnabled").await.unwrap();
    grant(&mut client, &first, &other_id, "ListCrons").await.unwrap();
    let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS).unwrap();
    let [prune, purge, ..] = schedule.crons() else {
        panic!("the scheduler's own cron and the first of CRONS");
    };
    let (prune, purge) = (prune.key().get(), purge.key().get());

    let never = crons(&mut client, &other).await.unwrap();
    set_cron(&mut client, &other, prune, Some(true)).await.unwrap();
    assert_eq!(count(&served, "crons").await, 0);
    set_cron(&mut client, &other, purge, Some(false)).await.unwrap();
    let look = served.look().await.unwrap();
    let select = "SELECT EXTRACT(EPOCH FROM date_trunc('second', changed_at))::bigint,
                         EXTRACT(MICROSECONDS FROM changed_at)::bigint % 1000000
                  FROM crons WHERE key = $1::text";
    let row = look.query_one(select, &[&purge]).await.unwrap();
    let (seconds, microseconds): (i64, i64) = (row.get(0), row.get(1));
    let nanos = i32::try_from(microseconds * 1000).unwrap();
    let off_at = prost_types::Timestamp { seconds, nanos };
    set_cron(&mut client, &other, purge, Some(false)).await.unwrap();
    let switched = crons(&mut client, &other).await.unwrap();

    let listed = |switch_of: &dyn Fn(&str) -> crate::proto::admin::cron::Switch| {
        let crons = schedule.crons().iter().map(|cron| crate::proto::admin::Cron {
            key: cron.key().get().to_owned(),
            interval: Some(prost_types::Duration::try_from(cron.interval().get()).unwrap()),
            timeout: Some(prost_types::Duration::try_from(cron.timeout().get()).unwrap()),
            switch: Some(switch_of(cron.key().get())),
            default_enabled: Some(cron.default_enabled()),
            latest_run: None,
        });
        crons.collect::<Vec<_>>()
    };
    let never_changed = |_: &str| crate::proto::admin::cron::Switch::NeverChanged(());
    assert!(never == listed(&never_changed), "each cron is listed never changed");
    assert_eq!(never[0].key, "prune-cron-runs");
    assert!(never.iter().all(|cron| cron.default_enabled == Some(true)));
    let off = crate::proto::admin::cron::Switch::Changed(crate::proto::admin::CronChange {
        enabled: false,
        at: Some(off_at),
        by: other_id.clone(),
    });
    let after = |key: &str| if key == purge { off.clone() } else { never_changed(key) };
    assert!(switched == listed(&after), "the cron switched off is listed with its change");
    assert_eq!(count(&served, "crons").await, 1);
    let bodies = bodies(&served).await;
    let asked: Vec<_> = bodies
        .iter()
        .filter(|(method, _)| *method == path("SetCronEnabled"))
        .map(|(_, body)| crate::proto::admin::SetCronEnabledRequest::decode(&body[..]).unwrap())
        .collect();
    let set = |key: &str, enabled| crate::proto::admin::SetCronEnabledRequest {
        key: key.to_owned(),
        switch: Some(cron_switch(enabled)),
    };
    let kept = [set(prune, true), set(purge, false), set(purge, false)];
    assert!(asked == kept, "each switch is logged whole");

    look.batch_execute(
        "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline)
         VALUES ('prune-cron-runs', 3600000, '2026-11-11T12:00:00Z',
                 '2026-11-11T12:00:05Z', '2026-11-11T12:01:05Z');
         INSERT INTO cron_runs
           (key, interval_ms, slot, started_at, deadline, finished_at, outcome, error)
         VALUES ('expire-totp-enrolments', 60000, '2026-11-11T12:00:00Z',
                 '2026-11-11T12:00:02Z', '2026-11-11T12:00:32Z',
                 '2026-11-11T12:00:04Z', 'failure', 'db busy'),
                ('expire-passkey-challenges', 60000, '2026-11-11T12:00:00Z',
                 '2026-11-11T12:00:02Z', '2026-11-11T12:00:32Z',
                 '2026-11-11T12:00:03Z', 'success', NULL),
                ('settle-mint-invoices', 60000, '2026-11-11T12:00:00Z',
                 '2026-11-11T12:00:02Z', '2026-11-11T12:00:12Z',
                 '2026-11-11T12:00:09Z', 'interrupted', NULL),
                ('settle-pending-melts', 10000, '2026-11-11T12:00:00Z',
                 '2026-11-11T12:00:02Z', '2026-11-11T12:00:32Z',
                 '2026-11-11T12:02:34Z', 'abandoned', NULL)",
    )
    .await
    .unwrap();
    let with_runs = crons(&mut client, &other).await.unwrap();
    let slot = 1_794_398_400_i64;
    let at = |seconds| Some(prost_types::Timestamp { seconds: slot + seconds, nanos: 0 });
    let expected = [
        ("prune-cron-runs", crate::proto::admin::CronRunOutcome::Running, 5, 65, None, None),
        (
            "expire-totp-enrolments",
            crate::proto::admin::CronRunOutcome::Failure,
            2,
            32,
            at(4),
            Some("db busy".to_owned()),
        ),
        (
            "expire-passkey-challenges",
            crate::proto::admin::CronRunOutcome::Success,
            2,
            32,
            at(3),
            None,
        ),
        (
            "settle-mint-invoices",
            crate::proto::admin::CronRunOutcome::Interrupted,
            2,
            12,
            at(9),
            None,
        ),
        (
            "settle-pending-melts",
            crate::proto::admin::CronRunOutcome::Abandoned,
            2,
            32,
            at(154),
            None,
        ),
    ];
    for (key, outcome, start, deadline, finished_at, error) in expected {
        let cron = with_runs.iter().find(|cron| cron.key == key).unwrap();
        let expected = crate::proto::admin::CronRun {
            slot: at(0),
            started_at: at(start),
            deadline: at(deadline),
            finished_at,
            outcome: outcome.into(),
            error,
        };
        assert!(cron.latest_run == Some(expected), "{key}");
    }
}

#[tokio::test]
async fn a_cron_rpc_without_its_grant_a_key_that_isn_t_one_or_no_switch_is_refused_unwritten() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();
    grant(&mut client, &first, &other_id, "SetCronEnabled").await.unwrap();
    let logged = logs(&served).await.len();

    let listed = crons(&mut client, &other).await;
    let ungranted = set_cron(&mut client, &first, "prune-cron-runs", Some(true)).await;
    let not_a_key = set_cron(&mut client, &other, "Not A Key", Some(true)).await;
    let empty = set_cron(&mut client, &other, "", Some(true)).await;
    let too_long = set_cron(&mut client, &other, &"a".repeat(65), Some(true)).await;
    let no_switch = set_cron(&mut client, &other, "prune-cron-runs", None).await;
    let removed = set_cron(&mut client, &other, "a-removed-cron", Some(true)).await;

    let forbidden = handlers::grpc::admin::FORBIDDEN;
    assert_status(listed, tonic::Code::PermissionDenied, forbidden, &[]);
    assert_status(ungranted, tonic::Code::PermissionDenied, forbidden, &[]);
    let not_a_cron_key = handlers::grpc::admin::NOT_A_CRON_KEY;
    assert_status(not_a_key, tonic::Code::InvalidArgument, not_a_cron_key, &[]);
    assert_status(empty, tonic::Code::InvalidArgument, not_a_cron_key, &[]);
    assert_status(too_long, tonic::Code::InvalidArgument, not_a_cron_key, &[]);
    let unset = "switch: a request sets one of on or off";
    assert_status(no_switch, tonic::Code::InvalidArgument, unset, &[]);
    assert_status(removed, tonic::Code::NotFound, handlers::grpc::admin::NO_CRON, &[]);
    assert_eq!(count(&served, "crons").await, 0);
    let answers: Vec<_> = logs(&served).await[logged..]
        .iter()
        .map(|(_, method, code)| (method.clone(), *code))
        .collect();
    let set = path("SetCronEnabled");
    assert_eq!(
        answers,
        [
            (path("ListCrons"), Some(7)),
            (set.clone(), Some(7)),
            (set.clone(), Some(3)),
            (set.clone(), Some(3)),
            (set.clone(), Some(3)),
            (set.clone(), Some(3)),
            (set, Some(5)),
        ]
    );
}

const BEGIN_PASSKEY_SIGN_IN: &str = "BeginPasskeySignIn";

const SIGN_OUT: &str = "SignOut";

async fn floor_channel(served: &crate::testing::Served) -> tonic::transport::Channel {
    let endpoint = tonic::transport::Channel::from_shared(served.admin_url.clone()).unwrap();
    endpoint.connect().await.unwrap()
}

fn admin_service() -> (String, Vec<String>) {
    let services = crate::serve::services(handlers::proto::admin::FILE_DESCRIPTOR_SET);
    let [(name, service)] = services.as_slice() else {
        panic!("{}: one service in the admin's descriptors", services.len());
    };
    (name.clone(), service.method.iter().map(|method| method.name().to_owned()).collect())
}

async fn raw_call(
    channel: tonic::transport::Channel,
    service: String,
    method: String,
) -> (String, tonic::Code, std::time::Duration) {
    let mut grpc = tonic::client::Grpc::new(channel);
    grpc.ready().await.unwrap();
    let path = format!("/{service}/{method}").parse().unwrap();
    let codec = tonic_prost::ProstCodec::<(), ()>::default();
    let came_in_at = std::time::Instant::now();
    let answer = grpc.unary(tonic::Request::new(()), path, codec).await;
    let took = came_in_at.elapsed();
    (method, answer.err().map_or(tonic::Code::Ok, |status| status.code()), took)
}

#[tokio::test]
async fn every_admin_rpc_s_error_answers_no_sooner_than_the_floor_and_a_success_at_once() {
    let floor: handlers::grpc::admin::floor::ErrorFloor = "1000".parse().unwrap();
    let served = crate::testing::Served::start_held(floor).await.unwrap();
    let (service, methods) = admin_service();
    let streams = usize::try_from(handlers::grpc::admin::STREAMS_PER_CONNECTION_MAX.get()).unwrap();
    let mut calls = tokio::task::JoinSet::new();
    for batch in methods.chunks(streams) {
        let channel = floor_channel(&served).await;
        for method in batch {
            calls.spawn(raw_call(channel.clone(), service.clone(), method.clone()));
        }
    }

    let answers = calls.join_all().await;
    let alone =
        raw_call(floor_channel(&served).await, service, BEGIN_PASSKEY_SIGN_IN.to_owned()).await;

    let (answered, refused): (Vec<_>, Vec<_>) =
        answers.into_iter().partition(|(_, code, _)| *code == tonic::Code::Ok);
    let answered: Vec<&str> = answered.iter().map(|(method, ..)| method.as_str()).collect();
    assert_eq!(answered, [BEGIN_PASSKEY_SIGN_IN]);
    for (method, code, took) in &refused {
        assert!(*took >= floor.get(), "{method}: {code:?} in {took:?}");
        assert!(*took < 2 * floor.get(), "{method}: {code:?} in {took:?}");
    }
    let (_, code, took) = alone;
    assert_eq!(code, tonic::Code::Ok);
    assert!(took < floor.get(), "{took:?}");
}

#[tokio::test]
async fn a_connection_holds_no_more_errors_at_once_than_its_streams_allow() {
    let floor: handlers::grpc::admin::floor::ErrorFloor = "1000".parse().unwrap();
    let served = crate::testing::Served::start_held(floor).await.unwrap();
    let channel = floor_channel(&served).await;
    let (service, _) = admin_service();
    let streams = handlers::grpc::admin::STREAMS_PER_CONNECTION_MAX.get();
    let settled =
        raw_call(channel.clone(), service.clone(), BEGIN_PASSKEY_SIGN_IN.to_owned()).await;
    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..=streams {
        calls.spawn(raw_call(channel.clone(), service.clone(), SIGN_OUT.to_owned()));
    }

    let answers = calls.join_all().await;

    assert_eq!(settled.1, tonic::Code::Ok);
    let mut took: Vec<std::time::Duration> = answers
        .into_iter()
        .map(|(_, code, took)| {
            assert_eq!(code, tonic::Code::Unauthenticated, "{took:?}");
            took
        })
        .collect();
    took.sort_unstable();
    let queued = took.pop().unwrap();
    assert_eq!(took.len(), usize::try_from(streams).unwrap());
    for took in &took {
        assert!(*took < 2 * floor.get(), "{took:?}");
    }
    assert!(queued >= 2 * floor.get(), "{queued:?}");
}

#[derive(Default, Clone)]
struct FloorWarnings(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for FloorWarnings {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let metadata = event.metadata();
        if *metadata.level() == tracing::Level::WARN
            && metadata.target() == "handlers::grpc::admin::floor"
        {
            let mut fields = FloorFields(Vec::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0.join(" "));
        }
    }
}

struct FloorFields(Vec<String>);

impl tracing::field::Visit for FloorFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "late_ms" => self.0.push("late_ms".to_owned()),
            name => self.0.push(format!("{name}={value:?}")),
        }
    }
}

async fn refused_sign_in(served: &crate::testing::Served, email: &str) -> tonic::Code {
    let mut client = crate::proto::admin::admin_service_client::AdminServiceClient::new(
        floor_channel(served).await,
    );
    let request = crate::proto::admin::SignInRequest {
        email: email.to_owned(),
        password: "correct horse battery staple".to_owned(),
        second_factor: Some(crate::proto::admin::sign_in_request::SecondFactor::None(())),
    };
    client.sign_in(request).await.err().map_or(tonic::Code::Ok, |status| status.code())
}

#[tokio::test]
async fn an_error_already_past_the_floor_answers_and_warns_that_it_was_late() {
    let warnings = FloorWarnings::default();
    let subscriber = tracing_subscriber::registry().with(warnings.clone());
    let guard = tracing::subscriber::set_default(subscriber);
    let kept = crate::testing::Served::start_held("1000".parse().unwrap()).await.unwrap();
    let late = crate::testing::Served::start().await.unwrap();

    let kept = refused_sign_in(&kept, "not an email").await;
    let none = warnings.0.lock().unwrap().clone();
    let late = refused_sign_in(&late, "nobody@example.com").await;
    drop(guard);

    assert_eq!((kept, late), (tonic::Code::InvalidArgument, tonic::Code::Unauthenticated));
    assert_eq!(none, Vec::<String>::new());
    assert_eq!(
        *warnings.0.lock().unwrap(),
        ["message=an admin call that failed took longer than the floor, so it answers now \
          floor_ms=1 late_ms"]
    );
}

#[tokio::test]
async fn a_holder_cannot_revoke_its_own_permission_over_grpc() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first_token = changed_as(&served, &mut client, EMAIL).await;
    let other_token = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other_token).await.unwrap();
    grant(&mut client, &first_token, &other_id, "RevokePermission").await.unwrap();

    let revoke_method = path("RevokePermission");
    let revoke_req = crate::proto::admin::RevokePermissionRequest {
        public_id: other_id,
        method: revoke_method.clone(),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(
                NO_FACTOR_TO_STEP_UP,
            ))),
        }),
    };
    let refused = client.revoke_permission(with_token(revoke_req, &other_token)).await;

    assert_status(
        refused,
        tonic::Code::InvalidArgument,
        handlers::grpc::admin::OF_ONESELF,
        &[NEW, &other_token],
    );
    let look = served.look().await.unwrap();
    let live: i64 = look
        .query_one(
            "SELECT count(*) FROM admin_user_permissions
             WHERE revoked_at IS NULL AND method = $1::text",
            &[&revoke_method],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(live, 1);
}

#[tokio::test]
async fn list_admins_enforces_permission_decrypts_emails_and_filters_active_only() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first_token = changed_as(&served, &mut client, "First@Example.com").await;
    let second_token = changed_as(&served, &mut client, "Second@Example.com").await;
    let first_id = who_am_i(&mut client, &first_token).await.unwrap();
    let second_id = who_am_i(&mut client, &second_token).await.unwrap();

    let forbidden = client
        .list_admins(with_token(
            crate::proto::admin::ListAdminsRequest {
                after: None,
                active_only: None,
                redact_personal_data: None,
            },
            &first_token,
        ))
        .await;
    assert_status(
        forbidden,
        tonic::Code::PermissionDenied,
        handlers::grpc::admin::FORBIDDEN,
        &[&first_token],
    );

    let (database, close_pool) = database_runtime::Database::build(
        served.test_database.database_url(),
        crate::databases::COMMAND,
    );
    let email = features::admins::Email::try_from("first@example.com".to_owned()).unwrap();
    let synced = database::within(
        database::Budget::of(1),
        features::admins::sync_permissions(
            &database.pool(),
            &blind_index::testing::indexes(),
            &email,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(synced, features::admins::SyncPermissionsOutcome::Synced { .. }));
    let second_email = features::admins::Email::try_from("second@example.com".to_owned()).unwrap();
    let deactivated = database::within(
        database::Budget::of(1),
        features::admin_sessions::deactivate(
            &database.pool(),
            &blind_index::testing::indexes(),
            &second_email,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(deactivated, features::admin_sessions::DeactivateOutcome::Deactivated));
    close_pool.close();

    let history = list(&mut client, &first_token, &first_id).await.unwrap();
    let (initial, recovered) = history.split_first().unwrap();
    assert!(matches!(
        initial.granter,
        Some(crate::proto::admin::permission::Granter::AtCreation(()))
    ));
    assert_eq!(
        recovered.len() + 1,
        database::queries::admin_user_permissions::PermissionMethod::ALL.len()
    );
    for grant in recovered {
        assert!(matches!(grant.granter, Some(crate::proto::admin::permission::Granter::Host(()))));
    }

    for after in [0, -1, i64::from(i32::MAX) + 1] {
        let bad_after = client
            .list_admins(with_token(
                crate::proto::admin::ListAdminsRequest {
                    after: Some(after),
                    active_only: None,
                    redact_personal_data: None,
                },
                &first_token,
            ))
            .await;
        assert_status(
            bad_after,
            tonic::Code::InvalidArgument,
            "after: must be between 1 and 2147483647",
            &[&first_token],
        );
    }

    let all = client
        .list_admins(with_token(
            crate::proto::admin::ListAdminsRequest {
                after: None,
                active_only: None,
                redact_personal_data: None,
            },
            &first_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(all.next_after, None);
    assert_eq!(all.admins.len(), 2);
    assert_eq!(all.admins[0].public_id, first_id);
    assert_eq!(all.admins[0].email, "First@Example.com");
    assert!(all.admins[0].deactivated_at.is_none());
    assert_eq!(all.admins[1].public_id, second_id);
    assert_eq!(all.admins[1].email, "Second@Example.com");
    assert!(all.admins[1].deactivated_at.is_some());

    let active = client
        .list_admins(with_token(
            crate::proto::admin::ListAdminsRequest {
                after: None,
                active_only: Some(true),
                redact_personal_data: None,
            },
            &first_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(active.admins.len(), 1);
    assert_eq!(active.admins[0].public_id, first_id);
    assert_eq!(active.admins[0].email, "First@Example.com");
}

#[tokio::test]
async fn operational_controls_enforce_permissions_circuit_breakers_and_notify_peers() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;

    let forbidden_get =
        client.get_controls(with_token(crate::proto::admin::GetControlsRequest {}, &token)).await;
    assert_status(
        forbidden_get,
        tonic::Code::PermissionDenied,
        handlers::grpc::admin::FORBIDDEN,
        &[&token],
    );
    let forbidden_set = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: Some(true),
                melt_disabled: None,
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Keep(())),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await;
    assert_status(
        forbidden_set,
        tonic::Code::PermissionDenied,
        handlers::grpc::admin::FORBIDDEN,
        &[&token],
    );

    let (database, close_pool) = database_runtime::Database::build(
        served.test_database.database_url(),
        crate::databases::COMMAND,
    );
    let email = features::admins::Email::try_from(EMAIL.to_owned()).unwrap();
    let synced = database::within(
        database::Budget::of(1),
        features::admins::sync_permissions(
            &database.pool(),
            &blind_index::testing::indexes(),
            &email,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(synced, features::admins::SyncPermissionsOutcome::Synced { .. }));

    let peer_cache = features::operational_controls::ControlsCache::default();
    let (peer_sessions, _close_peer_sessions) =
        database_runtime::Sessions::new(served.test_database.database_url());
    let peer_watches = serialmint::watch::Builder::new().build();
    let (peer_stop, peer_guard) = stop::new();
    let peer_task = tokio::spawn(serialmint::watch::run(
        peer_watches,
        peer_cache.clone(),
        database.clone(),
        peer_sessions,
        peer_stop,
    ));

    let initial = client
        .get_controls(with_token(crate::proto::admin::GetControlsRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(!initial.mint_disabled);
    assert!(!initial.melt_disabled);
    assert_eq!(initial.motd, None);
    assert!(initial.last_change.is_none());

    let empty_update = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: None,
                melt_disabled: None,
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Keep(())),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await;
    assert_eq!(empty_update.err().unwrap().code(), tonic::Code::InvalidArgument);

    let bad_motd = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: None,
                melt_disabled: None,
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                    String::new(),
                )),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await;
    assert_eq!(bad_motd.err().unwrap().code(), tonic::Code::InvalidArgument);

    let post_json = |uri: &str, body: serde_json::Value| {
        axum::http::Request::post(uri)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap()
    };
    let get_json =
        |uri: &str| axum::http::Request::get(uri).body(axum::body::Body::empty()).unwrap();

    let quote_response = served
        .rest(post_json("/v1/mint/quote/bolt11", serde_json::json!({ "amount": 8, "unit": "sat" })))
        .await;
    assert_eq!(quote_response.status(), axum::http::StatusCode::OK);
    let quote_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(quote_response.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let quote_id = quote_body["quote"].as_str().unwrap().to_owned();
    let (payment_hash, _, _) = lightning.last_invoice().unwrap();
    lightning.settle(payment_hash);
    let settled = served.settle_mint_invoices().await.unwrap();
    assert_eq!(settled.credited, 1);

    let secp = bitcoin::secp256k1::Secp256k1::new();
    let external_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x33; 32]).unwrap();
    let make_external_invoice = |seed: u8| {
        let hash = bitcoin::hashes::sha256::Hash::const_hash(&[seed; 32]);
        lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
            .description("melt pause test".to_owned())
            .payment_hash(hash)
            .payment_secret(lightning_invoice::PaymentSecret([seed; 32]))
            .duration_since_epoch(std::time::Duration::from_secs(serialmint::clock::unix_seconds()))
            .expiry_time(std::time::Duration::from_hours(1))
            .min_final_cltv_expiry_delta(144)
            .amount_milli_satoshis(4_000)
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &external_key))
            .unwrap()
            .to_string()
    };
    let pre_pause_melt_quote_resp = served
        .rest(post_json(
            "/v1/melt/quote/bolt11",
            serde_json::json!({ "request": make_external_invoice(0x41), "unit": "sat" }),
        ))
        .await;
    assert_eq!(pre_pause_melt_quote_resp.status(), axum::http::StatusCode::OK);
    let pre_pause_melt_quote_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(pre_pause_melt_quote_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let pre_pause_melt_quote_id = pre_pause_melt_quote_body["quote"].as_str().unwrap().to_owned();

    let paused = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: Some(true),
                melt_disabled: Some(true),
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                    "Maintenance pause".to_owned(),
                )),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(paused.mint_disabled);
    assert!(paused.melt_disabled);
    assert_eq!(paused.motd.as_deref(), Some("Maintenance pause"));
    assert_eq!(paused.effective_motd, paused.motd);

    let reported = client
        .get_controls(with_token(crate::proto::admin::GetControlsRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(reported.mint_disabled);
    assert!(reported.melt_disabled);
    assert_eq!(reported.motd.as_deref(), Some("Maintenance pause"));
    assert_eq!(reported.effective_motd, reported.motd);
    assert!(reported.last_change.is_some());

    let info_response = served.rest(get_json("/v1/info")).await;
    assert_eq!(info_response.status(), axum::http::StatusCode::OK);
    let info_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(info_response.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(info_body["nuts"]["4"]["disabled"], true);
    assert_eq!(info_body["nuts"]["5"]["disabled"], true);
    assert_eq!(info_body["motd"], "Maintenance pause");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let snap = peer_cache.snapshot();
        if snap.mint_disabled
            && snap.melt_disabled
            && snap.motd.as_ref().map(features::info::Motd::as_str) == Some("Maintenance pause")
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "peer cache did not update: {snap:?}");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    let blocked_mint = served
        .rest(post_json("/v1/mint/quote/bolt11", serde_json::json!({ "amount": 8, "unit": "sat" })))
        .await;
    assert_eq!(blocked_mint.status(), axum::http::StatusCode::BAD_REQUEST);
    let blocked_mint_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(blocked_mint.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(blocked_mint_body["code"], 20003);

    let existing_quote = served.rest(get_json(&format!("/v1/mint/quote/bolt11/{quote_id}"))).await;
    assert_eq!(existing_quote.status(), axum::http::StatusCode::OK);

    let keysets_resp = served.rest(get_json("/v1/keysets")).await;
    let keysets_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(keysets_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let keyset_id = keysets_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let keys_resp = served.rest(get_json(&format!("/v1/keys/{keyset_id}"))).await;
    let keys_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(keys_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let mint_pub_8 = keys_body["keysets"][0]["keys"]["8"].as_str().unwrap();
    let mint_pub_8 = cashu::Point::from_hex(mint_pub_8).unwrap();

    let secret = "paid-before-pause-secret-01";
    let blinding = cashu::Scalar::from_bytes(&[7; 32]).unwrap();
    let blinded = cashu::blind(secret.as_bytes(), &blinding).unwrap();
    let mint_resp = served
        .rest(post_json(
            "/v1/mint/bolt11",
            serde_json::json!({
                "quote": quote_id,
                "outputs": [{
                    "amount": 8,
                    "id": keyset_id,
                    "B_": blinded.to_hex(),
                }],
            }),
        ))
        .await;
    assert_eq!(mint_resp.status(), axum::http::StatusCode::OK);
    let mint_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(mint_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let c_blind =
        cashu::Point::from_hex(mint_body["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let c_unblind = cashu::unblind(&c_blind, &blinding, &mint_pub_8).unwrap();

    let swap_secret = "swap-during-pause-secret-01";
    let swap_blinding = cashu::Scalar::from_bytes(&[9; 32]).unwrap();
    let swap_blinded = cashu::blind(swap_secret.as_bytes(), &swap_blinding).unwrap();
    let swap_resp = served
        .rest(post_json(
            "/v1/swap",
            serde_json::json!({
                "inputs": [{
                    "amount": 8,
                    "id": keyset_id,
                    "secret": secret,
                    "C": c_unblind.to_hex(),
                }],
                "outputs": [{
                    "amount": 8,
                    "id": keyset_id,
                    "B_": swap_blinded.to_hex(),
                }],
            }),
        ))
        .await;
    assert_eq!(swap_resp.status(), axum::http::StatusCode::OK);
    let swap_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(swap_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    let swap_c_blind =
        cashu::Point::from_hex(swap_body["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let swap_c_unblind = cashu::unblind(&swap_c_blind, &swap_blinding, &mint_pub_8).unwrap();

    let melt_request_body = serde_json::json!({
        "quote": pre_pause_melt_quote_id,
        "inputs": [{
            "amount": 8,
            "id": keyset_id,
            "secret": swap_secret,
            "C": swap_c_unblind.to_hex(),
        }],
    });
    let blocked_melt_exec =
        served.rest(post_json("/v1/melt/bolt11", melt_request_body.clone())).await;
    assert_eq!(blocked_melt_exec.status(), axum::http::StatusCode::BAD_REQUEST);
    let blocked_melt_exec_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(blocked_melt_exec.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(blocked_melt_exec_body["code"], 20010);

    let blocked_melt = served
        .rest(post_json(
            "/v1/melt/quote/bolt11",
            serde_json::json!({ "request": make_external_invoice(0x44), "unit": "sat" }),
        ))
        .await;
    assert_eq!(blocked_melt.status(), axum::http::StatusCode::BAD_REQUEST);
    let blocked_melt_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(blocked_melt.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(blocked_melt_body["code"], 20010);

    let resumed = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: Some(false),
                melt_disabled: Some(false),
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Clear(())),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(!resumed.mint_disabled);
    assert!(!resumed.melt_disabled);
    assert_eq!(resumed.motd, None);
    assert_eq!(resumed.effective_motd, None);

    let executed_melt = served.rest(post_json("/v1/melt/bolt11", melt_request_body.clone())).await;
    assert_eq!(executed_melt.status(), axum::http::StatusCode::OK);

    let repaused = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: None,
                melt_disabled: Some(true),
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Keep(())),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(repaused.melt_disabled);

    let replayed_melt = served.rest(post_json("/v1/melt/bolt11", melt_request_body)).await;
    assert_eq!(replayed_melt.status(), axum::http::StatusCode::OK);

    let final_resume = client
        .set_controls(with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: None,
                melt_disabled: Some(false),
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Keep(())),
                proof: Some(password_proof()),
            },
            &token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(!final_resume.melt_disabled);

    let after_resume = client
        .get_controls(with_token(crate::proto::admin::GetControlsRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(!after_resume.mint_disabled);
    assert!(!after_resume.melt_disabled);
    assert_eq!(after_resume.motd, None);

    let all_logs = logs(&served).await;
    assert!(all_logs.iter().any(|(_, path, code)| {
        path == "/serialmint.admin.v1.AdminService/SetControls" && *code == Some(0)
    }));

    drop(peer_guard);
    peer_task.await.unwrap().unwrap();
    close_pool.close();
}

#[tokio::test]
async fn dismiss_message_enforces_permission_preconditions_and_logs_encrypted_reason() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();

    let (pg, connection) =
        tokio_postgres::connect(served.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    let pg_task = tokio::spawn(connection);
    let dead_id: i64 = pg
        .query_one(
            "INSERT INTO outbox \
             (address, payload, created_at, available_at, kind, concurrency, tries_max, \
              pause_first_ms, pause_max_ms, attempts, revivals, dead_at, last_error) \
             VALUES ('test-dismiss-rpc', '{}'::jsonb, now(), now(), 'lasting', 'concurrent', \
                     1, 1000, 1000, 1, 0, now(), 'boom') \
             RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let live_id: i64 = pg
        .query_one(
            "INSERT INTO outbox \
             (address, payload, created_at, available_at, kind, concurrency, tries_max, \
              pause_first_ms, pause_max_ms, attempts, revivals) \
             VALUES ('test-dismiss-rpc', '{}'::jsonb, now(), now(), 'lasting', 'concurrent', \
                     1, 1000, 1000, 0, 0) \
             RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);

    let forbidden = client
        .dismiss_message(with_token(
            crate::proto::admin::DismissMessageRequest {
                id: dead_id,
                reason: "OPS-100 cleanup".to_owned(),
            },
            &other,
        ))
        .await;
    assert_status(forbidden, tonic::Code::PermissionDenied, handlers::grpc::admin::FORBIDDEN, &[]);

    let grant = crate::proto::admin::GrantPermissionRequest {
        public_id: other_id,
        method: "/serialmint.admin.v1.AdminService/DismissMessage".to_owned(),
        expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(())),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(
                crate::proto::admin::PasswordProof {
                    password: NEW.to_owned(),
                    second_factor: NO_FACTOR_TO_STEP_UP,
                },
            )),
        }),
    };
    client.grant_permission(with_token(grant, &first)).await.unwrap();

    let blank = client
        .dismiss_message(with_token(
            crate::proto::admin::DismissMessageRequest { id: dead_id, reason: "   ".to_owned() },
            &other,
        ))
        .await;
    assert_status(blank, tonic::Code::InvalidArgument, "reason: must not be empty", &[]);

    let too_long = client
        .dismiss_message(with_token(
            crate::proto::admin::DismissMessageRequest {
                id: dead_id,
                reason: "a".repeat(handlers::grpc::admin::RECONCILE_REASON_BYTES_MAX + 1),
            },
            &other,
        ))
        .await;
    assert_status(
        too_long,
        tonic::Code::InvalidArgument,
        "reason: must be at most 1024 bytes",
        &[],
    );

    let not_dead = client
        .dismiss_message(with_token(
            crate::proto::admin::DismissMessageRequest {
                id: live_id,
                reason: "OPS-101 live".to_owned(),
            },
            &other,
        ))
        .await;
    assert_status(
        not_dead,
        tonic::Code::FailedPrecondition,
        handlers::grpc::admin::MESSAGE_NOT_DEAD,
        &[],
    );

    client
        .dismiss_message(with_token(
            crate::proto::admin::DismissMessageRequest {
                id: dead_id,
                reason: "OPS-102 historical".to_owned(),
            },
            &other,
        ))
        .await
        .unwrap();

    let remaining: i64 = pg
        .query_one("SELECT count(*) FROM outbox WHERE id = $1", &[&dead_id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(remaining, 0);

    let entries = logs(&served).await;
    let dismiss_log = entries
        .iter()
        .rev()
        .find(|entry| entry.1 == "/serialmint.admin.v1.AdminService/DismissMessage")
        .expect("DismissMessage audit log entry");
    assert_eq!(dismiss_log.2, Some(0));
    let opened = bodies(&served)
        .await
        .into_iter()
        .rev()
        .find(|(method, _)| method == "/serialmint.admin.v1.AdminService/DismissMessage")
        .expect("DismissMessage audit log body")
        .1;
    let decoded = crate::proto::admin::DismissMessageRequest::decode(opened.as_slice()).unwrap();
    assert_eq!(decoded.id, dead_id);
    assert_eq!(decoded.reason, "OPS-102 historical");

    drop(pg);
    pg_task.await.unwrap().unwrap();
}

struct Transactions {
    spans: opentelemetry_sdk::trace::InMemorySpanExporter,
    traces: std::sync::atomic::AtomicU64,
}

impl Transactions {
    fn watched() -> (Self, tracing::subscriber::DefaultGuard) {
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
            .with_simple_exporter(spans.clone())
            .build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
        let subscriber = tracing_subscriber::registry().with(layer);
        let traces = std::sync::atomic::AtomicU64::new(1);
        (Self { spans, traces }, tracing::subscriber::set_default(subscriber))
    }

    fn new_trace(&self) -> String {
        let trace = self.traces.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("{trace:032x}")
    }

    fn statements_of(&self, trace: &str) -> Vec<(String, Vec<String>)> {
        let trace = opentelemetry::trace::TraceId::from_hex(trace).unwrap();
        let spans = self.spans.get_finished_spans().unwrap();
        let of_request = spans.iter().filter(|span| {
            span.span_context.trace_id() == trace && span.name.ends_with(" transaction")
        });
        let statements = |span: &opentelemetry_sdk::trace::SpanData| {
            span.events.iter().map(|event| event.name.to_string()).collect()
        };
        of_request.map(|span| (span.name.to_string(), statements(span))).collect()
    }
}

fn traced<T>(message: T, token: &str, trace: &str) -> tonic::Request<T> {
    let mut request = with_token(message, token);
    let traceparent = format!("00-{trace}-00f067aa0ba902b7-01").parse().unwrap();
    request.metadata_mut().insert("traceparent", traceparent);
    request
}

pub(crate) async fn grant_all(served: &crate::testing::Served, email: &str) {
    let email = features::admins::Email::try_from(email.to_owned()).unwrap();
    let (database, indexes) = (served.database_pool(), blind_index::testing::indexes());
    let sync = features::admins::sync_permissions(&database, &indexes, &email);
    let synced = database::within(database::Budget::of(1), sync).await.unwrap();
    assert!(matches!(synced, features::admins::SyncPermissionsOutcome::Synced { .. }));
}

type Counted = (&'static str, i16, usize, usize);

async fn count_each_of_one_step(
    client: &mut Client,
    transactions: &Transactions,
    token: &str,
    public_id: &str,
) -> Vec<Counted> {
    let mut counted = Vec::new();
    macro_rules! count {
        ($method:ident, $message:expr) => {{
            let trace = transactions.new_trace();
            let result = client.$method(traced($message, token, &trace)).await;
            let transactions = transactions.statements_of(&trace);
            let statements = transactions.iter().map(|(_, sent)| sent.len()).sum();
            counted.push((stringify!($method), code_of(&result), transactions.len(), statements));
        }};
    }
    count!(get_controls, crate::proto::admin::GetControlsRequest {});
    count!(get_activity, crate::proto::admin::GetActivityRequest {});
    count!(list_keysets, crate::proto::admin::ListKeysetsRequest {});
    count!(
        list_admins,
        crate::proto::admin::ListAdminsRequest {
            after: None,
            active_only: None,
            redact_personal_data: None
        }
    );
    count!(
        list_dead_messages,
        crate::proto::admin::ListDeadMessagesRequest { address: None, after: None }
    );
    count!(list_pending_melts, crate::proto::admin::ListPendingMeltsRequest { after: None });
    count!(list_crons, crate::proto::admin::ListCronsRequest {});
    count!(get_solvency, crate::proto::admin::GetSolvencyRequest {});
    count!(list_admin_logs, crate::proto::admin::ListAdminLogsRequest::default());
    let public_id = public_id.to_owned();
    count!(
        list_permissions,
        crate::proto::admin::ListPermissionsRequest { public_id, after: None, status: None }
    );
    count!(
        set_cron_enabled,
        crate::proto::admin::SetCronEnabledRequest {
            key: "prune-cron-runs".to_owned(),
            switch: Some(cron_switch(false)),
        }
    );
    count!(revive_message, crate::proto::admin::ReviveMessageRequest { id: 1 });
    count!(
        dismiss_message,
        crate::proto::admin::DismissMessageRequest { id: 1, reason: "OPS-1".to_owned() }
    );
    counted
}

#[tokio::test]
async fn a_permissioned_rpc_of_one_step_runs_in_one_transaction_of_few_statements() {
    let (transactions, _subscriber) = Transactions::watched();
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    let public_id = who_am_i(&mut client, &token).await.unwrap();
    let issued = admin_of(&served, OTHER).await;
    let issued = sign_in(&mut client, OTHER, &issued).await.unwrap().session_token;

    let unknown = "A".repeat(43);
    for (refused, code) in [(&unknown, 16), (&issued, 7), (&token, 7)] {
        let logged = logs(&served).await.len();
        let counted = count_each_of_one_step(&mut client, &transactions, refused, &public_id).await;
        assert_eq!(counted.len(), 13);
        for (name, answered, transactions, statements) in counted {
            assert_eq!((answered, transactions, statements), (code, 1, 3), "{name}");
        }
        let logs = logs(&served).await;
        assert_eq!(logs.len(), logged + 13);
        assert!(logs[logged..].iter().all(|(_, _, logged)| *logged == Some(code)), "{logs:?}");
    }

    grant_all(&served, EMAIL).await;
    let logged = logs(&served).await.len();
    let counted = count_each_of_one_step(&mut client, &transactions, &token, &public_id).await;
    assert_eq!(
        counted,
        [
            ("get_controls", 0, 1, 4),
            ("get_activity", 0, 1, 4),
            ("list_keysets", 0, 1, 4),
            ("list_admins", 0, 1, 4),
            ("list_dead_messages", 0, 1, 4),
            ("list_pending_melts", 0, 1, 4),
            ("list_crons", 0, 1, 5),
            ("get_solvency", 0, 1, 5),
            ("list_admin_logs", 0, 1, 4),
            ("list_permissions", 0, 1, 7),
            ("set_cron_enabled", 0, 1, 5),
            ("revive_message", 5, 1, 5),
            ("dismiss_message", 9, 1, 4),
        ]
    );
    let codes: Vec<_> = counted.iter().map(|(_, code, _, _)| Some(*code)).collect();
    let logs = logs(&served).await;
    let logged: Vec<_> = logs[logged..].iter().map(|(_, _, code)| *code).collect();
    assert_eq!(logged, codes);
}

#[tokio::test]
async fn a_step_up_rpc_still_logs_in_two_phases_with_one_lookup_in_each_transaction() {
    let (transactions, _subscriber) = Transactions::watched();
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let public_id = who_am_i(&mut client, &other).await.unwrap();

    let trace = transactions.new_trace();
    let request = grant_request(&public_id, &path("ListKeysets"), NEVER);
    client.grant_permission(traced(request, &token, &trace)).await.unwrap();

    let transactions = transactions.statements_of(&trace);
    let statements: Vec<usize> = transactions.iter().map(|(_, sent)| sent.len()).collect();
    assert_eq!(statements, [2, 3, 10, 1], "{transactions:?}");
}

#[tokio::test]
async fn a_mutation_whose_answer_cant_be_written_is_refused_and_leaves_no_change_and_no_log() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    grant_all(&served, EMAIL).await;
    let logged = logs(&served).await;
    let look = served.look().await.unwrap();
    let refuse = "ALTER TABLE admin_log_answers
                    ADD CONSTRAINT admin_log_answers_refused CHECK (FALSE) NOT VALID";
    look.batch_execute(refuse).await.unwrap();

    let switched = set_cron(&mut client, &token, "prune-cron-runs", Some(false)).await;

    assert_status(switched, tonic::Code::Internal, "internal error", &[]);
    assert_eq!(count(&served, "crons").await, 0);
    assert_eq!(logs(&served).await, logged);
}

#[tokio::test]
async fn an_admin_reads_its_permissions_the_limits_the_paying_account_and_the_activity() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    grant_all(&served, EMAIL).await;

    let who = client.who_am_i(with_token(crate::proto::admin::WhoAmIRequest {}, &token)).await;
    let who = who.unwrap().into_inner();
    assert_eq!(
        who.permissions.len(),
        database::queries::admin_user_permissions::PermissionMethod::ALL.len()
    );
    assert!(who.permissions.is_sorted(), "{:?}", who.permissions);
    assert!(who.permissions.contains(&path("GetActivity")), "{:?}", who.permissions);
    assert!(!who.totp_on);

    let controls =
        client.get_controls(with_token(crate::proto::admin::GetControlsRequest {}, &token)).await;
    let limits = controls.unwrap().into_inner().limits.unwrap();
    let (mint, melt) = (features::mint::MintLimits::DEFAULT, features::melt::MeltLimits::DEFAULT);
    assert_eq!(
        (limits.mint_min_satoshis, limits.mint_max_satoshis),
        (mint.min_amount(), mint.max_amount())
    );
    assert_eq!(
        (limits.melt_min_satoshis, limits.melt_max_satoshis),
        (melt.min_amount(), melt.max_amount())
    );
    assert_eq!(limits.liabilities_max_satoshis, None);

    for (balance, expected) in [
        (
            Some(777),
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountSatoshis(777),
        ),
        (
            None,
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnavailable(()),
        ),
    ] {
        lightning.set_paying_account_satoshis(balance);
        let request = with_token(crate::proto::admin::GetSolvencyRequest {}, &token);
        let solvency = client.get_solvency(request).await.unwrap().into_inner();
        assert!(solvency.paying_account == Some(expected), "{balance:?}");
        assert!(solvency.evaluation.unwrap().solvent, "{balance:?}");
        assert_eq!(solvency.liabilities_max_satoshis, None);
    }

    let activity =
        client.get_activity(with_token(crate::proto::admin::GetActivityRequest {}, &token)).await;
    let activity = activity.unwrap().into_inner();
    assert_eq!(activity.days.len(), 30);
    let starts: Vec<_> = activity.days.iter().map(|day| day.start.unwrap().seconds).collect();
    assert!(starts.windows(2).all(|pair| pair[1] - pair[0] == 86_400), "{starts:?}");
    assert!(starts.iter().all(|start| start % 86_400 == 0), "{starts:?}");
    assert!(activity.days.iter().all(|day| day.mints == 0 && day.melts == 0));
    assert_eq!(activity.errors.unwrap().dead_messages, 0);
}

#[tokio::test]
async fn solvency_asks_lnd_only_for_a_permitted_admin_and_while_the_report_is_still_read() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    let calls = || (lightning.reserve_balance_calls(), lightning.paying_account_calls());

    let unknown = "A".repeat(43);
    for (refused, code) in
        [(&unknown, tonic::Code::Unauthenticated), (&token, tonic::Code::PermissionDenied)]
    {
        let request = with_token(crate::proto::admin::GetSolvencyRequest {}, refused);
        assert_eq!(client.get_solvency(request).await.err().unwrap().code(), code);
    }
    assert_eq!(calls(), (0, 0));

    grant_all(&served, EMAIL).await;
    let look = served.look().await.unwrap();
    look.batch_execute("BEGIN; LOCK TABLE keyset_balance_deltas IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let release = async {
        let asked = async {
            while calls() != (1, 1) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), asked).await.unwrap();
        look.batch_execute("COMMIT").await.unwrap();
    };
    let request = with_token(crate::proto::admin::GetSolvencyRequest {}, &token);
    let (solvency, ()) = tokio::join!(client.get_solvency(request), release);

    assert!(solvency.unwrap().into_inner().evaluation.unwrap().solvent);
    assert_eq!(calls(), (1, 1));
}

#[tokio::test]
async fn personal_data_is_redacted_from_admins_and_logs_only_when_asked() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let token = changed_as(&served, &mut client, EMAIL).await;
    grant_all(&served, EMAIL).await;

    for (redact, shown) in [(None, EMAIL), (Some(false), EMAIL), (Some(true), "a***@example.com")] {
        let request = crate::proto::admin::ListAdminsRequest {
            after: None,
            active_only: None,
            redact_personal_data: redact,
        };
        let admins = client.list_admins(with_token(request, &token)).await.unwrap().into_inner();
        let emails: Vec<_> = admins.admins.iter().map(|admin| admin.email.as_str()).collect();
        assert_eq!(emails, [shown], "{redact:?}");

        let request = crate::proto::admin::ListAdminLogsRequest {
            methods: vec!["SignIn".to_owned()],
            redact_personal_data: redact,
            ..crate::proto::admin::ListAdminLogsRequest::default()
        };
        let logs = client.list_admin_logs(with_token(request, &token)).await.unwrap().into_inner();
        assert!(!logs.logs.is_empty());
        for log in logs.logs {
            let body = crate::proto::admin::SignInRequest::decode(log.request_body.as_slice());
            assert_eq!(body.unwrap().email, shown, "{redact:?}");
        }
    }
}

#[tokio::test]
async fn list_permissions_filters_live_and_past_grants_and_logs_the_status() {
    let served = crate::testing::Served::start().await.unwrap();
    let mut client = client(&served.admin_url).await;
    let first = changed_as(&served, &mut client, EMAIL).await;
    let other = changed_as(&served, &mut client, OTHER).await;
    let other_id = who_am_i(&mut client, &other).await.unwrap();
    grant_all(&served, EMAIL).await;

    grant(&mut client, &first, &other_id, "ListKeysets").await.unwrap();
    grant(&mut client, &first, &other_id, "SetControls").await.unwrap();
    let revoke = crate::proto::admin::RevokePermissionRequest {
        public_id: other_id.clone(),
        method: path("ListKeysets"),
        proof: Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(by_password(
                NO_FACTOR_TO_STEP_UP,
            ))),
        }),
    };
    client.revoke_permission(with_token(revoke, &first)).await.unwrap();

    let status_of = |kind| Some(crate::proto::admin::PermissionStatus { kind: Some(kind) });
    let all_default = client
        .list_permissions(with_token(
            crate::proto::admin::ListPermissionsRequest {
                public_id: other_id.clone(),
                after: None,
                status: None,
            },
            &first,
        ))
        .await
        .unwrap()
        .into_inner();
    let all_explicit = client
        .list_permissions(with_token(
            crate::proto::admin::ListPermissionsRequest {
                public_id: other_id.clone(),
                after: None,
                status: status_of(crate::proto::admin::permission_status::Kind::All(())),
            },
            &first,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(all_default.permissions.len(), 2);
    assert_eq!(all_explicit.permissions.len(), 2);

    let live = client
        .list_permissions(with_token(
            crate::proto::admin::ListPermissionsRequest {
                public_id: other_id.clone(),
                after: None,
                status: status_of(crate::proto::admin::permission_status::Kind::Live(())),
            },
            &first,
        ))
        .await
        .unwrap()
        .into_inner();
    let live_methods: Vec<_> = live.permissions.iter().map(|perm| perm.method.as_str()).collect();
    assert_eq!(live_methods, [path("SetControls")]);
    assert_eq!(live.next_after, None);

    let past = client
        .list_permissions(with_token(
            crate::proto::admin::ListPermissionsRequest {
                public_id: other_id.clone(),
                after: None,
                status: status_of(crate::proto::admin::permission_status::Kind::Past(())),
            },
            &first,
        ))
        .await
        .unwrap()
        .into_inner();
    let past_methods: Vec<_> = past.permissions.iter().map(|perm| perm.method.as_str()).collect();
    assert_eq!(past_methods, [path("ListKeysets")]);
    assert_eq!(past.next_after, None);

    let invalid = client
        .list_permissions(with_token(
            crate::proto::admin::ListPermissionsRequest {
                public_id: other_id,
                after: None,
                status: Some(crate::proto::admin::PermissionStatus { kind: None }),
            },
            &first,
        ))
        .await;
    let Err(status) = invalid else {
        panic!("expected InvalidArgument for empty PermissionStatus");
    };
    assert_eq!(status.code(), tonic::Code::InvalidArgument);

    let log_request = crate::proto::admin::ListAdminLogsRequest {
        methods: vec!["ListPermissions".to_owned()],
        ..crate::proto::admin::ListAdminLogsRequest::default()
    };
    let logged =
        client.list_admin_logs(with_token(log_request, &first)).await.unwrap().into_inner();
    let statuses: Vec<_> = logged
        .logs
        .iter()
        .map(|entry| {
            crate::proto::admin::ListPermissionsRequest::decode(entry.request_body.as_slice())
                .unwrap()
                .status
                .and_then(|status| status.kind)
                .map(|kind| match kind {
                    crate::proto::admin::permission_status::Kind::All(()) => "all",
                    crate::proto::admin::permission_status::Kind::Live(()) => "live",
                    crate::proto::admin::permission_status::Kind::Past(()) => "past",
                })
        })
        .collect();
    assert_eq!(statuses, [None, Some("all"), Some("live"), Some("past"), None]);
}
