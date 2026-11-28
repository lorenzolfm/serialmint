pub const ISSUER: &str = env!("CARGO_PKG_NAME");

pub enum Offered {
    Nothing,
    Totp(totp::Code),
    RecoveryCode(totp::RecoveryCode),
}

pub(crate) enum Factor {
    Nothing,
    Totp(totp::Code),
    RecoveryCode(database::queries::admin_user_totps::RecoveryCodeBlindIndex),
}

impl Factor {
    pub(crate) fn blind_indexed(offered: Offered, indexes: &blind_index::Indexes) -> Self {
        match offered {
            Offered::Nothing => Self::Nothing,
            Offered::Totp(code) => Self::Totp(code),
            Offered::RecoveryCode(code) => Self::RecoveryCode(
                database::queries::admin_user_totps::RecoveryCodeBlindIndex::generate(
                    indexes,
                    code.expose(),
                ),
            ),
        }
    }
}

pub(crate) enum OnFactor {
    Nothing,
    Totp { code: totp::Code, secret: Option<totp::Secret> },
    RecoveryCode(database::queries::admin_user_totps::RecoveryCodeBlindIndex),
}

pub(crate) enum Second {
    Off(Factor),
    On { totp_id: database::types::AdminTotpId, factor: OnFactor },
}

pub(crate) fn open_for(
    cipher: &impl seal::Open,
    totp: Option<&database::queries::admin_user_totps::Totp>,
    factor: Factor,
    password: database::queries::admin_user_auth_attempts::PasswordCheck,
) -> Result<Second, seal::OpenError> {
    let Some(totp) = totp else {
        return Ok(Second::Off(factor));
    };
    let factor = match factor {
        Factor::Nothing => OnFactor::Nothing,
        Factor::Totp(code) => {
            let secret = match password {
                database::queries::admin_user_auth_attempts::PasswordCheck::Matches => {
                    Some(open(cipher, &totp.secret)?)
                },
                database::queries::admin_user_auth_attempts::PasswordCheck::Wrong => None,
            };
            OnFactor::Totp { code, secret }
        },
        Factor::RecoveryCode(tag) => OnFactor::RecoveryCode(tag),
    };
    Ok(Second::On { totp_id: totp.id, factor })
}

fn open(
    cipher: &impl seal::Open,
    sealed: &database::types::SealedBytea<database::queries::admin_user_totps::SecretClass>,
) -> Result<totp::Secret, seal::OpenError> {
    let opened: zeroize::Zeroizing<Vec<u8>> = zeroize::Zeroizing::new(cipher.open(sealed)?);
    let secret = totp::Secret::from_bytes(&opened);
    Ok(secret.unwrap_or_else(|error| unreachable!("a sealed TOTP secret opens whole: {error}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChangedMeanwhile;

pub(crate) struct Paired<'second>(Pairing<'second>);

enum Pairing<'second> {
    NotAsked,
    Missing,
    CodeOfNoTotp,
    Code {
        totp: database::queries::admin_user_totps::Totp,
        code: &'second totp::Code,
        secret: Option<&'second totp::Secret>,
    },
    RecoveryCode {
        totp_id: Option<database::types::AdminTotpId>,
        tag: &'second database::queries::admin_user_totps::RecoveryCodeBlindIndex,
    },
}

const fn paired_off(factor: &Factor) -> Pairing<'_> {
    match factor {
        Factor::Nothing => Pairing::NotAsked,
        Factor::Totp(_) => Pairing::CodeOfNoTotp,
        Factor::RecoveryCode(tag) => Pairing::RecoveryCode { totp_id: None, tag },
    }
}

fn paired_on(on: database::queries::admin_user_totps::Totp, factor: &OnFactor) -> Pairing<'_> {
    match factor {
        OnFactor::Nothing => Pairing::Missing,
        OnFactor::Totp { code, secret } => {
            Pairing::Code { totp: on, code, secret: secret.as_ref() }
        },
        OnFactor::RecoveryCode(tag) => Pairing::RecoveryCode { totp_id: Some(on.id), tag },
    }
}

pub(crate) fn pair_unchanged(
    second: &Second,
    on: Option<database::queries::admin_user_totps::Totp>,
) -> Result<Paired<'_>, ChangedMeanwhile> {
    match (second, on) {
        (Second::Off(factor), None) => Ok(Paired(paired_off(factor))),
        (Second::On { totp_id, factor }, Some(on)) if *totp_id == on.id => {
            Ok(Paired(paired_on(on, factor)))
        },
        (Second::Off(_), Some(_)) | (Second::On { .. }, _) => Err(ChangedMeanwhile),
    }
}

pub(crate) fn pair_as_now(
    second: &Second,
    on: Option<database::queries::admin_user_totps::Totp>,
) -> Result<Paired<'_>, ChangedMeanwhile> {
    let pairing = match (second, on) {
        (Second::Off(factor), None) => paired_off(factor),
        (Second::On { totp_id, factor }, Some(on)) if *totp_id == on.id => paired_on(on, factor),
        (Second::Off(Factor::Totp(_)) | Second::On { factor: OnFactor::Totp { .. }, .. }, _) => {
            return Err(ChangedMeanwhile);
        },
        (Second::Off(Factor::Nothing) | Second::On { factor: OnFactor::Nothing, .. }, on) => {
            if on.is_some() { Pairing::Missing } else { Pairing::NotAsked }
        },
        (
            Second::Off(Factor::RecoveryCode(tag))
            | Second::On { factor: OnFactor::RecoveryCode(tag), .. },
            on,
        ) => Pairing::RecoveryCode { totp_id: on.map(|on| on.id), tag },
    };
    Ok(Paired(pairing))
}

fn now_step(now: database::TransactionAt) -> totp::Step {
    let seconds = now.get().unix_timestamp();
    totp::Step::at(seconds).unwrap_or_else(|| unreachable!("{seconds}: a time after the epoch"))
}

pub(crate) async fn check_second_factor(
    connection: &mut database::WriteConnection<'_>,
    paired: &Paired<'_>,
) -> Result<database::queries::admin_user_auth_attempts::SecondFactor, database::Error> {
    let wrong = database::queries::admin_user_auth_attempts::SecondFactor::Wrong;
    let checked = match &paired.0 {
        Pairing::NotAsked => database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
        Pairing::Missing => database::queries::admin_user_auth_attempts::SecondFactor::Missing,
        Pairing::CodeOfNoTotp => wrong(database::queries::admin_user_auth_attempts::Given::Totp),
        Pairing::Code { totp, code, secret } => {
            let now = now_step(connection.now());
            match secret.and_then(|secret| secret.matched(code, now)) {
                Some(step) if step > totp.last_step => {
                    database::queries::admin_user_auth_attempts::SecondFactor::Matched(
                        database::queries::admin_user_totps::Spend::Step(totp.id, step),
                    )
                },
                Some(_) | None => wrong(database::queries::admin_user_auth_attempts::Given::Totp),
            }
        },
        Pairing::RecoveryCode { totp_id, tag } => {
            let found =
                database::queries::admin_user_totps::find_recovery_code(connection, *totp_id, tag)
                    .await?;
            match (found, totp_id) {
                (Some(slot), Some(totp_id)) => {
                    database::queries::admin_user_auth_attempts::SecondFactor::Matched(
                        database::queries::admin_user_totps::Spend::RecoveryCode(*totp_id, slot),
                    )
                },
                (None, _) => {
                    wrong(database::queries::admin_user_auth_attempts::Given::RecoveryCode)
                },
                (Some(_), None) => unreachable!("a recovery code of no TOTP is found"),
            }
        },
    };
    Ok(checked)
}

pub(crate) async fn spend(
    connection: &mut database::WriteConnection<'_>,
    passed: database::queries::admin_user_auth_attempts::Passed,
    attempt: database::types::AdminAuthAttemptId,
) -> Result<(), database::Error> {
    match passed {
        database::queries::admin_user_auth_attempts::Passed::NotAsked => Ok(()),
        database::queries::admin_user_auth_attempts::Passed::Matched(
            database::queries::admin_user_totps::Spend::Step(totp, step),
        ) => database::queries::admin_user_totps::advance(connection, totp, step).await,
        database::queries::admin_user_auth_attempts::Passed::Matched(
            database::queries::admin_user_totps::Spend::RecoveryCode(totp, slot),
        ) => {
            database::queries::admin_user_totps::use_recovery_code(connection, totp, slot, attempt)
                .await
        },
    }
}

pub struct Enrolled {
    pub uri: zeroize::Zeroizing<String>,
}

#[must_use]
pub enum EnrolOutcome {
    Enrolled(Enrolled),
    NoSession,
    MustChangePassword,
    TotpOn,
}

enum Enrolling {
    Made(database::types::SealedBytea<seal::Sensitive>),
    Refused(crate::features::admin_sessions::FreshRefused),
    TotpOn,
}

pub async fn enrol(
    database: &database::Database,
    cipher: &(impl seal::Seal + seal::Open),
    token: &crate::features::admin_sessions::Token,
) -> Result<EnrolOutcome, crate::features::admin_sessions::Error> {
    let secret =
        totp::Secret::generate().map_err(crate::features::admin_sessions::Error::Generate)?;
    let sealed: seal::Ciphertext<database::queries::admin_user_totps::SecretClass> =
        cipher.seal(secret.expose()).map_err(crate::features::admin_sessions::Error::Seal)?;
    let digest = token.digest();
    let made = database.write(async move |connection| {
        let admin =
            match crate::features::admin_sessions::fresh_session(connection, &digest).await? {
                std::ops::ControlFlow::Continue(admin) => admin,
                std::ops::ControlFlow::Break(refused) => return Ok(Enrolling::Refused(refused)),
            };
        let on = database::queries::admin_user_totps::find_on(connection, Some(admin.id())).await?;
        if on.is_some() {
            return Ok(Enrolling::TotpOn);
        }
        database::queries::admin_user_totps::enrol(connection, admin.id(), &sealed).await?;
        let email = database::queries::admin_users::email(connection, admin.id()).await?;
        Ok(Enrolling::Made(email))
    });
    let email = match made.await? {
        Enrolling::Made(email) => email,
        Enrolling::Refused(crate::features::admin_sessions::FreshRefused::NoSession) => {
            return Ok(EnrolOutcome::NoSession);
        },
        Enrolling::Refused(crate::features::admin_sessions::FreshRefused::MustChangePassword) => {
            return Ok(EnrolOutcome::MustChangePassword);
        },
        Enrolling::TotpOn => return Ok(EnrolOutcome::TotpOn),
    };
    let email: zeroize::Zeroizing<String> = zeroize::Zeroizing::new(
        cipher.open(&email).map_err(crate::features::admin_sessions::Error::Open)?,
    );
    Ok(EnrolOutcome::Enrolled(Enrolled { uri: secret.uri(ISSUER, &email) }))
}

pub struct Confirmed {
    pub recovery_codes:
        Box<[zeroize::Zeroizing<String>; database::queries::admin_user_totps::RECOVERY_CODES]>,
}

#[must_use]
pub enum ConfirmOutcome {
    Confirmed(Confirmed),
    Unconfirmed(Unconfirmed),
}

pub enum Unconfirmed {
    NoSession,
    MustChangePassword,
    NoEnrolment,
    Expired,
    Refused,
    LockedOut,
    ChangedMeanwhile,
}

const fn confirm_refused(refused: crate::features::admin_sessions::FreshRefused) -> Unconfirmed {
    match refused {
        crate::features::admin_sessions::FreshRefused::NoSession => Unconfirmed::NoSession,
        crate::features::admin_sessions::FreshRefused::MustChangePassword => {
            Unconfirmed::MustChangePassword
        },
    }
}

struct ConfirmFound {
    hash: database::queries::admin_user_passwords::StoredHash,
    may_sign_in: bool,
    enrolment: database::queries::admin_user_totps::Enrolment,
}

async fn pending(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::ActiveAdmin,
) -> Result<
    std::ops::ControlFlow<Unconfirmed, database::queries::admin_user_totps::Enrolment>,
    database::Error,
> {
    let Some(enrolment) =
        database::queries::admin_user_totps::pending_enrolment(connection, admin.id()).await?
    else {
        return Ok(std::ops::ControlFlow::Break(Unconfirmed::NoEnrolment));
    };
    if enrolment.expired(connection.now()) {
        let expired = database::queries::admin_user_totps::EnrolmentEnd::Expired;
        database::queries::admin_user_totps::end_enrolment(connection, enrolment.id, expired)
            .await?;
        return Ok(std::ops::ControlFlow::Break(Unconfirmed::Expired));
    }
    Ok(std::ops::ControlFlow::Continue(enrolment))
}

pub async fn confirm(
    database: &database::Database,
    hasher: &password::Hasher,
    cipher: &impl seal::Open,
    indexes: &blind_index::Indexes,
    token: &crate::features::admin_sessions::Token,
    password: password::Password,
    code: totp::Code,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<ConfirmOutcome, crate::features::admin_sessions::Error> {
    let slot = hasher.slot().map_err(crate::features::admin_sessions::Error::Busy)?;
    let digest = token.digest();
    let read = database.write(async move |connection| {
        let admin =
            match crate::features::admin_sessions::fresh_session(connection, &digest).await? {
                std::ops::ControlFlow::Continue(admin) => admin,
                std::ops::ControlFlow::Break(refused) => {
                    return Ok(std::ops::ControlFlow::Break(confirm_refused(refused)));
                },
            };
        let enrolment = match pending(connection, &admin).await? {
            std::ops::ControlFlow::Continue(enrolment) => enrolment,
            std::ops::ControlFlow::Break(unconfirmed) => {
                return Ok(std::ops::ControlFlow::Break(unconfirmed));
            },
        };
        let may_sign_in = crate::features::admin_sessions::may_sign_in(connection, &admin).await?;
        let hash = admin.into_password().hash;
        Ok(std::ops::ControlFlow::Continue(ConfirmFound { hash, may_sign_in, enrolment }))
    });
    let found = match read.await? {
        std::ops::ControlFlow::Continue(found) => found,
        std::ops::ControlFlow::Break(unconfirmed) => {
            return Ok(ConfirmOutcome::Unconfirmed(unconfirmed));
        },
    };
    if !found.may_sign_in {
        return Ok(ConfirmOutcome::Unconfirmed(Unconfirmed::LockedOut));
    }
    let (found, verified) =
        crate::features::admin_sessions::verify(slot, password, found, |found| &found.hash).await?;
    let password = database::queries::admin_user_auth_attempts::PasswordCheck::from(&verified);
    let secret = match password {
        database::queries::admin_user_auth_attempts::PasswordCheck::Matches => {
            EnrolmentSecret::Opened(
                open(cipher, &found.enrolment.secret)
                    .map_err(crate::features::admin_sessions::Error::Open)?,
            )
        },
        database::queries::admin_user_auth_attempts::PasswordCheck::Wrong => {
            EnrolmentSecret::PasswordWrong
        },
    };
    let codes = totp::RecoveryCode::generate_all()
        .map_err(crate::features::admin_sessions::Error::Generate)?;
    let tags = codes.each_ref().map(|code| {
        database::queries::admin_user_totps::RecoveryCodeBlindIndex::generate(
            indexes,
            code.expose(),
        )
    });
    let digest = token.digest();
    let confirmed = database.write(async move |connection| {
        let confirming = Confirming { found: &found, secret: &secret, code: &code, tags: &tags };
        record_confirmation(connection, &digest, confirming, client_address).await
    });
    if let std::ops::ControlFlow::Break(unconfirmed) = confirmed.await? {
        return Ok(ConfirmOutcome::Unconfirmed(unconfirmed));
    }
    let recovery_codes = Box::new(codes.each_ref().map(totp::RecoveryCode::to_text));
    Ok(ConfirmOutcome::Confirmed(Confirmed { recovery_codes }))
}

enum EnrolmentSecret {
    PasswordWrong,
    Opened(totp::Secret),
}

struct Confirming<'confirming> {
    found: &'confirming ConfirmFound,
    secret: &'confirming EnrolmentSecret,
    code: &'confirming totp::Code,
    tags: &'confirming [database::queries::admin_user_totps::RecoveryCodeBlindIndex;
                     database::queries::admin_user_totps::RECOVERY_CODES],
}

async fn record_confirmation(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    confirming: Confirming<'_>,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<std::ops::ControlFlow<Unconfirmed>, database::Error> {
    let Confirming { found, secret, code, tags } = confirming;
    let admin = match crate::features::admin_sessions::fresh_session(connection, digest).await? {
        std::ops::ControlFlow::Continue(admin) => admin,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(std::ops::ControlFlow::Break(confirm_refused(refused)));
        },
    };
    if admin.password().hash != found.hash {
        return Ok(std::ops::ControlFlow::Break(Unconfirmed::ChangedMeanwhile));
    }
    let enrolment = match pending(connection, &admin).await? {
        std::ops::ControlFlow::Continue(enrolment) if enrolment.id == found.enrolment.id => {
            enrolment
        },
        std::ops::ControlFlow::Continue(_) => {
            return Ok(std::ops::ControlFlow::Break(Unconfirmed::ChangedMeanwhile));
        },
        std::ops::ControlFlow::Break(unconfirmed) => {
            return Ok(std::ops::ControlFlow::Break(unconfirmed));
        },
    };
    let (password, matched) = match secret {
        EnrolmentSecret::Opened(secret) => (
            database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
            secret.matched(code, now_step(connection.now())),
        ),
        EnrolmentSecret::PasswordWrong => {
            (database::queries::admin_user_auth_attempts::PasswordCheck::Wrong, None)
        },
    };
    let gate = crate::features::admin_sessions::gate(connection, &admin).await?;
    let attempt =
        database::queries::admin_user_auth_attempts::Attempt::confirm_totp(gate, password, matched);
    database::queries::admin_user_auth_attempts::record(
        connection,
        admin.id(),
        attempt,
        client_address,
    )
    .await?;
    match attempt.outcome() {
        database::queries::admin_user_auth_attempts::Confirmation::Succeeded(step) => {
            database::queries::admin_user_totps::confirm(
                connection,
                admin.id(),
                &enrolment,
                step,
                tags,
            )
            .await?;
            Ok(std::ops::ControlFlow::Continue(()))
        },
        database::queries::admin_user_auth_attempts::Confirmation::LockedOut => {
            Ok(std::ops::ControlFlow::Break(Unconfirmed::LockedOut))
        },
        database::queries::admin_user_auth_attempts::Confirmation::WrongPassword
        | database::queries::admin_user_auth_attempts::Confirmation::WrongCode => {
            Ok(std::ops::ControlFlow::Break(Unconfirmed::Refused))
        },
    }
}

#[must_use]
pub enum RemoveOutcome {
    Removed,
    TotpOff,
    Refused(crate::features::admin_step_up::Refused),
}

struct TotpOff;

const fn totp_on(
    totp: Option<&database::queries::admin_user_totps::Totp>,
) -> Result<database::types::AdminTotpId, TotpOff> {
    match totp {
        Some(totp) => Ok(totp.id),
        None => Err(TotpOff),
    }
}

pub async fn remove(
    database: &database::Database,
    keys: &crate::features::admin_step_up::Keys<'_, impl seal::Open>,
    token: &crate::features::admin_sessions::Token,
    proof: crate::features::admin_step_up::Proof,
) -> Result<RemoveOutcome, crate::features::admin_sessions::Error> {
    let read = crate::features::admin_step_up::read(database, keys, token, proof, totp_on);
    let (fresh, totp_id) = match read.await? {
        std::ops::ControlFlow::Continue(read) => read,
        std::ops::ControlFlow::Break(crate::features::admin_step_up::Stopped::Refused(refused)) => {
            return Ok(RemoveOutcome::Refused(refused));
        },
        std::ops::ControlFlow::Break(crate::features::admin_step_up::Stopped::Unmet(TotpOff)) => {
            return Ok(RemoveOutcome::TotpOff);
        },
    };
    let digest = token.digest();
    let removed = database.write(async move |connection| {
        let fresh_admin =
            match crate::features::admin_step_up::fresh_admin(connection, &digest, &fresh).await? {
                std::ops::ControlFlow::Continue(fresh_admin) => fresh_admin,
                std::ops::ControlFlow::Break(refused) => {
                    return Ok(RemoveOutcome::Refused(refused));
                },
            };
        let step_up = database::queries::admin_user_auth_attempts::StepUp::RemoveTotp;
        let judged = crate::features::admin_step_up::judge(connection, &fresh_admin, step_up);
        let judged = judged.await?;
        let passed = match judged {
            std::ops::ControlFlow::Continue(passed) => passed,
            std::ops::ControlFlow::Break(refused) => return Ok(RemoveOutcome::Refused(refused)),
        };
        crate::features::admin_step_up::record_passed(connection, passed).await?;
        database::queries::admin_user_totps::remove(connection, totp_id).await?;
        Ok(RemoveOutcome::Removed)
    });
    Ok(removed.await?)
}

pub const EXPIRE_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const EXPIRE_ENROLMENTS: crate::cron::Cron = crate::cron::Cron::new(
    "expire-totp-enrolments",
    std::time::Duration::from_mins(1),
    std::time::Duration::from_secs(30),
    |context, _stop| {
        Box::pin(async move {
            let expired = expire_enrolments(&context.database).await?;
            tracing::info!(expired, "ended the TOTP enrolments past their life");
            Ok(crate::cron::JobEnd::Finished)
        })
    },
);

pub async fn expire_enrolments(database: &database::Database) -> Result<usize, database::Error> {
    database
        .write(async |connection| {
            database::queries::admin_user_totps::expire_enrolments(connection, EXPIRE_ROWS_MAX)
                .await
        })
        .await
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn now_step(setup: &crate::features::admin_sessions::tests::Setup) -> totp::Step {
        totp::Step::at(setup.clock.lock().unwrap().unix_timestamp()).unwrap()
    }

    fn code(
        setup: &crate::features::admin_sessions::tests::Setup,
        secret: &totp::Secret,
    ) -> crate::features::admin_totp::Offered {
        crate::features::admin_totp::Offered::Totp(totp::testing::code(secret, now_step(setup)))
    }

    fn code_at(secret: &totp::Secret, step: u64) -> crate::features::admin_totp::Offered {
        let code = totp::testing::code(secret, totp::Step::new(step));
        crate::features::admin_totp::Offered::Totp(code)
    }

    fn recovery(text: &str) -> crate::features::admin_totp::Offered {
        let code = totp::RecoveryCode::from_text(text).unwrap();
        crate::features::admin_totp::Offered::RecoveryCode(code)
    }

    const NOTHING: fn() -> crate::features::admin_totp::Offered =
        || crate::features::admin_totp::Offered::Nothing;

    pub(crate) async fn full(
        setup: &crate::features::admin_sessions::tests::Setup,
    ) -> crate::features::admin_sessions::Token {
        let token = setup.signed_in(setup.password.expose()).await.token;
        setup.pass(std::time::Duration::from_secs(1));
        let changed = setup
            .change_with(
                &token,
                setup.password.expose(),
                NOTHING(),
                crate::features::admin_sessions::tests::NEW,
            )
            .await;
        assert!(matches!(changed, crate::features::admin_sessions::ChangePasswordOutcome::Changed));
        token
    }

    async fn enrol(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
    ) -> crate::features::admin_totp::EnrolOutcome {
        let cipher = seal::testing::cipher();
        crate::features::admin_totp::enrol(&setup.database, &cipher, token).await.unwrap()
    }

    async fn enrolled(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
    ) -> (String, totp::Secret) {
        let crate::features::admin_totp::EnrolOutcome::Enrolled(enrolled) =
            enrol(setup, token).await
        else {
            panic!("not enrolled");
        };
        let secret = totp::testing::secret_of_uri(&enrolled.uri);
        (enrolled.uri.as_str().to_owned(), secret)
    }

    async fn confirm(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        password: &str,
        code: totp::Code,
    ) -> crate::features::admin_totp::ConfirmOutcome {
        crate::features::admin_totp::confirm(
            &setup.database,
            &setup.hasher,
            &seal::testing::cipher(),
            &blind_index::testing::indexes(),
            token,
            password::Password::try_from(password.to_owned()).unwrap(),
            code,
            crate::features::admin_sessions::tests::client_address(),
        )
        .await
        .unwrap()
    }

    async fn remove(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        password: &str,
        offered: crate::features::admin_totp::Offered,
    ) -> crate::features::admin_totp::RemoveOutcome {
        let credentials = crate::features::admin_step_up::Credentials {
            password: password::Password::try_from(password.to_owned()).unwrap(),
            offered,
            client_address: crate::features::admin_sessions::tests::client_address(),
        };
        let proof = crate::features::admin_step_up::Proof::Password(credentials);
        removed_by(setup, token, proof).await
    }

    async fn removed_by(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        proof: crate::features::admin_step_up::Proof,
    ) -> crate::features::admin_totp::RemoveOutcome {
        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let relying_party = crate::features::admin_step_up::tests::relying_party();
        let keys = crate::features::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        crate::features::admin_totp::remove(&setup.database, &keys, token, proof).await.unwrap()
    }

    pub(crate) async fn turned_on(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
    ) -> (totp::Secret, Vec<String>) {
        let (_, secret) = enrolled(setup, token).await;
        let code = totp::testing::code(&secret, now_step(setup));
        let crate::features::admin_totp::ConfirmOutcome::Confirmed(confirmed) =
            confirm(setup, token, crate::features::admin_sessions::tests::NEW, code).await
        else {
            panic!("not confirmed");
        };
        setup.pass(std::time::Duration::from_secs(30));
        let codes = confirmed.recovery_codes.iter().map(|code| code.as_str().to_owned()).collect();
        (secret, codes)
    }

    async fn signs_in(
        setup: &crate::features::admin_sessions::tests::Setup,
        offered: crate::features::admin_totp::Offered,
    ) -> bool {
        let signed_in = setup
            .sign_in_with(
                crate::features::admin_sessions::tests::EMAIL,
                crate::features::admin_sessions::tests::NEW,
                offered,
            )
            .await
            .unwrap();
        matches!(signed_in, crate::features::admin_sessions::SignInOutcome::SignedIn(_))
    }

    pub(crate) async fn attempts(
        setup: &crate::features::admin_sessions::tests::Setup,
    ) -> Vec<String> {
        let select = "SELECT concat_ws(' ', kind, method, outcome) FROM admin_user_auth_attempts
                      ORDER BY id";
        let rows = setup.client.query(select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    async fn last_attempt(setup: &crate::features::admin_sessions::tests::Setup) -> String {
        attempts(setup).await.pop().unwrap()
    }

    #[tokio::test]
    async fn an_admin_without_totp_signs_in_with_a_password_alone_and_one_with_totp_on_with_a_code()
    {
        let setup = crate::features::admin_sessions::tests::setup().await;
        full(&setup).await;
        assert!(signs_in(&setup, NOTHING()).await);
        let token = setup.signed_in(crate::features::admin_sessions::tests::NEW).await.token;
        let (secret, _) = turned_on(&setup, &token).await;

        assert!(!signs_in(&setup, NOTHING()).await);

        assert_eq!(last_attempt(&setup).await, "sign_in password missing_second_factor");
        let far = now_step(&setup).get() - 2;
        assert!(!signs_in(&setup, code_at(&secret, far)).await);
        assert_eq!(last_attempt(&setup).await, "sign_in password_and_totp wrong_second_factor");
        assert!(signs_in(&setup, code(&setup, &secret)).await);
        assert_eq!(last_attempt(&setup).await, "sign_in password_and_totp succeeded");
    }

    #[tokio::test]
    async fn a_code_is_taken_one_step_either_side_and_works_once() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let (secret, _) = turned_on(&setup, &full(&setup).await).await;
        let now = now_step(&setup).get();

        assert!(signs_in(&setup, code_at(&secret, now + 1)).await);

        assert!(!signs_in(&setup, code_at(&secret, now + 1)).await);
        assert!(!signs_in(&setup, code_at(&secret, now)).await);
        setup.pass(std::time::Duration::from_secs(60));
        assert!(!signs_in(&setup, code_at(&secret, now + 1)).await);
        assert!(signs_in(&setup, code_at(&secret, now + 2)).await);
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let email = crate::features::admins::Email::try_from(
            crate::features::admin_sessions::tests::EMAIL.to_owned(),
        )
        .unwrap();
        let again = crate::features::admin_sessions::sign_in(
            &setup.database,
            &setup.hasher,
            &cipher,
            &indexes,
            &email,
            password::Password::try_from(crate::features::admin_sessions::tests::NEW.to_owned())
                .unwrap(),
            code_at(&secret, now + 2),
            crate::features::admin_sessions::tests::client_address(),
        );
        assert!(matches!(
            again.await.unwrap(),
            crate::features::admin_sessions::SignInOutcome::Refused
        ));
        let last_step = "SELECT last_step::int8 FROM admin_user_totps";
        let stored: i64 = setup.client.query_one(last_step, &[]).await.unwrap().get(0);
        assert_eq!(u64::try_from(stored).unwrap(), now + 2);
    }

    #[tokio::test]
    async fn a_recovery_code_signs_in_once_in_either_case_with_or_without_its_dashes() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let (_, codes) = turned_on(&setup, &full(&setup).await).await;

        assert!(signs_in(&setup, recovery(&codes[0])).await);

        assert!(!signs_in(&setup, recovery(&codes[0])).await);
        assert_eq!(
            last_attempt(&setup).await,
            "sign_in password_and_recovery_code wrong_second_factor"
        );
        assert!(signs_in(&setup, recovery(&codes[1].to_lowercase().replace('-', ""))).await);
        let used =
            "SELECT count(*) FROM admin_user_recovery_codes WHERE used_by_attempt_id IS NOT NULL";
        let used: i64 = setup.client.query_one(used, &[]).await.unwrap().get(0);
        assert_eq!(used, 2);
    }

    async fn race(
        setup: &crate::features::admin_sessions::tests::Setup,
        offered: fn(&totp::Secret, &[String], u64) -> crate::features::admin_totp::Offered,
    ) -> [bool; 2] {
        let (secret, codes) = turned_on(setup, &full(setup).await).await;
        let step = now_step(setup).get();
        let pods = [
            crate::features::admin_permissions::tests::pod(setup),
            crate::features::admin_permissions::tests::pod(setup),
        ];
        let barrier = tokio::sync::Barrier::new(2);
        let on = async |pod: &database::Database| {
            let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
            let email = crate::features::admins::Email::try_from(
                crate::features::admin_sessions::tests::EMAIL.to_owned(),
            )
            .unwrap();
            let new = crate::features::admin_sessions::tests::NEW.to_owned();
            let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
            barrier.wait().await;
            let signed_in = crate::features::admin_sessions::sign_in(
                pod,
                &hasher,
                &cipher,
                &indexes,
                &email,
                password::Password::try_from(new).unwrap(),
                offered(&secret, &codes, step),
                crate::features::admin_sessions::tests::client_address(),
            );
            matches!(
                signed_in.await.unwrap(),
                crate::features::admin_sessions::SignInOutcome::SignedIn(_)
            )
        };
        let (one, two) = tokio::join!(on(&pods[0]), on(&pods[1]));
        [one, two]
    }

    #[tokio::test]
    async fn two_sign_ins_with_one_code_at_once_on_two_pods_spend_its_step_once() {
        let setup = crate::features::admin_sessions::tests::setup().await;

        let [one, two] = race(&setup, |secret, _, step| code_at(secret, step + 1)).await;

        assert_ne!(one, two, "one of the two signs in");
        let spent = "SELECT count(*) FROM admin_user_auth_attempts
                     WHERE kind = 'sign_in' AND method = 'password_and_totp'
                       AND outcome = 'succeeded'";
        let spent: i64 = setup.client.query_one(spent, &[]).await.unwrap().get(0);
        assert_eq!(spent, 1);
        assert_eq!(last_attempt(&setup).await, "sign_in password_and_totp wrong_second_factor");
        assert_eq!(setup.sessions().await.last().map(String::as_str), Some("open"));
    }

    #[tokio::test]
    async fn two_sign_ins_with_one_recovery_code_at_once_on_two_pods_use_it_once() {
        let setup = crate::features::admin_sessions::tests::setup().await;

        let [one, two] = race(&setup, |_, codes, _| recovery(&codes[0])).await;

        assert_ne!(one, two, "one of the two signs in");
        let used =
            "SELECT count(*) FROM admin_user_recovery_codes WHERE used_by_attempt_id IS NOT NULL";
        let used: i64 = setup.client.query_one(used, &[]).await.unwrap().get(0);
        assert_eq!(used, 1);
        assert_eq!(
            last_attempt(&setup).await,
            "sign_in password_and_recovery_code wrong_second_factor"
        );
    }

    #[tokio::test]
    async fn ten_recovery_codes_are_shown_once_and_stored_as_tags_alone() {
        let setup = crate::features::admin_sessions::tests::setup().await;

        let (_, codes) = turned_on(&setup, &full(&setup).await).await;

        assert_eq!(codes.len(), 10);
        let distinct: std::collections::BTreeSet<&String> = codes.iter().collect();
        assert_eq!(distinct.len(), 10);
        let rows = setup
            .client
            .query("SELECT code_blind_index::bytea FROM admin_user_recovery_codes", &[]);
        let stored: Vec<Vec<u8>> = rows.await.unwrap().iter().map(|row| row.get(0)).collect();
        for text in &codes {
            let code = totp::RecoveryCode::from_text(text).unwrap();
            let tag = blind_index::AdminRecoveryCodeBlindIndex::generate(
                &blind_index::testing::indexes(),
                code.expose(),
            );
            assert!(stored.contains(&blind_index::Tag::as_bytes(&tag).to_vec()));
            assert!(!stored.iter().any(|stored| {
                stored.windows(code.expose().len()).any(|window| window == code.expose())
            }));
        }
    }

    #[tokio::test]
    async fn a_code_or_a_recovery_code_where_totp_is_off_is_refused_as_a_wrong_second_factor() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        full(&setup).await;
        let secret = totp::Secret::generate().unwrap();

        assert!(!signs_in(&setup, code(&setup, &secret)).await);
        assert!(!signs_in(&setup, recovery("MZXW-6YTB-MZXW-6YTB")).await);
        let unknown = setup
            .sign_in_with(
                "other@example.com",
                crate::features::admin_sessions::tests::NEW,
                recovery("MZXW-6YTB-MZXW-6YTB"),
            )
            .await
            .unwrap();

        assert!(matches!(unknown, crate::features::admin_sessions::SignInOutcome::Refused));
        let attempts = attempts(&setup).await;
        assert_eq!(
            attempts[attempts.len() - 3..],
            [
                "sign_in password_and_totp wrong_second_factor",
                "sign_in password_and_recovery_code wrong_second_factor",
                "sign_in password_and_recovery_code no_admin",
            ]
        );
    }

    #[tokio::test]
    async fn an_enrolment_names_the_admin_s_email_and_a_new_one_replaces_the_pending_one() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;

        let (uri, first) = enrolled(&setup, &token).await;

        assert!(uri.starts_with("otpauth://totp/scaffold:admin@example.com?secret="), "{uri}");
        assert!(uri.ends_with("&issuer=scaffold&algorithm=SHA1&digits=6&period=30"), "{uri}");
        let (_, second) = enrolled(&setup, &token).await;
        assert_ne!(first.expose(), second.expose());
        let refused = confirm(
            &setup,
            &token,
            crate::features::admin_sessions::tests::NEW,
            totp::testing::code(&first, now_step(&setup)),
        );
        assert!(matches!(
            refused.await,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::Refused
            )
        ));
        assert_eq!(
            last_attempt(&setup).await,
            "confirm_totp password_and_totp wrong_second_factor"
        );
        let confirmed = confirm(
            &setup,
            &token,
            crate::features::admin_sessions::tests::NEW,
            totp::testing::code(&second, now_step(&setup)),
        );
        assert!(matches!(
            confirmed.await,
            crate::features::admin_totp::ConfirmOutcome::Confirmed(_)
        ));
        let ends = "SELECT coalesce(ended_by::text, 'pending') FROM admin_user_totp_enrolments
                    ORDER BY id";
        let rows = setup.client.query(ends, &[]).await.unwrap();
        let ends: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
        assert_eq!(ends, ["replaced", "confirmed"]);
    }

    #[tokio::test]
    async fn a_new_enrolment_is_refused_while_totp_is_on() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (secret, _) = turned_on(&setup, &token).await;

        let refused = enrol(&setup, &token).await;

        assert!(matches!(refused, crate::features::admin_totp::EnrolOutcome::TotpOn));
        let code = totp::testing::code(&secret, now_step(&setup));
        let refused =
            confirm(&setup, &token, crate::features::admin_sessions::tests::NEW, code).await;
        assert!(matches!(
            refused,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::NoEnrolment
            )
        ));
    }

    #[tokio::test]
    async fn a_pending_enrolment_past_10_minutes_is_refused_at_confirm_and_its_secret_cleared() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (_, secret) = enrolled(&setup, &token).await;
        setup.pass(database::queries::admin_user_totps::ENROLMENT_LIFE);
        let attempts_before = attempts(&setup).await.len();

        let refused = confirm(
            &setup,
            &token,
            crate::features::admin_sessions::tests::NEW,
            totp::testing::code(&secret, now_step(&setup)),
        );

        assert!(matches!(
            refused.await,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::Expired
            )
        ));
        let row = "SELECT concat_ws(' ', ended_by, secret IS NULL) FROM admin_user_totp_enrolments";
        let row: String = setup.client.query_one(row, &[]).await.unwrap().get(0);
        assert_eq!(row, "expired t");
        assert_eq!(attempts(&setup).await.len(), attempts_before);
        let (_, secret) = enrolled(&setup, &token).await;
        setup.pass(
            database::queries::admin_user_totps::ENROLMENT_LIFE
                .checked_sub(std::time::Duration::from_micros(1))
                .unwrap(),
        );
        let code = totp::testing::code(&secret, now_step(&setup));
        assert!(matches!(
            confirm(&setup, &token, crate::features::admin_sessions::tests::NEW, code).await,
            crate::features::admin_totp::ConfirmOutcome::Confirmed(_)
        ));
    }

    #[tokio::test]
    async fn the_cron_ends_the_enrolments_past_their_life() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (_, secret) = enrolled(&setup, &token).await;
        assert_eq!(
            crate::features::admin_totp::expire_enrolments(&setup.database).await.unwrap(),
            0
        );
        setup.pass(database::queries::admin_user_totps::ENROLMENT_LIFE);

        let expired = crate::features::admin_totp::expire_enrolments(&setup.database).await;

        assert_eq!(expired.unwrap(), 1);
        let code = totp::testing::code(&secret, now_step(&setup));
        let refused =
            confirm(&setup, &token, crate::features::admin_sessions::tests::NEW, code).await;
        assert!(matches!(
            refused,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::NoEnrolment
            )
        ));
    }

    #[tokio::test]
    async fn each_change_of_a_factor_is_a_fresh_sign_in_counted_towards_the_lockout() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (_, secret) = enrolled(&setup, &token).await;
        let code = || totp::testing::code(&secret, now_step(&setup));
        for _ in 0..2 {
            let refused = confirm(&setup, &token, "not the password", code()).await;
            assert!(matches!(
                refused,
                crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                    crate::features::admin_totp::Unconfirmed::Refused
                )
            ));
        }
        let wrong = totp::testing::code(&secret, totp::Step::new(now_step(&setup).get() - 2));
        let refused =
            confirm(&setup, &token, crate::features::admin_sessions::tests::NEW, wrong).await;
        assert!(matches!(
            refused,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::Refused
            )
        ));
        for _ in 0..2 {
            let outcome = setup
                .sign_in_with(
                    crate::features::admin_sessions::tests::EMAIL,
                    "not the password",
                    NOTHING(),
                )
                .await
                .unwrap();
            assert!(matches!(outcome, crate::features::admin_sessions::SignInOutcome::Refused));
        }

        let locked =
            confirm(&setup, &token, crate::features::admin_sessions::tests::NEW, code()).await;

        assert!(matches!(
            locked,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::LockedOut
            )
        ));
        let attempts = attempts(&setup).await;
        assert_eq!(
            attempts[attempts.len() - 5..],
            [
                "confirm_totp password_and_totp wrong_password",
                "confirm_totp password_and_totp wrong_password",
                "confirm_totp password_and_totp wrong_second_factor",
                "sign_in password wrong_password",
                "sign_in password wrong_password",
            ]
        );
    }

    #[tokio::test]
    async fn removing_totp_takes_the_password_and_a_second_factor_and_leaves_the_password_alone() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (secret, _) = turned_on(&setup, &token).await;

        let missing =
            remove(&setup, &token, crate::features::admin_sessions::tests::NEW, NOTHING()).await;
        let wrong = remove(&setup, &token, "not the password", code(&setup, &secret)).await;
        let removed = remove(
            &setup,
            &token,
            crate::features::admin_sessions::tests::NEW,
            code(&setup, &secret),
        )
        .await;

        assert!(matches!(
            missing,
            crate::features::admin_totp::RemoveOutcome::Refused(
                crate::features::admin_step_up::Refused::WrongCredentials
            )
        ));
        assert!(matches!(
            wrong,
            crate::features::admin_totp::RemoveOutcome::Refused(
                crate::features::admin_step_up::Refused::WrongCredentials
            )
        ));
        assert!(matches!(removed, crate::features::admin_totp::RemoveOutcome::Removed));
        let attempts = attempts(&setup).await;
        assert_eq!(
            attempts[attempts.len() - 3..],
            [
                "remove_totp password missing_second_factor",
                "remove_totp password_and_totp wrong_password",
                "remove_totp password_and_totp succeeded",
            ]
        );
        assert!(signs_in(&setup, NOTHING()).await);
        let token = setup.signed_in(crate::features::admin_sessions::tests::NEW).await.token;
        let off =
            remove(&setup, &token, crate::features::admin_sessions::tests::NEW, NOTHING()).await;
        assert!(matches!(off, crate::features::admin_totp::RemoveOutcome::TotpOff));
        let (_, codes) = turned_on(&setup, &token).await;
        let removed = remove(
            &setup,
            &token,
            crate::features::admin_sessions::tests::NEW,
            recovery(&codes[3]),
        )
        .await;
        assert!(matches!(removed, crate::features::admin_totp::RemoveOutcome::Removed));
        let row = "SELECT count(*) FILTER (WHERE secret IS NULL)::int8 FROM admin_user_totps";
        let cleared: i64 = setup.client.query_one(row, &[]).await.unwrap().get(0);
        assert_eq!(cleared, 2);
    }

    #[tokio::test]
    async fn a_passkey_steps_up_to_remove_totp_and_one_where_totp_is_off_is_refused_as_off() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let passkeys = crate::features::admin_passkeys::tests::first_passkey;
        let mut laptop = passkeys(&setup, &token, "Laptop").await;
        turned_on(&setup, &token).await;

        let proof = crate::features::admin_passkeys::tests::by_passkey(&setup, &token, &mut laptop);
        let removed = removed_by(&setup, &token, proof.await).await;

        assert!(matches!(removed, crate::features::admin_totp::RemoveOutcome::Removed));
        assert_eq!(last_attempt(&setup).await, "remove_totp passkey succeeded");
        let proof = crate::features::admin_passkeys::tests::by_passkey(&setup, &token, &mut laptop);
        let off = removed_by(&setup, &token, proof.await).await;
        assert!(matches!(off, crate::features::admin_totp::RemoveOutcome::TotpOff));
        assert_eq!(last_attempt(&setup).await, "remove_totp passkey succeeded");
    }

    #[tokio::test]
    async fn a_password_change_with_totp_on_needs_a_second_factor() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (secret, codes) = turned_on(&setup, &token).await;
        let other = "another new password, long enough";

        let missing = setup
            .change_with(&token, crate::features::admin_sessions::tests::NEW, NOTHING(), other)
            .await;
        let wrong = setup
            .change_with(
                &token,
                crate::features::admin_sessions::tests::NEW,
                recovery("MZXW-6YTB-MZXW-6YTB"),
                other,
            )
            .await;
        setup.pass(std::time::Duration::from_secs(1));
        let changed = setup
            .change_with(
                &token,
                crate::features::admin_sessions::tests::NEW,
                code(&setup, &secret),
                other,
            )
            .await;

        for refused in [missing, wrong] {
            assert!(matches!(
                refused,
                crate::features::admin_sessions::ChangePasswordOutcome::WrongPassword
            ));
        }
        assert!(matches!(changed, crate::features::admin_sessions::ChangePasswordOutcome::Changed));
        setup.pass(std::time::Duration::from_secs(1));
        let back = setup
            .change_with(
                &token,
                other,
                recovery(&codes[0]),
                crate::features::admin_sessions::tests::NEW,
            )
            .await;
        assert!(matches!(back, crate::features::admin_sessions::ChangePasswordOutcome::Changed));
        let attempts = attempts(&setup).await;
        assert_eq!(
            attempts[attempts.len() - 4..],
            [
                "change_password password missing_second_factor",
                "change_password password_and_recovery_code wrong_second_factor",
                "change_password password_and_totp succeeded",
                "change_password password_and_recovery_code succeeded",
            ]
        );
    }

    #[tokio::test]
    async fn a_session_of_an_issued_password_or_none_changes_no_factor() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let issued = setup.signed_in(setup.password.expose()).await.token;
        let none = crate::features::admin_sessions::Token::from_text(&"A".repeat(43)).unwrap();
        let code = || totp::Code::from_text("123456").unwrap();

        assert!(matches!(
            enrol(&setup, &issued).await,
            crate::features::admin_totp::EnrolOutcome::MustChangePassword
        ));
        assert!(matches!(
            confirm(&setup, &issued, setup.password.expose(), code()).await,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::MustChangePassword
            )
        ));
        assert!(matches!(
            remove(&setup, &issued, setup.password.expose(), NOTHING()).await,
            crate::features::admin_totp::RemoveOutcome::Refused(
                crate::features::admin_step_up::Refused::MustChangePassword
            )
        ));
        assert!(matches!(
            enrol(&setup, &none).await,
            crate::features::admin_totp::EnrolOutcome::NoSession
        ));
        assert!(matches!(
            confirm(&setup, &none, crate::features::admin_sessions::tests::NEW, code()).await,
            crate::features::admin_totp::ConfirmOutcome::Unconfirmed(
                crate::features::admin_totp::Unconfirmed::NoSession
            )
        ));
        assert!(matches!(
            remove(&setup, &none, crate::features::admin_sessions::tests::NEW, NOTHING()).await,
            crate::features::admin_totp::RemoveOutcome::Refused(
                crate::features::admin_step_up::Refused::NoSession
            )
        ));
        let enrolments = "SELECT count(*) FROM admin_user_totp_enrolments";
        let count: i64 = setup.client.query_one(enrolments, &[]).await.unwrap().get(0);
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn a_confirmation_read_before_its_enrolment_was_replaced_changes_nothing() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (_, first) = enrolled(&setup, &token).await;
        let hash = setup.stored_hash().await;
        let tag = database::queries::admin_users::EmailBlindIndex::generate(
            &blind_index::testing::indexes(),
            crate::features::admin_sessions::tests::EMAIL,
        );
        let read = setup.database.read(async |connection| {
            let admin = database::queries::admin_users::find_by_email_blind_index(connection, &tag);
            let admin = admin.await?.unwrap();
            database::queries::admin_user_totps::pending_enrolment(connection, admin.id).await
        });
        let enrolment = read.await.unwrap().unwrap();
        let found =
            crate::features::admin_totp::ConfirmFound { hash, may_sign_in: true, enrolment };
        enrolled(&setup, &token).await;
        let before = attempts(&setup).await;
        let code = totp::testing::code(&first, now_step(&setup));
        let tags = std::array::from_fn(|index| {
            let index = u8::try_from(index).unwrap();
            blind_index::AdminRecoveryCodeBlindIndex::generate(
                &blind_index::testing::indexes(),
                &[index; 10],
            )
        });
        let digest = token.digest();
        let secret = crate::features::admin_totp::EnrolmentSecret::Opened(first);

        let recorded = setup.database.write(async |connection| {
            let confirming = crate::features::admin_totp::Confirming {
                found: &found,
                secret: &secret,
                code: &code,
                tags: &tags,
            };
            crate::features::admin_totp::record_confirmation(
                connection,
                &digest,
                confirming,
                crate::features::admin_sessions::tests::client_address(),
            )
            .await
        });

        assert!(matches!(
            recorded.await.unwrap(),
            std::ops::ControlFlow::Break(
                crate::features::admin_totp::Unconfirmed::ChangedMeanwhile
            )
        ));
        assert_eq!(attempts(&setup).await, before);
        let totps = "SELECT count(*) FROM admin_user_totps";
        assert_eq!(setup.client.query_one(totps, &[]).await.unwrap().get::<_, i64>(0), 0);
    }

    async fn totp_on(
        setup: &crate::features::admin_sessions::tests::Setup,
    ) -> database::queries::admin_user_totps::Totp {
        let tag = database::queries::admin_users::EmailBlindIndex::generate(
            &blind_index::testing::indexes(),
            crate::features::admin_sessions::tests::EMAIL,
        );
        let read = setup.database.read(async |connection| {
            let admin = database::queries::admin_users::find_by_email_blind_index(connection, &tag);
            let admin = admin.await?.unwrap();
            database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await
        });
        read.await.unwrap().unwrap()
    }

    type Pair = for<'second> fn(
        &'second crate::features::admin_totp::Second,
        Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<
        crate::features::admin_totp::Paired<'second>,
        crate::features::admin_totp::ChangedMeanwhile,
    >;

    async fn checked(
        setup: &crate::features::admin_sessions::tests::Setup,
        second: &crate::features::admin_totp::Second,
        on: Option<database::queries::admin_user_totps::Totp>,
        pair: Pair,
    ) -> Result<
        database::queries::admin_user_auth_attempts::SecondFactor,
        crate::features::admin_totp::ChangedMeanwhile,
    > {
        let paired = pair(second, on);
        let checked = setup.database.write(async |connection| match &paired {
            Ok(paired) => {
                crate::features::admin_totp::check_second_factor(connection, paired).await.map(Ok)
            },
            Err(changed) => Ok(Err(*changed)),
        });
        checked.await.unwrap()
    }

    #[tokio::test]
    async fn a_code_is_checked_against_the_totp_read_and_a_wrong_password_opens_no_secret() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = full(&setup).await;
        let (first, _) = turned_on(&setup, &token).await;
        let read = totp_on(&setup).await;
        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let factor =
            || crate::features::admin_totp::Factor::blind_indexed(code(&setup, &first), &indexes);
        let key = |text: &str| text.parse::<seal::Key>().unwrap();
        let other = seal::Cipher::new(seal::Keys {
            sensitive: key("U1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1M="),
            regular: key("UlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlI="),
            totp: key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
            admin_log: key("TExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTEw="),
        })
        .unwrap();
        let right = database::queries::admin_user_auth_attempts::PasswordCheck::Matches;
        let wrong_password = database::queries::admin_user_auth_attempts::PasswordCheck::Wrong;
        let open_for = crate::features::admin_totp::open_for;
        let opened = open_for(&cipher, Some(&read), factor(), right).unwrap();
        let unopened = open_for(&other, Some(&read), factor(), wrong_password).unwrap();
        assert!(open_for(&other, Some(&read), factor(), right).is_err());
        let as_now: Pair = crate::features::admin_totp::pair_as_now;
        let unchanged: Pair = crate::features::admin_totp::pair_unchanged;

        let matched = checked(&setup, &opened, Some(totp_on(&setup).await), as_now).await;

        let step = database::queries::admin_user_totps::Spend::Step(read.id, now_step(&setup));
        assert_eq!(
            matched,
            Ok(database::queries::admin_user_auth_attempts::SecondFactor::Matched(step))
        );
        assert!(matches!(
            unopened,
            crate::features::admin_totp::Second::On {
                factor: crate::features::admin_totp::OnFactor::Totp { secret: None, .. },
                ..
            }
        ));
        let wrong = checked(&setup, &unopened, Some(totp_on(&setup).await), as_now).await;
        let wrong_code = database::queries::admin_user_auth_attempts::SecondFactor::Wrong(
            database::queries::admin_user_auth_attempts::Given::Totp,
        );
        assert_eq!(wrong, Ok(wrong_code));
        let meanwhile = Err(crate::features::admin_totp::ChangedMeanwhile);
        let off = crate::features::admin_totp::Second::Off(factor());
        assert_eq!(checked(&setup, &off, Some(totp_on(&setup).await), as_now).await, meanwhile);
        assert_eq!(checked(&setup, &opened, None, as_now).await, meanwhile);
        assert_eq!(checked(&setup, &off, None, as_now).await, Ok(wrong_code));
        let nothing = || crate::features::admin_totp::Factor::Nothing;
        let nothing_on = open_for(&cipher, Some(&read), nothing(), right).unwrap();
        let nothing_off = crate::features::admin_totp::Second::Off(nothing());
        let removed = remove(
            &setup,
            &token,
            crate::features::admin_sessions::tests::NEW,
            code(&setup, &first),
        );
        assert!(matches!(removed.await, crate::features::admin_totp::RemoveOutcome::Removed));
        let not_asked = Ok(database::queries::admin_user_auth_attempts::SecondFactor::NotAsked);
        assert_eq!(checked(&setup, &nothing_off, None, unchanged).await, not_asked);
        assert_eq!(checked(&setup, &nothing_on, None, unchanged).await, meanwhile);
        assert_eq!(checked(&setup, &nothing_on, None, as_now).await, not_asked);
        turned_on(&setup, &token).await;
        let again = totp_on(&setup).await;
        assert_ne!(again.id, read.id);
        let missing = Ok(database::queries::admin_user_auth_attempts::SecondFactor::Missing);
        for (read_as, pair, expected) in [
            (&nothing_on, unchanged, meanwhile),
            (&nothing_on, as_now, missing),
            (&nothing_off, unchanged, meanwhile),
            (&nothing_off, as_now, missing),
            (&opened, unchanged, meanwhile),
            (&opened, as_now, meanwhile),
        ] {
            assert_eq!(checked(&setup, read_as, Some(totp_on(&setup).await), pair).await, expected);
        }
        let on_again = open_for(&cipher, Some(&again), nothing(), right).unwrap();
        let missing_again = checked(&setup, &on_again, Some(totp_on(&setup).await), unchanged);
        assert_eq!(missing_again.await, missing);
    }
}
