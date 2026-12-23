pub struct Credentials {
    pub password: password::Password,
    pub offered: crate::admin_totp::Offered,
    pub client_address: database::queries::admin_user_auth_attempts::ClientAddress,
}

pub struct PasskeyProof {
    pub asserted: crate::admin_passkeys::Asserted,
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

#[derive(Clone, Copy)]
pub(crate) enum TotpStopped {
    Refused(Refused),
    TotpOff,
}

struct Found<Totp> {
    admin_id: database::types::AdminUserId,
    hash: database::queries::admin_user_passwords::StoredHash,
    totp: Totp,
}

pub(crate) struct Fresh<Second = crate::admin_totp::Second> {
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
    by: By<Second>,
}

pub(crate) type FreshWithTotp = Fresh<crate::admin_totp::OnSecond>;

enum By<Second> {
    Password {
        admin_id: database::types::AdminUserId,
        hash: database::queries::admin_user_passwords::StoredHash,
        second: Second,
    },
    Passkey {
        asserted: crate::admin_passkeys::Asserted,
        relying_party: webauthn::RelyingParty,
    },
}

enum PasskeyTotp<Extra, Stopped> {
    NotRequired(Extra),
    Required { extract: fn(database::queries::admin_user_totps::Totp) -> Extra, when_off: Stopped },
}

trait SecondFactor: Sized {
    type FoundTotp: Send + 'static;
    type Stopped;
    type Extra;

    fn password(&self) -> database::queries::admin_user_auth_attempts::PasswordCheck;

    fn refused(refused: Refused) -> Self::Stopped;

    fn select_totp(
        totp: Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<Self::FoundTotp, Self::Stopped>;

    fn open(
        cipher: &impl seal::Open,
        totp: &Self::FoundTotp,
        factor: crate::admin_totp::Factor,
        password: database::queries::admin_user_auth_attempts::PasswordCheck,
    ) -> Result<Self, seal::OpenError>;

    fn pair(
        &self,
        totp: Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<(crate::admin_totp::Paired<'_>, Self::Extra), crate::admin_totp::ChangedMeanwhile>;

    fn passkey_totp() -> PasskeyTotp<Self::Extra, Self::Stopped>;
}

impl SecondFactor for crate::admin_totp::Second {
    type FoundTotp = Option<database::queries::admin_user_totps::Totp>;
    type Stopped = Refused;
    type Extra = ();

    fn password(&self) -> database::queries::admin_user_auth_attempts::PasswordCheck {
        crate::admin_totp::Second::password(self)
    }

    fn refused(refused: Refused) -> Refused {
        refused
    }

    fn select_totp(
        totp: Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<Self::FoundTotp, Refused> {
        Ok(totp)
    }

    fn open(
        cipher: &impl seal::Open,
        totp: &Self::FoundTotp,
        factor: crate::admin_totp::Factor,
        password: database::queries::admin_user_auth_attempts::PasswordCheck,
    ) -> Result<Self, seal::OpenError> {
        crate::admin_totp::open_for(cipher, totp.as_ref(), factor, password)
    }

    fn pair(
        &self,
        totp: Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<(crate::admin_totp::Paired<'_>, ()), crate::admin_totp::ChangedMeanwhile> {
        crate::admin_totp::pair_unchanged(self, totp).map(|paired| (paired, ()))
    }

    fn passkey_totp() -> PasskeyTotp<(), Refused> {
        PasskeyTotp::NotRequired(())
    }
}

impl SecondFactor for crate::admin_totp::OnSecond {
    type FoundTotp = database::queries::admin_user_totps::Totp;
    type Stopped = TotpStopped;
    type Extra = database::types::AdminTotpId;

    fn password(&self) -> database::queries::admin_user_auth_attempts::PasswordCheck {
        crate::admin_totp::OnSecond::password(self)
    }

    fn refused(refused: Refused) -> TotpStopped {
        TotpStopped::Refused(refused)
    }

    fn select_totp(
        totp: Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<Self::FoundTotp, TotpStopped> {
        totp.ok_or(TotpStopped::TotpOff)
    }

    fn open(
        cipher: &impl seal::Open,
        totp: &Self::FoundTotp,
        factor: crate::admin_totp::Factor,
        password: database::queries::admin_user_auth_attempts::PasswordCheck,
    ) -> Result<Self, seal::OpenError> {
        crate::admin_totp::open_on(cipher, totp, factor, password)
    }

    fn pair(
        &self,
        totp: Option<database::queries::admin_user_totps::Totp>,
    ) -> Result<
        (crate::admin_totp::Paired<'_>, database::types::AdminTotpId),
        crate::admin_totp::ChangedMeanwhile,
    > {
        let totp_id = totp.as_ref().map(|totp| totp.id);
        let paired = crate::admin_totp::pair_unchanged_on(self, totp)?;
        assert_eq!(totp_id, Some(self.totp_id()), "an unchanged TOTP keeps its id");
        Ok((paired, self.totp_id()))
    }

    fn passkey_totp() -> PasskeyTotp<database::types::AdminTotpId, TotpStopped> {
        PasskeyTotp::Required { extract: |totp| totp.id, when_off: TotpStopped::TotpOff }
    }
}

const fn refused_by(refused: crate::admin_sessions::FreshRefused) -> Refused {
    match refused {
        crate::admin_sessions::FreshRefused::NoSession => Refused::NoSession,
        crate::admin_sessions::FreshRefused::MustChangePassword => Refused::MustChangePassword,
    }
}

type SessionError = crate::admin_sessions::Error;

async fn find_for_password<Second: SecondFactor>(
    database: &database::Pool,
    digest: database::queries::admin_sessions::TokenDigest,
) -> Result<std::ops::ControlFlow<Second::Stopped, Found<Second::FoundTotp>>, database::Error> {
    database
        .write(async move |connection| {
            let admin = match crate::admin_sessions::fresh_session(connection, &digest).await? {
                std::ops::ControlFlow::Continue(admin) => admin,
                std::ops::ControlFlow::Break(stop) => {
                    return Ok(std::ops::ControlFlow::Break(Second::refused(refused_by(stop))));
                },
            };
            let totp =
                database::queries::admin_user_totps::find_on(connection, Some(admin.id())).await?;
            let totp = match Second::select_totp(totp) {
                Ok(totp) => totp,
                Err(stop) => return Ok(std::ops::ControlFlow::Break(stop)),
            };
            let gate = crate::admin_sessions::gate(connection, &admin).await?;
            if gate == database::queries::admin_user_auth_attempts::ActiveGate::LockedOut {
                return Ok(std::ops::ControlFlow::Break(Second::refused(Refused::LockedOut)));
            }
            Ok(std::ops::ControlFlow::Continue(Found {
                admin_id: admin.id(),
                hash: admin.into_password().hash,
                totp,
            }))
        })
        .await
}

async fn prove_with<Second: SecondFactor>(
    database: &database::Pool,
    keys: &Keys<'_, impl seal::Open>,
    token: &crate::admin_sessions::Token,
    proof: Proof,
) -> Result<std::ops::ControlFlow<Second::Stopped, Fresh<Second>>, SessionError> {
    match proof {
        Proof::Password(Credentials { password, offered, client_address }) => {
            let slot = keys.hasher.slot().map_err(crate::admin_sessions::Error::Busy)?;
            let factor = crate::admin_totp::Factor::blind_indexed(offered, keys.indexes);
            let found = find_for_password::<Second>(database, token.digest()).await?;
            let found = match found {
                std::ops::ControlFlow::Continue(found) => found,
                std::ops::ControlFlow::Break(stopped) => {
                    return Ok(std::ops::ControlFlow::Break(stopped));
                },
            };
            let (found, verified) =
                crate::admin_sessions::verify(slot, password, found, |found| &found.hash).await?;
            let password =
                database::queries::admin_user_auth_attempts::PasswordCheck::from(&verified);
            let Found { admin_id, hash, totp } = found;
            let second = Second::open(keys.cipher, &totp, factor, password)
                .map_err(crate::admin_sessions::Error::Open)?;
            assert_eq!(
                second.password(),
                password,
                "opening a second factor keeps the password check"
            );
            let by = By::Password { admin_id, hash, second };
            Ok(std::ops::ControlFlow::Continue(Fresh { client_address, by }))
        },
        Proof::Passkey(PasskeyProof { asserted, client_address }) => {
            let relying_party = keys.relying_party.clone();
            let by = By::Passkey { asserted, relying_party };
            Ok(std::ops::ControlFlow::Continue(Fresh { client_address, by }))
        },
    }
}

pub(crate) async fn prove(
    database: &database::Pool,
    keys: &Keys<'_, impl seal::Open>,
    token: &crate::admin_sessions::Token,
    proof: Proof,
) -> Result<std::ops::ControlFlow<Refused, Fresh>, SessionError> {
    prove_with(database, keys, token, proof).await
}

pub(crate) async fn prove_with_totp(
    database: &database::Pool,
    keys: &Keys<'_, impl seal::Open>,
    token: &crate::admin_sessions::Token,
    proof: Proof,
) -> Result<std::ops::ControlFlow<TotpStopped, FreshWithTotp>, SessionError> {
    prove_with(database, keys, token, proof).await
}

pub(crate) struct Rechecked<'fresh> {
    admin: database::queries::admin_users::ActiveAdmin,
    by: RecheckedBy<'fresh>,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
}

enum RecheckedBy<'fresh> {
    Password {
        second: crate::admin_totp::Paired<'fresh>,
    },
    Passkey {
        asserted: &'fresh crate::admin_passkeys::Asserted,
        relying_party: &'fresh webauthn::RelyingParty,
    },
}

impl Rechecked<'_> {
    pub(crate) const fn admin(&self) -> &database::queries::admin_users::ActiveAdmin {
        &self.admin
    }
}

async fn fresh_admin_with<'fresh, Second: SecondFactor>(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &'fresh Fresh<Second>,
) -> Result<
    std::ops::ControlFlow<Second::Stopped, (Rechecked<'fresh>, Second::Extra)>,
    database::Error,
> {
    let admin = match crate::admin_sessions::fresh_session(connection, digest).await? {
        std::ops::ControlFlow::Continue(admin) => admin,
        std::ops::ControlFlow::Break(stop) => {
            return Ok(std::ops::ControlFlow::Break(Second::refused(refused_by(stop))));
        },
    };
    recheck(connection, admin, fresh).await
}

async fn recheck<'fresh, Second: SecondFactor>(
    connection: &mut database::WriteConnection<'_>,
    admin: database::queries::admin_users::ActiveAdmin,
    fresh: &'fresh Fresh<Second>,
) -> Result<
    std::ops::ControlFlow<Second::Stopped, (Rechecked<'fresh>, Second::Extra)>,
    database::Error,
> {
    let (by, extra) = match &fresh.by {
        By::Password { admin_id, hash, second } => {
            assert_eq!(admin.id(), *admin_id, "a session's token stays its admin's");
            let meanwhile =
                std::ops::ControlFlow::Break(Second::refused(Refused::ChangedMeanwhile));
            if admin.password().hash != *hash {
                return Ok(meanwhile);
            }
            let totp =
                database::queries::admin_user_totps::find_on(connection, Some(admin.id())).await?;
            let Ok((paired, extra)) = second.pair(totp) else {
                return Ok(meanwhile);
            };
            assert_eq!(
                paired.password(),
                second.password(),
                "pairing a second factor keeps the password check"
            );
            (RecheckedBy::Password { second: paired }, extra)
        },
        By::Passkey { asserted, relying_party } => {
            let extra = match Second::passkey_totp() {
                PasskeyTotp::NotRequired(extra) => extra,
                PasskeyTotp::Required { extract, when_off } => {
                    let Some(totp) =
                        database::queries::admin_user_totps::find_on(connection, Some(admin.id()))
                            .await?
                    else {
                        return Ok(std::ops::ControlFlow::Break(when_off));
                    };
                    extract(totp)
                },
            };
            (RecheckedBy::Passkey { asserted, relying_party }, extra)
        },
    };
    Ok(std::ops::ControlFlow::Continue((
        Rechecked { admin, by, client_address: fresh.client_address },
        extra,
    )))
}

pub(crate) async fn fresh_admin<'fresh>(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &'fresh Fresh,
) -> Result<std::ops::ControlFlow<Refused, Rechecked<'fresh>>, database::Error> {
    let rechecked = fresh_admin_with(connection, digest, fresh).await?;
    Ok(rechecked.map_continue(|(rechecked, ())| rechecked))
}

pub(crate) async fn recheck_settled<'fresh>(
    connection: &mut database::WriteConnection<'_>,
    admin: database::queries::admin_users::ActiveAdmin,
    fresh: &'fresh Fresh,
) -> Result<std::ops::ControlFlow<Refused, Rechecked<'fresh>>, database::Error> {
    if crate::admin_sessions::password_must_change(admin.password()) {
        return Ok(std::ops::ControlFlow::Break(Refused::MustChangePassword));
    }
    let rechecked = recheck(connection, admin, fresh).await?;
    Ok(rechecked.map_continue(|(rechecked, ())| rechecked))
}

pub(crate) async fn fresh_admin_with_totp<'fresh>(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &'fresh FreshWithTotp,
) -> Result<
    std::ops::ControlFlow<TotpStopped, (Rechecked<'fresh>, database::types::AdminTotpId)>,
    database::Error,
> {
    fresh_admin_with(connection, digest, fresh).await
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
        used: crate::admin_passkeys::Used,
        challenge: webauthn::Challenge,
    },
}

pub(crate) struct PassedRotation {
    admin_id: database::types::AdminUserId,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
    by: PassedRotationBy,
}

enum PassedRotationBy {
    Password(database::queries::admin_user_auth_attempts::RotationPassed),
    Passkey { used: crate::admin_passkeys::Used, challenge: webauthn::Challenge },
}

enum JudgedBy<P> {
    Password(P),
    Passkey { used: crate::admin_passkeys::Used, challenge: webauthn::Challenge },
}

struct Judged<P> {
    admin_id: database::types::AdminUserId,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
    by: JudgedBy<P>,
}

async fn judge_with<P>(
    connection: &mut database::WriteConnection<'_>,
    rechecked: &Rechecked<'_>,
    step_up: database::queries::admin_user_auth_attempts::StepUp,
    judge_password: impl FnOnce(
        database::queries::admin_user_auth_attempts::ActiveGate,
        database::queries::admin_user_auth_attempts::PasswordCheck,
        database::queries::admin_user_auth_attempts::SecondFactor,
    ) -> Result<
        P,
        database::queries::admin_user_auth_attempts::Attempt<
            database::queries::admin_user_auth_attempts::FreshFailed,
        >,
    >,
) -> Result<std::ops::ControlFlow<Refused, Judged<P>>, database::Error> {
    let Rechecked { admin, by, client_address } = rechecked;
    let client_address = *client_address;
    match by {
        RecheckedBy::Password { second } => {
            let password = second.password();
            let second = crate::admin_totp::check_second_factor(connection, second).await?;
            let passkeys =
                crate::admin_passkeys::passkeys_of_found(connection, Some(admin.id())).await?;
            let gate = crate::admin_sessions::gate(connection, admin).await?;
            let failed = match judge_password(gate, password, second.asked_with(passkeys)) {
                Ok(passed) => {
                    return Ok(std::ops::ControlFlow::Continue(Judged {
                        admin_id: admin.id(),
                        client_address,
                        by: JudgedBy::Password(passed),
                    }));
                },
                Err(failed) => failed,
            };
            database::queries::admin_user_auth_attempts::record(
                connection,
                admin.id(),
                failed,
                client_address,
            )
            .await?;
            Ok(std::ops::ControlFlow::Break(match failed.outcome() {
                database::queries::admin_user_auth_attempts::FreshFailed::LockedOut => {
                    Refused::LockedOut
                },
                database::queries::admin_user_auth_attempts::FreshFailed::WrongPassword
                | database::queries::admin_user_auth_attempts::FreshFailed::WrongSecondFactor
                | database::queries::admin_user_auth_attempts::FreshFailed::MissingSecondFactor => {
                    Refused::WrongCredentials
                },
            }))
        },
        RecheckedBy::Passkey { asserted, relying_party } => {
            let stepping_up = database::queries::admin_passkey_challenges::Ceremony::StepUp;
            let taken = database::queries::admin_passkey_challenges::take(
                connection,
                admin.id(),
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
            let owner = crate::admin_passkeys::Owner::from_admin(admin);
            let checked =
                crate::admin_passkeys::check(connection, relying_party, owner, asserted).await?;
            let admin_id = admin.id();
            let used = match checked {
                crate::admin_passkeys::Checked::Matches(used) => used,
                crate::admin_passkeys::Checked::Wrong(wrong) => {
                    let recording = crate::admin_passkeys::Recording {
                        admin_user_id: admin_id,
                        used_for: database::queries::admin_user_auth_attempts::PasskeyUse::StepUp(
                            step_up,
                        ),
                        challenge: &asserted.challenge,
                        client_address,
                    };
                    crate::admin_passkeys::record_wrong(connection, &recording, wrong).await?;
                    return Ok(std::ops::ControlFlow::Break(Refused::WrongPasskey));
                },
            };
            let challenge = asserted.challenge.clone();
            Ok(std::ops::ControlFlow::Continue(Judged {
                admin_id,
                client_address,
                by: JudgedBy::Passkey { used, challenge },
            }))
        },
    }
}

pub(crate) async fn judge(
    connection: &mut database::WriteConnection<'_>,
    rechecked: &Rechecked<'_>,
    step_up: database::queries::admin_user_auth_attempts::StepUp,
) -> Result<std::ops::ControlFlow<Refused, Passed>, database::Error> {
    let judged = judge_with(connection, rechecked, step_up, |gate, password, second| {
        database::queries::admin_user_auth_attempts::Attempt::step_up(
            step_up, gate, password, second,
        )
        .judged()
    })
    .await?;
    Ok(judged.map_continue(|Judged { admin_id, client_address, by }| {
        let by = match by {
            JudgedBy::Password(attempt) => PassedBy::Password(attempt),
            JudgedBy::Passkey { used, challenge } => PassedBy::Passkey { step_up, used, challenge },
        };
        Passed { admin_id, client_address, by }
    }))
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
            crate::admin_totp::spend(connection, attempt.outcome(), attempt_id).await?;
            Ok(attempt_id)
        },
        PassedBy::Passkey { step_up, used, challenge } => {
            let recording = crate::admin_passkeys::Recording {
                admin_user_id: admin_id,
                used_for: database::queries::admin_user_auth_attempts::PasskeyUse::StepUp(step_up),
                challenge: &challenge,
                client_address,
            };
            crate::admin_passkeys::record_matched(connection, &recording, used).await
        },
    }
}

pub(crate) async fn judge_rotation(
    connection: &mut database::WriteConnection<'_>,
    rechecked: &Rechecked<'_>,
) -> Result<std::ops::ControlFlow<Refused, PassedRotation>, database::Error> {
    let step_up = database::queries::admin_user_auth_attempts::StepUp::RotateKeyset;
    let judged = judge_with(
        connection,
        rechecked,
        step_up,
        database::queries::admin_user_auth_attempts::Attempt::step_up_rotation,
    )
    .await?;
    Ok(judged.map_continue(|Judged { admin_id, client_address, by }| {
        let by = match by {
            JudgedBy::Password(passed) => PassedRotationBy::Password(passed),
            JudgedBy::Passkey { used, challenge } => PassedRotationBy::Passkey { used, challenge },
        };
        PassedRotation { admin_id, client_address, by }
    }))
}

pub(crate) async fn record_rotation(
    connection: &mut database::WriteConnection<'_>,
    passed: PassedRotation,
) -> Result<database::queries::admin_user_auth_attempts::RecordedRotation, database::Error> {
    let PassedRotation { admin_id, client_address, by } = passed;
    match by {
        PassedRotationBy::Password(passed) => {
            let recorded = database::queries::admin_user_auth_attempts::record_rotation(
                connection,
                admin_id,
                passed,
                client_address,
            )
            .await?;
            crate::admin_totp::spend(connection, passed.outcome(), recorded.attempt_id()).await?;
            Ok(recorded)
        },
        PassedRotationBy::Passkey { used, challenge } => {
            crate::admin_passkeys::record_rotation_matched(
                connection,
                admin_id,
                &challenge,
                client_address,
                used,
            )
            .await
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) async fn fresh_with(
        database: &database::Pool,
        token: &crate::admin_sessions::Token,
        offered: crate::admin_totp::Offered,
    ) -> crate::admin_step_up::Fresh {
        let digest = token.digest();
        let read = database.write(async move |connection| {
            let admin = crate::admin_sessions::authenticated(connection, &digest).await?.unwrap();
            let totp =
                database::queries::admin_user_totps::find_on(connection, Some(admin.id())).await?;
            Ok((admin, totp))
        });
        let (admin, totp) = read.await.unwrap();
        let factor =
            crate::admin_totp::Factor::blind_indexed(offered, &blind_index::testing::indexes());
        let password = database::queries::admin_user_auth_attempts::PasswordCheck::Matches;
        let second =
            crate::admin_totp::open_for(&seal::testing::cipher(), totp.as_ref(), factor, password)
                .unwrap();
        crate::admin_step_up::Fresh {
            client_address: crate::admin_sessions::tests::client_address(),
            by: crate::admin_step_up::By::Password {
                admin_id: admin.id(),
                hash: admin.into_password().hash,
                second,
            },
        }
    }

    pub(crate) fn by_password(password: &str) -> crate::admin_step_up::Proof {
        crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
            password: password::Password::try_from(password.to_owned()).unwrap(),
            offered: crate::admin_totp::Offered::Nothing,
            client_address: crate::admin_sessions::tests::client_address(),
        })
    }

    pub(crate) fn by_new_password() -> crate::admin_step_up::Proof {
        by_password(crate::admin_sessions::tests::NEW)
    }

    pub(crate) fn relying_party() -> webauthn::RelyingParty {
        webauthn::RelyingParty::new("example.com", "https://admin.example.com").unwrap()
    }
}
