pub const LIVE_MAX: u16 = database::queries::admin_user_passkeys::LIVE_MAX;

pub const CHALLENGE_LIFE: std::time::Duration = database::queries::admin_passkey_challenges::LIFE;

const CEREMONY: database::queries::admin_passkey_challenges::Ceremony =
    database::queries::admin_passkey_challenges::Ceremony::AddPasskey;

pub struct Begun {
    pub challenge: webauthn::Challenge,
    pub user_handle: database::types::Uuidv7,
    pub user_name: zeroize::Zeroizing<String>,
    pub excluded: Vec<webauthn::CredentialId>,
}

pub enum BeginOutcome {
    Begun(Begun),
    NoSession,
    MustChangePassword,
    TooMany,
}

enum Beginning {
    Made {
        user_handle: database::types::Uuidv7,
        email: database::types::SealedBytea<database::queries::admin_users::EmailClass>,
        excluded: Vec<webauthn::CredentialId>,
    },
    Refused(crate::features::admin_sessions::FreshRefused),
    TooMany,
}

pub async fn begin_add(
    database: &database::Database,
    turns: &crate::features::admin_sessions::Turns,
    cipher: &impl seal::Open,
    token: &crate::features::admin_sessions::Token,
) -> Result<BeginOutcome, crate::features::admin_sessions::Error> {
    let challenge = webauthn::Challenge::generate()
        .map_err(|error| crate::features::admin_sessions::Error::NoRandomness(error.0))?;
    let digest = token.digest();
    let begun = challenge.clone();
    let made = turns.write(database, async move |connection| {
        let admin =
            match crate::features::admin_sessions::fresh_session(connection, &digest).await? {
                Ok(admin) => admin,
                Err(refused) => return Ok(Beginning::Refused(refused)),
            };
        let live = database::queries::admin_user_passkeys::live(connection, admin.id).await?;
        if live.len() >= usize::from(LIVE_MAX) {
            return Ok(Beginning::TooMany);
        }
        database::queries::admin_passkey_challenges::begin(connection, admin.id, CEREMONY, &begun)
            .await?;
        let email = database::queries::admin_users::email(connection, admin.id).await?;
        let excluded = live.into_iter().map(|passkey| passkey.credential_id).collect();
        Ok(Beginning::Made { user_handle: admin.public_id, email, excluded })
    });
    let (user_handle, email, excluded) = match made.await? {
        Beginning::Made { user_handle, email, excluded } => (user_handle, email, excluded),
        Beginning::Refused(crate::features::admin_sessions::FreshRefused::NoSession) => {
            return Ok(BeginOutcome::NoSession);
        },
        Beginning::Refused(crate::features::admin_sessions::FreshRefused::MustChangePassword) => {
            return Ok(BeginOutcome::MustChangePassword);
        },
        Beginning::TooMany => return Ok(BeginOutcome::TooMany),
    };
    assert!(excluded.len() < usize::from(LIVE_MAX), "{}: room for one more", excluded.len());
    let user_name = zeroize::Zeroizing::new(
        cipher.open(&email).map_err(crate::features::admin_sessions::Error::Open)?,
    );
    Ok(BeginOutcome::Begun(Begun { challenge, user_handle, user_name, excluded }))
}

async fn read_fresh(
    database: &database::Database,
    turns: &crate::features::admin_sessions::Turns,
    keys: &crate::features::admin_step_up::Keys<'_, impl seal::Open>,
    token: &crate::features::admin_sessions::Token,
    credentials: crate::features::admin_step_up::Credentials,
) -> Result<
    Result<crate::features::admin_step_up::Fresh, crate::features::admin_step_up::Refused>,
    crate::features::admin_sessions::Error,
> {
    let required = |_: Option<&_>| Ok::<(), std::convert::Infallible>(());
    let read =
        crate::features::admin_step_up::read(database, turns, keys, token, credentials, required);
    Ok(match read.await? {
        Ok((fresh, ())) => Ok(fresh),
        Err(crate::features::admin_step_up::Stopped::Refused(refused)) => Err(refused),
        Err(crate::features::admin_step_up::Stopped::Unmet(never)) => match never {},
    })
}

pub struct Adding {
    pub name: database::queries::admin_user_passkeys::Name,
    pub challenge: webauthn::Challenge,
    pub client_data_json: Vec<u8>,
    pub attestation_object: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    Refused(crate::features::admin_step_up::Refused),
    Registration(webauthn::Refused),
    NoChallenge,
    Expired,
    TooMany,
    NameTaken,
    CredentialTaken,
}

pub async fn finish_add(
    database: &database::Database,
    turns: &crate::features::admin_sessions::Turns,
    keys: &crate::features::admin_step_up::Keys<'_, impl seal::Open>,
    relying_party: &webauthn::RelyingParty,
    token: &crate::features::admin_sessions::Token,
    credentials: crate::features::admin_step_up::Credentials,
    adding: Adding,
) -> Result<AddOutcome, crate::features::admin_sessions::Error> {
    let Adding { name, challenge, client_data_json, attestation_object } = adding;
    let registration = webauthn::Registration {
        client_data_json: &client_data_json,
        attestation_object: &attestation_object,
    };
    let credential = match relying_party.verify_registration(&challenge, &registration) {
        Ok(credential) => credential,
        Err(refused) => return Ok(AddOutcome::Registration(refused)),
    };
    let fresh = match read_fresh(database, turns, keys, token, credentials).await? {
        Ok(fresh) => fresh,
        Err(refused) => return Ok(AddOutcome::Refused(refused)),
    };
    let digest = token.digest();
    let added = turns.write(database, async move |connection| {
        let registered = Registered { challenge: &challenge, name: &name, credential: &credential };
        record_add(connection, &digest, &fresh, registered).await
    });
    added.await
}

struct Registered<'registered> {
    challenge: &'registered webauthn::Challenge,
    name: &'registered database::queries::admin_user_passkeys::Name,
    credential: &'registered webauthn::Credential,
}

async fn record_add(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &crate::features::admin_step_up::Fresh,
    registered: Registered<'_>,
) -> Result<AddOutcome, database::Error> {
    let Registered { challenge, name, credential } = registered;
    let rechecked =
        match crate::features::admin_step_up::fresh_admin(connection, digest, fresh).await? {
            Ok(rechecked) => rechecked,
            Err(refused) => return Ok(AddOutcome::Refused(refused)),
        };
    let admin_id = rechecked.admin().id;
    let challenge_taken = database::queries::admin_passkey_challenges::take(
        connection, admin_id, CEREMONY, challenge,
    );
    match challenge_taken.await? {
        database::queries::admin_passkey_challenges::Taken::Live => {},
        database::queries::admin_passkey_challenges::Taken::Expired => {
            return Ok(AddOutcome::Expired);
        },
        database::queries::admin_passkey_challenges::Taken::Missing => {
            return Ok(AddOutcome::NoChallenge);
        },
    }
    let step_up = database::queries::admin_user_auth_attempts::StepUp::AddPasskey;
    let judged = crate::features::admin_step_up::judge(connection, &rechecked, step_up);
    let passed = match judged.await? {
        Ok(passed) => passed,
        Err(refused) => return Ok(AddOutcome::Refused(refused)),
    };
    let live = database::queries::admin_user_passkeys::live(connection, admin_id).await?;
    if live.len() >= usize::from(LIVE_MAX) {
        return Ok(AddOutcome::TooMany);
    }
    if live.iter().any(|passkey| passkey.name == *name) {
        return Ok(AddOutcome::NameTaken);
    }
    let credential_taken =
        database::queries::admin_user_passkeys::credential_taken(connection, &credential.id);
    if credential_taken.await? {
        return Ok(AddOutcome::CredentialTaken);
    }
    let attempt = crate::features::admin_step_up::record_passed(connection, passed).await?;
    let added = database::queries::admin_user_passkeys::add(
        connection, admin_id, name, credential, attempt,
    );
    let added = added.await?;
    let found = database::queries::admin_user_passkeys::find_live(connection, admin_id, name);
    assert_eq!(found.await?, Some(added), "the passkey added is the one live of its name");
    Ok(AddOutcome::Added)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: database::queries::admin_user_passkeys::Name,
    pub credential_id: webauthn::CredentialId,
    pub added_at: time::OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListOutcome {
    Listed(Vec<Listed>),
    NoSession,
    MustChangePassword,
}

pub async fn list(
    database: &database::Database,
    turns: &crate::features::admin_sessions::Turns,
    token: &crate::features::admin_sessions::Token,
) -> Result<ListOutcome, crate::features::admin_sessions::Error> {
    let digest = token.digest();
    let listed = turns.write(database, async move |connection| {
        let admin =
            match crate::features::admin_sessions::fresh_session(connection, &digest).await? {
                Ok(admin) => admin,
                Err(crate::features::admin_sessions::FreshRefused::NoSession) => {
                    return Ok(ListOutcome::NoSession);
                },
                Err(crate::features::admin_sessions::FreshRefused::MustChangePassword) => {
                    return Ok(ListOutcome::MustChangePassword);
                },
            };
        let live = database::queries::admin_user_passkeys::live(connection, admin.id).await?;
        let listed = live
            .into_iter()
            .map(|passkey| {
                let database::queries::admin_user_passkeys::Passkey {
                    id: _,
                    name,
                    credential_id,
                    added_at,
                } = passkey;
                Listed { name, credential_id, added_at }
            })
            .collect();
        Ok(ListOutcome::Listed(listed))
    });
    listed.await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveOutcome {
    Removed,
    Refused(crate::features::admin_step_up::Refused),
    NoPasskey,
}

pub async fn remove(
    database: &database::Database,
    turns: &crate::features::admin_sessions::Turns,
    keys: &crate::features::admin_step_up::Keys<'_, impl seal::Open>,
    token: &crate::features::admin_sessions::Token,
    credentials: crate::features::admin_step_up::Credentials,
    credential_id: webauthn::CredentialId,
) -> Result<RemoveOutcome, crate::features::admin_sessions::Error> {
    let fresh = match read_fresh(database, turns, keys, token, credentials).await? {
        Ok(fresh) => fresh,
        Err(refused) => return Ok(RemoveOutcome::Refused(refused)),
    };
    let digest = token.digest();
    let removed = turns.write(database, async move |connection| {
        record_remove(connection, &digest, &fresh, &credential_id).await
    });
    removed.await
}

async fn record_remove(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    fresh: &crate::features::admin_step_up::Fresh,
    credential_id: &webauthn::CredentialId,
) -> Result<RemoveOutcome, database::Error> {
    let rechecked =
        match crate::features::admin_step_up::fresh_admin(connection, digest, fresh).await? {
            Ok(rechecked) => rechecked,
            Err(refused) => return Ok(RemoveOutcome::Refused(refused)),
        };
    let step_up = database::queries::admin_user_auth_attempts::StepUp::RemovePasskey;
    let judged = crate::features::admin_step_up::judge(connection, &rechecked, step_up);
    let passed = match judged.await? {
        Ok(passed) => passed,
        Err(refused) => return Ok(RemoveOutcome::Refused(refused)),
    };
    let admin_id = rechecked.admin().id;
    let found = database::queries::admin_user_passkeys::find_live_by_credential(
        connection,
        admin_id,
        credential_id,
    );
    let Some(removed) = found.await? else {
        return Ok(RemoveOutcome::NoPasskey);
    };
    let attempt = crate::features::admin_step_up::record_passed(connection, passed).await?;
    database::queries::admin_user_passkeys::remove(connection, removed, attempt).await?;
    Ok(RemoveOutcome::Removed)
}

pub const EXPIRE_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const EXPIRE_CHALLENGES: crate::cron::Cron = crate::cron::Cron::new(
    "expire-passkey-challenges",
    std::time::Duration::from_mins(1),
    std::time::Duration::from_secs(30),
    |context, _stop| {
        Box::pin(async move {
            let expired = expire_challenges(&context.database).await?;
            tracing::info!(expired, "deleted the passkey challenges past their life");
            Ok(crate::cron::JobEnd::Finished)
        })
    },
);

pub async fn expire_challenges(
    database: &database::Database,
) -> Result<usize, crate::features::admin_sessions::Error> {
    let turns = crate::features::admin_sessions::Turns::new(database);
    let expired = turns.write(database, async |connection| {
        database::queries::admin_passkey_challenges::expire(connection, EXPIRE_ROWS_MAX).await
    });
    expired.await
}

#[cfg(test)]
mod tests {
    fn relying_party() -> webauthn::RelyingParty {
        webauthn::RelyingParty::new("example.com", "https://admin.example.com").unwrap()
    }

    fn authenticator() -> webauthn::testing::Authenticator {
        webauthn::testing::Authenticator::new(webauthn::Algorithm::Es256)
    }

    fn name(text: &str) -> database::queries::admin_user_passkeys::Name {
        database::queries::admin_user_passkeys::Name::try_from(text.to_owned()).unwrap()
    }

    fn credentials(
        password: &str,
        offered: crate::features::admin_totp::Offered,
    ) -> crate::features::admin_step_up::Credentials {
        crate::features::admin_step_up::Credentials {
            password: password::Password::try_from(password.to_owned()).unwrap(),
            offered,
            client_address: crate::features::admin_sessions::tests::client_address(),
        }
    }

    fn by_password() -> crate::features::admin_step_up::Credentials {
        let nothing = crate::features::admin_totp::Offered::Nothing;
        credentials(crate::features::admin_sessions::tests::NEW, nothing)
    }

    async fn begin(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
    ) -> crate::features::admin_passkeys::BeginOutcome {
        let cipher = seal::testing::cipher();
        let begun = crate::features::admin_passkeys::begin_add(
            &setup.database,
            &setup.turns,
            &cipher,
            token,
        );
        begun.await.unwrap()
    }

    async fn begun(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
    ) -> crate::features::admin_passkeys::Begun {
        match begin(setup, token).await {
            crate::features::admin_passkeys::BeginOutcome::Begun(begun) => begun,
            crate::features::admin_passkeys::BeginOutcome::NoSession => panic!("no session"),
            crate::features::admin_passkeys::BeginOutcome::MustChangePassword => {
                panic!("must change the password")
            },
            crate::features::admin_passkeys::BeginOutcome::TooMany => panic!("too many"),
        }
    }

    fn adding(
        text: &str,
        challenge: &webauthn::Challenge,
        authenticator: &webauthn::testing::Authenticator,
    ) -> crate::features::admin_passkeys::Adding {
        let response = authenticator.register(&relying_party(), challenge);
        crate::features::admin_passkeys::Adding {
            name: name(text),
            challenge: challenge.clone(),
            client_data_json: response.client_data_json,
            attestation_object: response.attestation_object,
        }
    }

    async fn finish(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        credentials: crate::features::admin_step_up::Credentials,
        adding: crate::features::admin_passkeys::Adding,
    ) -> crate::features::admin_passkeys::AddOutcome {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let keys = crate::features::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
        };
        let relying_party = relying_party();
        let finished = crate::features::admin_passkeys::finish_add(
            &setup.database,
            &setup.turns,
            &keys,
            &relying_party,
            token,
            credentials,
            adding,
        );
        finished.await.unwrap()
    }

    async fn add(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        text: &str,
        authenticator: &webauthn::testing::Authenticator,
    ) -> crate::features::admin_passkeys::AddOutcome {
        let begun = begun(setup, token).await;
        finish(setup, token, by_password(), adding(text, &begun.challenge, authenticator)).await
    }

    async fn listed(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
    ) -> Vec<String> {
        let listed = crate::features::admin_passkeys::list(&setup.database, &setup.turns, token);
        let crate::features::admin_passkeys::ListOutcome::Listed(listed) = listed.await.unwrap()
        else {
            panic!("not listed");
        };
        listed.iter().map(|passkey| passkey.name.to_string()).collect()
    }

    async fn credential_of(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        text: &str,
    ) -> webauthn::CredentialId {
        let listed = crate::features::admin_passkeys::list(&setup.database, &setup.turns, token);
        let crate::features::admin_passkeys::ListOutcome::Listed(listed) = listed.await.unwrap()
        else {
            panic!("not listed");
        };
        let named = listed.into_iter().find(|passkey| *passkey.name == *text);
        named.unwrap_or_else(|| panic!("{text}: no live passkey")).credential_id
    }

    async fn remove(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        credentials: crate::features::admin_step_up::Credentials,
        credential_id: &webauthn::CredentialId,
    ) -> crate::features::admin_passkeys::RemoveOutcome {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let keys = crate::features::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
        };
        let removed = crate::features::admin_passkeys::remove(
            &setup.database,
            &setup.turns,
            &keys,
            token,
            credentials,
            credential_id.clone(),
        );
        removed.await.unwrap()
    }

    async fn rows(setup: &crate::features::admin_sessions::tests::Setup) -> Vec<String> {
        let select = "SELECT concat_ws(' ', name,
                        CASE WHEN credential_id IS NULL THEN 'cleared' ELSE 'held' END,
                        CASE WHEN removed_at IS NULL THEN 'live' ELSE 'removed' END)
                      FROM admin_user_passkeys ORDER BY id";
        let rows = setup.client.query(select, &[]).await.unwrap();
        rows.iter().map(|row| row.get(0)).collect()
    }

    async fn challenges(setup: &crate::features::admin_sessions::tests::Setup) -> i64 {
        let select = "SELECT count(*) FROM admin_passkey_challenges";
        setup.client.query_one(select, &[]).await.unwrap().get(0)
    }

    async fn last_attempt(setup: &crate::features::admin_sessions::tests::Setup) -> String {
        crate::features::admin_totp::tests::attempts(setup).await.pop().unwrap()
    }

    #[tokio::test]
    async fn an_admin_adds_a_named_passkey_after_a_fresh_sign_in_and_lists_it() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let (laptop, phone) = (authenticator(), authenticator());

        let begun = begun(&setup, &token).await;
        let outcome =
            finish(&setup, &token, by_password(), adding("Laptop", &begun.challenge, &laptop))
                .await;

        assert_eq!(outcome, crate::features::admin_passkeys::AddOutcome::Added);
        let Some(crate::features::admin_sessions::Authenticated::Full(session)) =
            setup.authenticated(&token).await
        else {
            panic!("no full session");
        };
        assert_eq!(begun.user_handle, session.public_id());
        assert_eq!(begun.user_name.as_str(), crate::features::admin_sessions::tests::EMAIL);
        assert_eq!(begun.excluded, []);
        assert_eq!(last_attempt(&setup).await, "add_passkey password succeeded");
        assert_eq!(challenges(&setup).await, 0);
        let next = self::begun(&setup, &token).await;
        assert_eq!(
            next.excluded,
            [webauthn::CredentialId::from_bytes(laptop.credential_id()).unwrap()]
        );
        let outcome =
            finish(&setup, &token, by_password(), adding("Phone", &next.challenge, &phone)).await;
        assert_eq!(outcome, crate::features::admin_passkeys::AddOutcome::Added);
        assert_eq!(listed(&setup, &token).await, ["Laptop", "Phone"]);
    }

    #[tokio::test]
    async fn a_second_live_passkey_of_a_name_is_refused_and_a_removed_one_keeps_its_row() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let added = crate::features::admin_passkeys::AddOutcome::Added;
        assert_eq!(add(&setup, &token, "Laptop", &authenticator()).await, added);

        let again = add(&setup, &token, "Laptop", &authenticator()).await;

        assert_eq!(again, crate::features::admin_passkeys::AddOutcome::NameTaken);
        let laptop = credential_of(&setup, &token, "Laptop").await;
        let removed = remove(&setup, &token, by_password(), &laptop).await;
        assert_eq!(removed, crate::features::admin_passkeys::RemoveOutcome::Removed);
        assert_eq!(last_attempt(&setup).await, "remove_passkey password succeeded");
        assert_eq!(listed(&setup, &token).await, Vec::<String>::new());
        assert_eq!(rows(&setup).await, ["Laptop cleared removed"]);
        assert_eq!(add(&setup, &token, "Laptop", &authenticator()).await, added);
        assert_eq!(rows(&setup).await, ["Laptop cleared removed", "Laptop held live"]);
    }

    #[tokio::test]
    async fn a_removal_of_a_removed_credential_spares_the_passkey_that_took_its_name() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let added = crate::features::admin_passkeys::AddOutcome::Added;
        assert_eq!(add(&setup, &token, "Laptop", &authenticator()).await, added);
        let first = credential_of(&setup, &token, "Laptop").await;
        let removed = remove(&setup, &token, by_password(), &first).await;
        assert_eq!(removed, crate::features::admin_passkeys::RemoveOutcome::Removed);
        assert_eq!(add(&setup, &token, "Laptop", &authenticator()).await, added);

        let stale = remove(&setup, &token, by_password(), &first).await;

        assert_eq!(stale, crate::features::admin_passkeys::RemoveOutcome::NoPasskey);
        assert_eq!(last_attempt(&setup).await, "add_passkey password succeeded");
        assert_eq!(rows(&setup).await, ["Laptop cleared removed", "Laptop held live"]);
        assert_ne!(credential_of(&setup, &token, "Laptop").await, first);
    }

    #[tokio::test]
    async fn a_credential_that_is_a_live_passkey_already_is_refused() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let laptop = authenticator();
        let added = crate::features::admin_passkeys::AddOutcome::Added;
        assert_eq!(add(&setup, &token, "Laptop", &laptop).await, added);

        let again = add(&setup, &token, "Laptop again", &laptop).await;

        assert_eq!(again, crate::features::admin_passkeys::AddOutcome::CredentialTaken);
        assert_eq!(listed(&setup, &token).await, ["Laptop"]);
    }

    #[tokio::test]
    async fn a_wrong_password_is_a_failed_attempt_and_spends_the_challenge() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let laptop = authenticator();
        let begun = begun(&setup, &token).await;
        let nothing = crate::features::admin_totp::Offered::Nothing;

        let wrong = finish(
            &setup,
            &token,
            credentials("not the password", nothing),
            adding("Laptop", &begun.challenge, &laptop),
        )
        .await;

        let refused = crate::features::admin_step_up::Refused::WrongCredentials;
        assert_eq!(wrong, crate::features::admin_passkeys::AddOutcome::Refused(refused));
        assert_eq!(last_attempt(&setup).await, "add_passkey password wrong_password");
        let replayed =
            finish(&setup, &token, by_password(), adding("Laptop", &begun.challenge, &laptop))
                .await;
        assert_eq!(replayed, crate::features::admin_passkeys::AddOutcome::NoChallenge);
        assert_eq!(rows(&setup).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_challenge_is_used_once_and_refused_once_expired() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let laptop = authenticator();
        let begun = begun(&setup, &token).await;
        let added =
            finish(&setup, &token, by_password(), adding("Laptop", &begun.challenge, &laptop))
                .await;
        assert_eq!(added, crate::features::admin_passkeys::AddOutcome::Added);

        let replayed = finish(
            &setup,
            &token,
            by_password(),
            adding("Phone", &begun.challenge, &authenticator()),
        )
        .await;
        let late = self::begun(&setup, &token).await;
        setup.pass(crate::features::admin_passkeys::CHALLENGE_LIFE);
        let expired = finish(
            &setup,
            &token,
            by_password(),
            adding("Phone", &late.challenge, &authenticator()),
        )
        .await;

        assert_eq!(replayed, crate::features::admin_passkeys::AddOutcome::NoChallenge);
        assert_eq!(expired, crate::features::admin_passkeys::AddOutcome::Expired);
        assert_eq!(challenges(&setup).await, 0);
        assert_eq!(listed(&setup, &token).await, ["Laptop"]);
        assert_eq!(
            crate::features::admin_passkeys::CHALLENGE_LIFE,
            std::time::Duration::from_mins(5)
        );
    }

    #[tokio::test]
    async fn a_registration_that_fails_its_checks_is_refused_before_the_password_is_asked() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let laptop = authenticator();
        let begun = begun(&setup, &token).await;
        let elsewhere = webauthn::RelyingParty::new("example.org", "https://example.org").unwrap();
        let response = laptop.register(&elsewhere, &begun.challenge);
        let foreign = crate::features::admin_passkeys::Adding {
            name: name("Laptop"),
            challenge: begun.challenge.clone(),
            client_data_json: response.client_data_json,
            attestation_object: response.attestation_object,
        };
        let nothing = crate::features::admin_totp::Offered::Nothing;

        let refused =
            finish(&setup, &token, credentials("not the password", nothing), foreign).await;

        assert!(
            matches!(refused, crate::features::admin_passkeys::AddOutcome::Registration(_)),
            "{refused:?}"
        );
        assert_eq!(last_attempt(&setup).await, "change_password password succeeded");
        let added =
            finish(&setup, &token, by_password(), adding("Laptop", &begun.challenge, &laptop))
                .await;
        assert_eq!(added, crate::features::admin_passkeys::AddOutcome::Added);
    }

    #[tokio::test]
    async fn an_admin_with_totp_on_adds_and_removes_with_its_code() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let (secret, _) = crate::features::admin_totp::tests::turned_on(&setup, &token).await;
        let laptop = authenticator();
        let begun = begun(&setup, &token).await;

        let alone =
            finish(&setup, &token, by_password(), adding("Laptop", &begun.challenge, &laptop))
                .await;

        let refused = crate::features::admin_step_up::Refused::WrongCredentials;
        assert_eq!(alone, crate::features::admin_passkeys::AddOutcome::Refused(refused));
        assert_eq!(last_attempt(&setup).await, "add_passkey password missing_second_factor");
        let code = || {
            let step = crate::features::admin_totp::tests::now_step(&setup);
            crate::features::admin_totp::Offered::Totp(totp::testing::code(&secret, step))
        };
        let begun = self::begun(&setup, &token).await;
        let with_code = credentials(crate::features::admin_sessions::tests::NEW, code());
        let added = finish(&setup, &token, with_code, adding("Laptop", &begun.challenge, &laptop));
        assert_eq!(added.await, crate::features::admin_passkeys::AddOutcome::Added);
        assert_eq!(last_attempt(&setup).await, "add_passkey password_and_totp succeeded");
        setup.pass(std::time::Duration::from_secs(30));
        let laptop = credential_of(&setup, &token, "Laptop").await;
        let alone = remove(&setup, &token, by_password(), &laptop).await;
        assert_eq!(alone, crate::features::admin_passkeys::RemoveOutcome::Refused(refused));
        let with_code = credentials(crate::features::admin_sessions::tests::NEW, code());
        let removed = remove(&setup, &token, with_code, &laptop).await;
        assert_eq!(removed, crate::features::admin_passkeys::RemoveOutcome::Removed);
        assert_eq!(last_attempt(&setup).await, "remove_passkey password_and_totp succeeded");
    }

    #[tokio::test]
    async fn a_wrong_password_removes_nothing_and_is_a_failed_attempt() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let added = add(&setup, &token, "Laptop", &authenticator()).await;
        assert_eq!(added, crate::features::admin_passkeys::AddOutcome::Added);
        let nothing = crate::features::admin_totp::Offered::Nothing;
        let laptop = credential_of(&setup, &token, "Laptop").await;

        let wrong = remove(&setup, &token, credentials("not the password", nothing), &laptop).await;

        let refused = crate::features::admin_step_up::Refused::WrongCredentials;
        assert_eq!(wrong, crate::features::admin_passkeys::RemoveOutcome::Refused(refused));
        assert_eq!(last_attempt(&setup).await, "remove_passkey password wrong_password");
        assert_eq!(rows(&setup).await, ["Laptop held live"]);
    }

    async fn added_meanwhile(setup: &crate::features::admin_sessions::tests::Setup, text: &str) {
        let micros = setup.clock.lock().unwrap().unix_timestamp_nanos() / 1000;
        let at = format!("(TIMESTAMPTZ 'epoch' + {micros} * INTERVAL '1 microsecond')");
        let added = format!(
            "INSERT INTO admin_user_auth_attempts (
               admin_user_id, kind, method, outcome, client_address, at
             ) SELECT id, 'add_passkey', 'password', 'succeeded', '203.0.113.7', {at}
               FROM admin_users;
             INSERT INTO admin_user_passkeys (
               admin_user_id, name, credential_id, public_key, counter, added_at,
               added_by_attempt_id
             ) SELECT id, '{text}', decode(repeat('0a', 16), 'hex'), decode('a501020326', 'hex'),
                 0, {at}, (SELECT max(id) FROM admin_user_auth_attempts)
               FROM admin_users"
        );
        setup.client.batch_execute(&added).await.unwrap();
        setup.pass(std::time::Duration::from_secs(1));
    }

    #[tokio::test]
    async fn the_eleventh_live_passkey_is_refused_at_begin_and_at_finish() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let added = crate::features::admin_passkeys::AddOutcome::Added;
        for index in 1..crate::features::admin_passkeys::LIVE_MAX {
            let outcome = add(&setup, &token, &format!("Key {index}"), &authenticator()).await;
            assert_eq!(outcome, added, "{index}");
        }
        let eleventh = begun(&setup, &token).await;
        added_meanwhile(&setup, "Key 10").await;

        let at_finish = finish(
            &setup,
            &token,
            by_password(),
            adding("Key 11", &eleventh.challenge, &authenticator()),
        )
        .await;
        let at_begin = begin(&setup, &token).await;

        assert_eq!(at_finish, crate::features::admin_passkeys::AddOutcome::TooMany);
        assert!(
            matches!(at_begin, crate::features::admin_passkeys::BeginOutcome::TooMany),
            "a begin past the max"
        );
        assert_eq!(listed(&setup, &token).await.len(), 10);
        let third = credential_of(&setup, &token, "Key 3").await;
        let removed = remove(&setup, &token, by_password(), &third).await;
        assert_eq!(removed, crate::features::admin_passkeys::RemoveOutcome::Removed);
        assert_eq!(add(&setup, &token, "Key 11", &authenticator()).await, added);
    }

    #[tokio::test]
    async fn a_session_that_must_change_its_password_neither_begins_nor_lists() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;

        let begun = begin(&setup, &token).await;
        let listed = crate::features::admin_passkeys::list(&setup.database, &setup.turns, &token);

        assert!(matches!(begun, crate::features::admin_passkeys::BeginOutcome::MustChangePassword));
        assert_eq!(
            listed.await.unwrap(),
            crate::features::admin_passkeys::ListOutcome::MustChangePassword
        );
        assert_eq!(challenges(&setup).await, 0);
    }

    #[tokio::test]
    async fn a_second_begin_replaces_the_pending_challenge() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let first = begun(&setup, &token).await;

        let second = self::begun(&setup, &token).await;

        assert_eq!(challenges(&setup).await, 1);
        let replaced = finish(
            &setup,
            &token,
            by_password(),
            adding("Laptop", &first.challenge, &authenticator()),
        )
        .await;
        assert_eq!(replaced, crate::features::admin_passkeys::AddOutcome::NoChallenge);
        let added = finish(
            &setup,
            &token,
            by_password(),
            adding("Laptop", &second.challenge, &authenticator()),
        )
        .await;
        assert_eq!(added, crate::features::admin_passkeys::AddOutcome::Added);
        assert_eq!(listed(&setup, &token).await, ["Laptop"]);
    }

    #[tokio::test]
    async fn the_cron_deletes_the_challenges_past_their_life() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let life = crate::features::admin_passkeys::CHALLENGE_LIFE;
        let micro = std::time::Duration::from_micros(1);
        begun(&setup, &token).await;
        setup.pass(life);
        let expired = crate::features::admin_passkeys::expire_challenges(&setup.database).await;
        let fresh = begun(&setup, &token).await;
        setup.pass(life.checked_sub(micro).unwrap());

        let kept = crate::features::admin_passkeys::expire_challenges(&setup.database).await;

        assert_eq!(expired.unwrap(), 1);
        assert_eq!(kept.unwrap(), 0);
        assert_eq!(challenges(&setup).await, 1);
        let added = finish(
            &setup,
            &token,
            by_password(),
            adding("Laptop", &fresh.challenge, &authenticator()),
        )
        .await;
        assert_eq!(added, crate::features::admin_passkeys::AddOutcome::Added);
    }

    fn pod(setup: &crate::features::admin_sessions::tests::Setup) -> database::Database {
        let clock = std::sync::Arc::clone(&setup.clock);
        database::Database::build_with_clock(
            setup.test_database.url(),
            std::num::NonZeroUsize::MIN,
            database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            std::sync::Arc::new(move || *clock.lock().unwrap()),
        )
        .unwrap()
    }

    fn registered(
        challenge: &webauthn::Challenge,
        authenticator: &webauthn::testing::Authenticator,
    ) -> webauthn::Credential {
        let relying_party = relying_party();
        let response = authenticator.register(&relying_party, challenge);
        relying_party.verify_registration(challenge, &response.registration()).unwrap()
    }

    async fn race(
        setup: &crate::features::admin_sessions::tests::Setup,
        token: &crate::features::admin_sessions::Token,
        names: [&str; 2],
    ) -> [crate::features::admin_passkeys::AddOutcome; 2] {
        let pods = [pod(setup), pod(setup)];
        let digest = token.digest();
        let fresh =
            crate::features::admin_step_up::tests::fresh_of_password(&setup.database, token).await;
        let challenge = begun(setup, token).await.challenge;
        let credentials =
            [registered(&challenge, &authenticator()), registered(&challenge, &authenticator())];
        let names = names.map(name);
        let on = async |index: usize| {
            pods[index]
                .write(async |connection| {
                    let registered = crate::features::admin_passkeys::Registered {
                        challenge: &challenge,
                        name: &names[index],
                        credential: &credentials[index],
                    };
                    crate::features::admin_passkeys::record_add(
                        connection, &digest, &fresh, registered,
                    )
                    .await
                })
                .await
                .unwrap()
        };

        let (one, two) = tokio::join!(on(0), on(1));

        let mut outcomes = [one, two];
        outcomes
            .sort_by_key(|outcome| *outcome != crate::features::admin_passkeys::AddOutcome::Added);
        outcomes
    }

    #[tokio::test]
    async fn two_finishes_of_one_challenge_at_once_on_two_pods_past_the_ninth_make_one_tenth() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let added = crate::features::admin_passkeys::AddOutcome::Added;
        for index in 1..crate::features::admin_passkeys::LIVE_MAX {
            let outcome = add(&setup, &token, &format!("Key {index}"), &authenticator()).await;
            assert_eq!(outcome, added, "{index}");
        }

        let outcomes = race(&setup, &token, ["Key 10", "Key 11"]).await;

        assert_eq!(outcomes, [added, crate::features::admin_passkeys::AddOutcome::NoChallenge]);
        assert_eq!(listed(&setup, &token).await.len(), 10);
        assert_eq!(challenges(&setup).await, 0);
    }

    #[tokio::test]
    async fn two_removals_of_one_passkey_at_once_on_two_pods_remove_it_once() {
        let setup = crate::features::admin_sessions::tests::setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let added = add(&setup, &token, "Laptop", &authenticator()).await;
        assert_eq!(added, crate::features::admin_passkeys::AddOutcome::Added);
        let pods = [pod(&setup), pod(&setup)];
        let digest = token.digest();
        let fresh =
            crate::features::admin_step_up::tests::fresh_of_password(&setup.database, &token).await;
        let laptop = credential_of(&setup, &token, "Laptop").await;
        let on = async |pod: &database::Database| {
            pod.write(async |connection| {
                crate::features::admin_passkeys::record_remove(connection, &digest, &fresh, &laptop)
                    .await
            })
            .await
            .unwrap()
        };

        let (one, two) = tokio::join!(on(&pods[0]), on(&pods[1]));

        let mut outcomes = [one, two];
        outcomes.sort_by_key(|outcome| {
            *outcome != crate::features::admin_passkeys::RemoveOutcome::Removed
        });
        assert_eq!(
            outcomes,
            [
                crate::features::admin_passkeys::RemoveOutcome::Removed,
                crate::features::admin_passkeys::RemoveOutcome::NoPasskey
            ]
        );
        assert_eq!(rows(&setup).await, ["Laptop cleared removed"]);
    }
}
