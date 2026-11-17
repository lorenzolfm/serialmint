pub struct Credentials {
    pub password: password::Password,
    pub offered: crate::features::admin_totp::Offered,
    pub client_address: database::queries::admin_user_auth_attempts::ClientAddress,
}

pub struct Keys<'keys, Cipher> {
    pub hasher: &'keys password::Hasher,
    pub cipher: &'keys Cipher,
    pub indexes: &'keys blind_index::Indexes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NoSession,
    MustChangePassword,
    LockedOut,
    WrongCredentials,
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

enum FoundRead<Met, Unmet> {
    Found(Found, Met),
    Stopped(Stopped<Unmet>),
}

pub(crate) struct Fresh {
    admin_id: database::types::AdminUserId,
    hash: String,
    second: crate::features::admin_totp::Second,
    password: database::queries::admin_user_auth_attempts::PasswordCheck,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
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
    turns: &crate::features::admin_sessions::Turns,
    keys: &Keys<'_, impl seal::Open>,
    token: &crate::features::admin_sessions::Token,
    credentials: Credentials,
    required: Required<Met, Unmet>,
) -> Result<Result<(Fresh, Met), Stopped<Unmet>>, crate::features::admin_sessions::Error> {
    let Credentials { password, offered, client_address } = credentials;
    let slot = keys.hasher.slot().map_err(crate::features::admin_sessions::Error::Busy)?;
    let factor = crate::features::admin_totp::Factor::of(offered, keys.indexes);
    let digest = token.digest();
    let found = turns.write(database, async move |connection| {
        let admin = match crate::features::admin_sessions::fresh_session(connection, &digest)
            .await?
        {
            Ok(admin) => admin,
            Err(refused) => return Ok(FoundRead::Stopped(Stopped::Refused(refused_by(refused)))),
        };
        let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
        let met = match required(totp.as_ref()) {
            Ok(met) => met,
            Err(unmet) => return Ok(FoundRead::Stopped(Stopped::Unmet(unmet))),
        };
        let gate = crate::features::admin_sessions::gate(connection, &admin).await?;
        if gate == database::queries::admin_user_auth_attempts::ActiveGate::LockedOut {
            return Ok(FoundRead::Stopped(Stopped::Refused(Refused::LockedOut)));
        }
        let hash = admin.password.hash.as_str().to_owned();
        Ok(FoundRead::Found(Found { admin_id: admin.id, hash, totp }, met))
    });
    let (found, met) = match found.await? {
        FoundRead::Found(found, met) => (found, met),
        FoundRead::Stopped(stopped) => return Ok(Err(stopped)),
    };
    let (found, verified) =
        crate::features::admin_sessions::verify(slot, password, found, |found| &found.hash).await?;
    let password = database::queries::admin_user_auth_attempts::PasswordCheck::from(&verified);
    let Found { admin_id, hash, totp } = found;
    let second =
        crate::features::admin_totp::open_for(keys.cipher, totp.as_ref(), factor, password)
            .map_err(crate::features::admin_sessions::Error::Open)?;
    let fresh = Fresh { admin_id, hash, second, password, client_address };
    Ok(Ok((fresh, met)))
}

pub(crate) struct Rechecked<'fresh> {
    admin: database::queries::admin_users::ActiveAdmin,
    second: crate::features::admin_totp::Paired<'fresh>,
    fresh: &'fresh Fresh,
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
) -> Result<Result<Rechecked<'fresh>, Refused>, database::Error> {
    let admin = match crate::features::admin_sessions::fresh_session(connection, digest).await? {
        Ok(admin) => admin,
        Err(refused) => return Ok(Err(refused_by(refused))),
    };
    assert_eq!(admin.id, fresh.admin_id, "a session's token stays its admin's");
    if admin.password.hash.as_str() != fresh.hash {
        return Ok(Err(Refused::ChangedMeanwhile));
    }
    let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
    let Ok(second) = crate::features::admin_totp::pair_unchanged(&fresh.second, totp) else {
        return Ok(Err(Refused::ChangedMeanwhile));
    };
    Ok(Ok(Rechecked { admin, second, fresh }))
}

pub(crate) struct Passed {
    admin_id: database::types::AdminUserId,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
    attempt: database::queries::admin_user_auth_attempts::Attempt<
        database::queries::admin_user_auth_attempts::Passed,
    >,
}

pub(crate) async fn judge(
    connection: &mut database::WriteConnection<'_>,
    rechecked: &Rechecked<'_>,
    step_up: database::queries::admin_user_auth_attempts::StepUp,
) -> Result<Result<Passed, Refused>, database::Error> {
    let Rechecked { admin, second, fresh } = rechecked;
    let second = crate::features::admin_totp::check_second_factor(connection, second).await?;
    let gate = crate::features::admin_sessions::gate(connection, admin).await?;
    let attempt = database::queries::admin_user_auth_attempts::Attempt::step_up(
        step_up,
        gate,
        fresh.password,
        second,
    );
    let failed = match attempt.judged() {
        Ok(attempt) => {
            let client_address = fresh.client_address;
            return Ok(Ok(Passed { admin_id: admin.id, client_address, attempt }));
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
    Ok(Err(match failed.outcome() {
        database::queries::admin_user_auth_attempts::FreshFailed::LockedOut => Refused::LockedOut,
        database::queries::admin_user_auth_attempts::FreshFailed::WrongPassword
        | database::queries::admin_user_auth_attempts::FreshFailed::WrongSecondFactor
        | database::queries::admin_user_auth_attempts::FreshFailed::MissingSecondFactor => {
            Refused::WrongCredentials
        },
    }))
}

pub(crate) async fn record_passed(
    connection: &mut database::WriteConnection<'_>,
    passed: Passed,
) -> Result<database::types::AdminAuthAttemptId, database::Error> {
    let Passed { admin_id, client_address, attempt } = passed;
    let attempt_id = database::queries::admin_user_auth_attempts::record(
        connection,
        admin_id,
        attempt,
        client_address,
    )
    .await?;
    crate::features::admin_totp::spend(connection, attempt.outcome(), attempt_id).await?;
    Ok(attempt_id)
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) async fn fresh_of_password(
        database: &database::Database,
        token: &crate::features::admin_sessions::Token,
    ) -> crate::features::admin_step_up::Fresh {
        let digest = token.digest();
        let read = database.write(async move |connection| {
            crate::features::admin_sessions::authenticated(connection, &digest).await
        });
        let (_, admin) = read.await.unwrap().unwrap();
        crate::features::admin_step_up::Fresh {
            admin_id: admin.id,
            hash: admin.password.hash.as_str().to_owned(),
            second: crate::features::admin_totp::Second::Off(
                crate::features::admin_totp::Factor::Nothing,
            ),
            password: database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
            client_address: crate::features::admin_sessions::tests::client_address(),
        }
    }
}
