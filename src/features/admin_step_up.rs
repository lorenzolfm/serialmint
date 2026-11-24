pub struct Credentials {
    pub password: password::Password,
    pub offered: crate::features::admin_totp::Offered,
    pub client_address: database::queries::admin_user_auth_attempts::ClientAddress,
}

pub struct PasskeyProof {
    pub asserted: crate::features::admin_passkeys::Asserted,
    pub client_address: database::queries::admin_user_auth_attempts::ClientAddress,
}

pub enum Proof {
    Password(Credentials),
    Passkey(PasskeyProof),
}

pub struct Keys<'keys, Cipher> {
    pub hasher: &'keys password::Hasher,
    pub cipher: &'keys Cipher,
    pub indexes: &'keys blind_index::Indexes,
    pub relying_party: &'keys webauthn::RelyingParty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NoSession,
    MustChangePassword,
    LockedOut,
    WrongCredentials,
    WrongPasskey,
    NoChallenge,
    ChallengeExpired,
    ChangedMeanwhile,
}

pub(crate) enum Stopped<Unmet> {
    Refused(Refused),
    Unmet(Unmet),
}

pub(crate) type Required<Met, Unmet> =
    fn(Option<&database::queries::admin_user_totps::Totp>) -> Result<Met, Unmet>;

struct Found {
    admin_id: database::types::AdminUserId,
    hash: String,
    totp: Option<database::queries::admin_user_totps::Totp>,
}

pub(crate) struct Fresh {
    admin_id: database::types::AdminUserId,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
    by: By,
}

enum By {
    Password {
        hash: String,
        second: crate::features::admin_totp::Second,
        password: database::queries::admin_user_auth_attempts::PasswordCheck,
    },
    Passkey {
        totp_id: Option<database::types::AdminTotpId>,
        asserted: crate::features::admin_passkeys::Asserted,
        relying_party: webauthn::RelyingParty,
    },
}

const fn refused_by(refused: crate::features::admin_sessions::FreshRefused) -> Refused {
    match refused {
        crate::features::admin_sessions::FreshRefused::NoSession => Refused::NoSession,
        crate::features::admin_sessions::FreshRefused::MustChangePassword => {
            Refused::MustChangePassword
        },
    }
}

pub(crate) async fn read<Met: Send + 'static, Unmet: Send + 'static>(
    database: &database::Database,
    keys: &Keys<'_, impl seal::Open>,
    token: &crate::features::admin_sessions::Token,
    proof: Proof,
    required: Required<Met, Unmet>,
) -> Result<
    std::ops::ControlFlow<Stopped<Unmet>, (Fresh, Met)>,
    crate::features::admin_sessions::Error,
> {
    match proof {
        Proof::Password(credentials) => {
            read_password(database, keys, token, credentials, required).await
        },
        Proof::Passkey(proof) => {
            let relying_party = keys.relying_party.clone();
            read_passkey(database, token, proof, relying_party, required).await
        },
    }
}

async fn read_password<Met: Send + 'static, Unmet: Send + 'static>(
    database: &database::Database,
    keys: &Keys<'_, impl seal::Open>,
    token: &crate::features::admin_sessions::Token,
    credentials: Credentials,
    required: Required<Met, Unmet>,
) -> Result<
    std::ops::ControlFlow<Stopped<Unmet>, (Fresh, Met)>,
    crate::features::admin_sessions::Error,
> {
    let Credentials { password, offered, client_address } = credentials;
    let slot = keys.hasher.slot().map_err(crate::features::admin_sessions::Error::Busy)?;
    let factor = crate::features::admin_totp::Factor::blind_indexed(offered, keys.indexes);
    let digest = token.digest();
    let found = database.write(async move |connection| {
        let admin =
            match crate::features::admin_sessions::fresh_session(connection, &digest).await? {
                std::ops::ControlFlow::Continue(admin) => admin,
                std::ops::ControlFlow::Break(refused) => {
                    return Ok(std::ops::ControlFlow::Break(Stopped::Refused(refused_by(refused))));
                },
            };
        let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
        let met = match required(totp.as_ref()) {
            Ok(met) => met,
            Err(unmet) => return Ok(std::ops::ControlFlow::Break(Stopped::Unmet(unmet))),
        };
        let gate = crate::features::admin_sessions::gate(connection, &admin).await?;
        if gate == database::queries::admin_user_auth_attempts::ActiveGate::LockedOut {
            return Ok(std::ops::ControlFlow::Break(Stopped::Refused(Refused::LockedOut)));
        }
        let hash = admin.password.hash.as_str().to_owned();
        Ok(std::ops::ControlFlow::Continue((Found { admin_id: admin.id, hash, totp }, met)))
    });
    let (found, met) = match found.await? {
        std::ops::ControlFlow::Continue(found) => found,
        std::ops::ControlFlow::Break(stopped) => return Ok(std::ops::ControlFlow::Break(stopped)),
    };
    let (found, verified) =
        crate::features::admin_sessions::verify(slot, password, found, |found| &found.hash).await?;
    let password = database::queries::admin_user_auth_attempts::PasswordCheck::from(&verified);
    let Found { admin_id, hash, totp } = found;
    let second =
        crate::features::admin_totp::open_for(keys.cipher, totp.as_ref(), factor, password)
            .map_err(crate::features::admin_sessions::Error::Open)?;
    let by = By::Password { hash, second, password };
    Ok(std::ops::ControlFlow::Continue((Fresh { admin_id, client_address, by }, met)))
}

async fn read_passkey<Met: Send + 'static, Unmet: Send + 'static>(
    database: &database::Database,
    token: &crate::features::admin_sessions::Token,
    proof: PasskeyProof,
    relying_party: webauthn::RelyingParty,
    required: Required<Met, Unmet>,
) -> Result<
    std::ops::ControlFlow<Stopped<Unmet>, (Fresh, Met)>,
    crate::features::admin_sessions::Error,
> {
    let PasskeyProof { asserted, client_address } = proof;
    let digest = token.digest();
    let found = database.write(async move |connection| {
        let admin =
            match crate::features::admin_sessions::fresh_session(connection, &digest).await? {
                std::ops::ControlFlow::Continue(admin) => admin,
                std::ops::ControlFlow::Break(refused) => {
                    return Ok(std::ops::ControlFlow::Break(Stopped::Refused(refused_by(refused))));
                },
            };
        let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
        let met = match required(totp.as_ref()) {
            Ok(met) => met,
            Err(unmet) => return Ok(std::ops::ControlFlow::Break(Stopped::Unmet(unmet))),
        };
        Ok(std::ops::ControlFlow::Continue(((admin.id, totp.map(|totp| totp.id)), met)))
    });
    let ((admin_id, totp_id), met) = match found.await? {
        std::ops::ControlFlow::Continue(found) => found,
        std::ops::ControlFlow::Break(stopped) => return Ok(std::ops::ControlFlow::Break(stopped)),
    };
    let by = By::Passkey { totp_id, asserted, relying_party };
    Ok(std::ops::ControlFlow::Continue((Fresh { admin_id, client_address, by }, met)))
}

pub(crate) struct Rechecked<'fresh> {
    admin: database::queries::admin_users::ActiveAdmin,
    by: RecheckedBy<'fresh>,
    fresh: &'fresh Fresh,
}

enum RecheckedBy<'fresh> {
    Password {
        second: crate::features::admin_totp::Paired<'fresh>,
        password: database::queries::admin_user_auth_attempts::PasswordCheck,
    },
    Passkey {
        asserted: &'fresh crate::features::admin_passkeys::Asserted,
        relying_party: &'fresh webauthn::RelyingParty,
    },
}

impl Rechecked<'_> {
    pub(crate) const fn admin(&self) -> &database::queries::admin_users::ActiveAdmin {
        &self.admin
    }
}

pub(crate) async fn fresh_admin<'fresh>(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &'fresh Fresh,
) -> Result<std::ops::ControlFlow<Refused, Rechecked<'fresh>>, database::Error> {
    let admin = match crate::features::admin_sessions::fresh_session(connection, digest).await? {
        std::ops::ControlFlow::Continue(admin) => admin,
        std::ops::ControlFlow::Break(refused) => {
            return Ok(std::ops::ControlFlow::Break(refused_by(refused)));
        },
    };
    assert_eq!(admin.id, fresh.admin_id, "a session's token stays its admin's");
    let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
    let by = match &fresh.by {
        By::Password { hash, second, password } => {
            if admin.password.hash.as_str() != hash {
                return Ok(std::ops::ControlFlow::Break(Refused::ChangedMeanwhile));
            }
            let Ok(second) = crate::features::admin_totp::pair_unchanged(second, totp) else {
                return Ok(std::ops::ControlFlow::Break(Refused::ChangedMeanwhile));
            };
            RecheckedBy::Password { second, password: *password }
        },
        By::Passkey { totp_id, asserted, relying_party } => {
            if totp.map(|totp| totp.id) != *totp_id {
                return Ok(std::ops::ControlFlow::Break(Refused::ChangedMeanwhile));
            }
            RecheckedBy::Passkey { asserted, relying_party }
        },
    };
    Ok(std::ops::ControlFlow::Continue(Rechecked { admin, by, fresh }))
}

pub(crate) struct Passed {
    admin_id: database::types::AdminUserId,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
    by: PassedBy,
}

enum PassedBy {
    Password(
        database::queries::admin_user_auth_attempts::Attempt<
            database::queries::admin_user_auth_attempts::Passed,
        >,
    ),
    Passkey {
        step_up: database::queries::admin_user_auth_attempts::StepUp,
        used: crate::features::admin_passkeys::Used,
        challenge: webauthn::Challenge,
    },
}

pub(crate) async fn judge(
    connection: &mut database::WriteConnection<'_>,
    rechecked: &Rechecked<'_>,
    step_up: database::queries::admin_user_auth_attempts::StepUp,
) -> Result<std::ops::ControlFlow<Refused, Passed>, database::Error> {
    let Rechecked { admin, by, fresh } = rechecked;
    match by {
        RecheckedBy::Password { second, password } => {
            judge_password(connection, admin, fresh, second, *password, step_up).await
        },
        RecheckedBy::Passkey { asserted, relying_party } => {
            judge_passkey(connection, admin, fresh, asserted, relying_party, step_up).await
        },
    }
}

async fn judge_password(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::ActiveAdmin,
    fresh: &Fresh,
    second: &crate::features::admin_totp::Paired<'_>,
    password: database::queries::admin_user_auth_attempts::PasswordCheck,
    step_up: database::queries::admin_user_auth_attempts::StepUp,
) -> Result<std::ops::ControlFlow<Refused, Passed>, database::Error> {
    let second = crate::features::admin_totp::check_second_factor(connection, second).await?;
    let passkeys =
        crate::features::admin_passkeys::passkeys_of_found(connection, Some(admin.id)).await?;
    let gate = crate::features::admin_sessions::gate(connection, admin).await?;
    let attempt = database::queries::admin_user_auth_attempts::Attempt::step_up(
        step_up,
        gate,
        password,
        second.asked_with(passkeys),
    );
    let failed = match attempt.judged() {
        Ok(attempt) => {
            let (admin_id, client_address) = (admin.id, fresh.client_address);
            return Ok(std::ops::ControlFlow::Continue(Passed {
                admin_id,
                client_address,
                by: PassedBy::Password(attempt),
            }));
        },
        Err(failed) => failed,
    };
    database::queries::admin_user_auth_attempts::record(
        connection,
        admin.id,
        failed,
        fresh.client_address,
    )
    .await?;
    Ok(std::ops::ControlFlow::Break(match failed.outcome() {
        database::queries::admin_user_auth_attempts::FreshFailed::LockedOut => Refused::LockedOut,
        database::queries::admin_user_auth_attempts::FreshFailed::WrongPassword
        | database::queries::admin_user_auth_attempts::FreshFailed::WrongSecondFactor
        | database::queries::admin_user_auth_attempts::FreshFailed::MissingSecondFactor => {
            Refused::WrongCredentials
        },
    }))
}

async fn judge_passkey(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::ActiveAdmin,
    fresh: &Fresh,
    asserted: &crate::features::admin_passkeys::Asserted,
    relying_party: &webauthn::RelyingParty,
    step_up: database::queries::admin_user_auth_attempts::StepUp,
) -> Result<std::ops::ControlFlow<Refused, Passed>, database::Error> {
    let stepping_up = database::queries::admin_passkey_challenges::Ceremony::StepUp;
    let taken = database::queries::admin_passkey_challenges::take(
        connection,
        admin.id,
        stepping_up,
        &asserted.challenge,
    );
    match taken.await? {
        database::queries::admin_passkey_challenges::Taken::Live => {},
        database::queries::admin_passkey_challenges::Taken::Expired => {
            return Ok(std::ops::ControlFlow::Break(Refused::ChallengeExpired));
        },
        database::queries::admin_passkey_challenges::Taken::Missing => {
            return Ok(std::ops::ControlFlow::Break(Refused::NoChallenge));
        },
    }
    let owner = crate::features::admin_passkeys::Owner::from_admin(admin);
    let checked =
        crate::features::admin_passkeys::check(connection, relying_party, owner, asserted).await?;
    let (admin_id, client_address) = (admin.id, fresh.client_address);
    let used = match checked {
        crate::features::admin_passkeys::Checked::Matches(used) => used,
        crate::features::admin_passkeys::Checked::Wrong(wrong) => {
            let recording = crate::features::admin_passkeys::Recording {
                admin_user_id: admin_id,
                used_for: database::queries::admin_user_auth_attempts::PasskeyUse::StepUp(step_up),
                challenge: &asserted.challenge,
                client_address,
            };
            crate::features::admin_passkeys::record_wrong(connection, &recording, wrong).await?;
            return Ok(std::ops::ControlFlow::Break(Refused::WrongPasskey));
        },
    };
    let challenge = asserted.challenge.clone();
    let by = PassedBy::Passkey { step_up, used, challenge };
    Ok(std::ops::ControlFlow::Continue(Passed { admin_id, client_address, by }))
}

pub(crate) async fn record_passed(
    connection: &mut database::WriteConnection<'_>,
    passed: Passed,
) -> Result<database::types::AdminAuthAttemptId, database::Error> {
    let Passed { admin_id, client_address, by } = passed;
    match by {
        PassedBy::Password(attempt) => {
            let attempt_id = database::queries::admin_user_auth_attempts::record(
                connection,
                admin_id,
                attempt,
                client_address,
            )
            .await?;
            crate::features::admin_totp::spend(connection, attempt.outcome(), attempt_id).await?;
            Ok(attempt_id)
        },
        PassedBy::Passkey { step_up, used, challenge } => {
            let recording = crate::features::admin_passkeys::Recording {
                admin_user_id: admin_id,
                used_for: database::queries::admin_user_auth_attempts::PasskeyUse::StepUp(step_up),
                challenge: &challenge,
                client_address,
            };
            crate::features::admin_passkeys::record_matched(connection, &recording, used).await
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) async fn fresh_of_password(
        database: &database::Database,
        token: &crate::features::admin_sessions::Token,
    ) -> crate::features::admin_step_up::Fresh {
        fresh_with(database, token, crate::features::admin_totp::Offered::Nothing).await
    }

    pub(crate) async fn fresh_with(
        database: &database::Database,
        token: &crate::features::admin_sessions::Token,
        offered: crate::features::admin_totp::Offered,
    ) -> crate::features::admin_step_up::Fresh {
        let digest = token.digest();
        let read = database.write(async move |connection| {
            let (_, admin) =
                crate::features::admin_sessions::authenticated(connection, &digest).await?.unwrap();
            let totp =
                database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
            Ok((admin, totp))
        });
        let (admin, totp) = read.await.unwrap();
        let factor = crate::features::admin_totp::Factor::blind_indexed(
            offered,
            &blind_index::testing::indexes(),
        );
        let password = database::queries::admin_user_auth_attempts::PasswordCheck::Matches;
        let second = crate::features::admin_totp::open_for(
            &seal::testing::cipher(),
            totp.as_ref(),
            factor,
            password,
        )
        .unwrap();
        crate::features::admin_step_up::Fresh {
            admin_id: admin.id,
            client_address: crate::features::admin_sessions::tests::client_address(),
            by: crate::features::admin_step_up::By::Password {
                hash: admin.password.hash.as_str().to_owned(),
                second,
                password,
            },
        }
    }

    pub(crate) fn relying_party() -> webauthn::RelyingParty {
        webauthn::RelyingParty::new("example.com", "https://admin.example.com").unwrap()
    }
}
