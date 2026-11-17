use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

fn start() -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000)
        .unwrap_or_else(|error| unreachable!("a time of 2026: {error}"))
}

struct Setup {
    _test_database: database::testing::TestDatabase,
    database: database::Database,
    clock: std::sync::Arc<std::sync::Mutex<time::OffsetDateTime>>,
}

impl Setup {
    fn pass(&self, by: std::time::Duration) {
        let mut now = self.clock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *now += by;
    }
}

async fn setup() -> Result<Setup, database::BuildError> {
    let test_database = database::testing::test_database().await;
    let clock = std::sync::Arc::new(std::sync::Mutex::new(start()));
    let read = std::sync::Arc::clone(&clock);
    let database = database::Database::build_with_clock(
        test_database.url(),
        std::num::NonZeroUsize::MIN,
        CONNECTION_WAIT_MAX,
        std::sync::Arc::new(move || {
            *read.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        }),
    )?;
    Ok(Setup { _test_database: test_database, database, clock })
}

async fn admin(
    setup: &Setup,
    email: &str,
) -> Result<database::types::AdminUserId, Box<dyn std::error::Error>> {
    let sealed = seal::testing::cipher().seal(email)?;
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot()?.hash(&password::Password::generate()?)?;
    let tag = database::queries::admin_users::EmailBlindIndex::generate(
        &blind_index::testing::indexes(),
        email,
    );
    let host =
        database::queries::admin_users::Host::try_from("scaffold-7d9f8b6c4-x2k8q".to_owned())?;
    let created = setup.database.write(async move |connection| {
        database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host).await
    });
    let created = created.await?;
    setup.pass(std::time::Duration::from_secs(1));
    Ok(created.id)
}

fn relying_party() -> webauthn::RelyingParty {
    webauthn::RelyingParty::new("example.com", "https://admin.example.com")
        .unwrap_or_else(|error| unreachable!("{error}"))
}

fn challenge() -> webauthn::Challenge {
    webauthn::Challenge::generate().unwrap_or_else(|error| unreachable!("{error}"))
}

fn credential() -> webauthn::Credential {
    let relying_party = relying_party();
    let challenge = challenge();
    let authenticator = webauthn::testing::Authenticator::new(webauthn::Algorithm::Es256);
    let response = authenticator.register(&relying_party, &challenge);
    relying_party
        .verify_registration(&challenge, &response.registration())
        .unwrap_or_else(|refused| unreachable!("{refused}"))
}

fn name(text: &str) -> database::queries::admin_user_passkeys::Name {
    database::queries::admin_user_passkeys::Name::try_from(text.to_owned())
        .unwrap_or_else(|error| unreachable!("{text}: {error}"))
}

fn client_address() -> database::queries::admin_user_auth_attempts::ClientAddress {
    database::queries::admin_user_auth_attempts::ClientAddress::from(std::net::IpAddr::V4(
        std::net::Ipv4Addr::new(203, 0, 113, 7),
    ))
}

fn passed(
    step_up: database::queries::admin_user_auth_attempts::StepUp,
) -> database::queries::admin_user_auth_attempts::Attempt<
    database::queries::admin_user_auth_attempts::Passed,
> {
    let attempt = database::queries::admin_user_auth_attempts::Attempt::step_up(
        step_up,
        database::queries::admin_user_auth_attempts::ActiveGate::Open,
        database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
        database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
    );
    attempt
        .judged()
        .unwrap_or_else(|failed| unreachable!("{failed:?}: an open gate and the password pass"))
}

async fn begin(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
    ceremony: database::queries::admin_passkey_challenges::Ceremony,
) -> Result<webauthn::Challenge, database::Error> {
    let challenge = challenge();
    let begun = challenge.clone();
    let written = setup.database.write(async move |connection| {
        database::queries::admin_passkey_challenges::begin(
            connection,
            admin_user_id,
            ceremony,
            &begun,
        )
        .await
    });
    written.await?;
    Ok(challenge)
}

async fn take(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
    ceremony: database::queries::admin_passkey_challenges::Ceremony,
    challenge: &webauthn::Challenge,
) -> Result<database::queries::admin_passkey_challenges::Taken, database::Error> {
    let challenge = challenge.clone();
    let taken = setup.database.write(async move |connection| {
        database::queries::admin_passkey_challenges::take(
            connection,
            admin_user_id,
            ceremony,
            &challenge,
        )
        .await
    });
    taken.await
}

async fn add(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
    text: &str,
    credential: &webauthn::Credential,
) -> Result<database::types::AdminPasskeyId, database::Error> {
    let (named, credential) = (name(text), credential.clone());
    let added = setup.database.write(async move |connection| {
        let attempt = passed(database::queries::admin_user_auth_attempts::StepUp::AddPasskey);
        let attempt = database::queries::admin_user_auth_attempts::record(
            connection,
            admin_user_id,
            attempt,
            client_address(),
        )
        .await?;
        let added = database::queries::admin_user_passkeys::add(
            connection,
            admin_user_id,
            &named,
            &credential,
            attempt,
        );
        added.await
    });
    let added = added.await;
    setup.pass(std::time::Duration::from_secs(1));
    added
}

async fn remove(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
    id: database::types::AdminPasskeyId,
) -> Result<(), database::Error> {
    let removed = setup.database.write(async move |connection| {
        let attempt = passed(database::queries::admin_user_auth_attempts::StepUp::RemovePasskey);
        let attempt = database::queries::admin_user_auth_attempts::record(
            connection,
            admin_user_id,
            attempt,
            client_address(),
        )
        .await?;
        database::queries::admin_user_passkeys::remove(connection, id, attempt).await
    });
    let removed = removed.await;
    setup.pass(std::time::Duration::from_secs(1));
    removed
}

async fn live(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
) -> Result<Vec<database::queries::admin_user_passkeys::Passkey>, database::Error> {
    let live = setup.database.read(async move |connection| {
        database::queries::admin_user_passkeys::live(connection, admin_user_id).await
    });
    live.await
}

async fn found(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
    text: &str,
) -> Result<Option<database::types::AdminPasskeyId>, database::Error> {
    let named = name(text);
    let found = setup.database.read(async move |connection| {
        database::queries::admin_user_passkeys::find_live(connection, admin_user_id, &named).await
    });
    found.await
}

async fn found_by_credential(
    setup: &Setup,
    admin_user_id: database::types::AdminUserId,
    credential_id: &webauthn::CredentialId,
) -> Result<Option<database::types::AdminPasskeyId>, database::Error> {
    let credential_id = credential_id.clone();
    let found = setup.database.read(async move |connection| {
        database::queries::admin_user_passkeys::find_live_by_credential(
            connection,
            admin_user_id,
            &credential_id,
        )
        .await
    });
    found.await
}

async fn taken(
    setup: &Setup,
    credential_id: &webauthn::CredentialId,
) -> Result<bool, database::Error> {
    let credential_id = credential_id.clone();
    let taken = setup.database.read(async move |connection| {
        database::queries::admin_user_passkeys::credential_taken(connection, &credential_id).await
    });
    taken.await
}

fn unique(error: &database::Error, constraint: &str) -> bool {
    let database::Error::Query(diesel::result::Error::DatabaseError(
        diesel::result::DatabaseErrorKind::UniqueViolation,
        information,
    )) = error
    else {
        return false;
    };
    information.constraint_name() == Some(constraint)
}

#[tokio::test]
async fn a_challenge_is_taken_once_and_only_by_its_admin_for_its_ceremony() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let adding = database::queries::admin_passkey_challenges::Ceremony::AddPasskey;
    let ceremonies = [
        adding,
        database::queries::admin_passkey_challenges::Ceremony::SignIn,
        database::queries::admin_passkey_challenges::Ceremony::StepUp,
    ];
    let missing = database::queries::admin_passkey_challenges::Taken::Missing;
    let live = database::queries::admin_passkey_challenges::Taken::Live;

    for ceremony in ceremonies {
        let begun = begin(&setup, first, ceremony).await.unwrap();

        for other_ceremony in ceremonies.into_iter().filter(|other| *other != ceremony) {
            let taken = take(&setup, first, other_ceremony, &begun).await.unwrap();
            assert_eq!(taken, missing, "{ceremony:?} taken as {other_ceremony:?}");
        }
        assert_eq!(take(&setup, other, ceremony, &begun).await.unwrap(), missing);
        assert_eq!(take(&setup, first, ceremony, &challenge()).await.unwrap(), missing);
        assert_eq!(take(&setup, first, ceremony, &begun).await.unwrap(), live);
        assert_eq!(take(&setup, first, ceremony, &begun).await.unwrap(), missing);
    }
    let challenge = begin(&setup, first, adding).await.unwrap();
    let reused = setup.database.write(async move |connection| {
        database::queries::admin_passkey_challenges::begin(connection, other, adding, &challenge)
            .await
    });
    let reused = reused.await.unwrap_err();
    assert!(unique(&reused, "admin_passkey_challenges_pkey"), "{reused:?}");
}

#[tokio::test]
async fn a_challenge_begun_replaces_its_admin_s_pending_one_of_its_ceremony_alone() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let adding = database::queries::admin_passkey_challenges::Ceremony::AddPasskey;
    let signing_in = database::queries::admin_passkey_challenges::Ceremony::SignIn;
    let missing = database::queries::admin_passkey_challenges::Taken::Missing;
    let live = database::queries::admin_passkey_challenges::Taken::Live;
    let replaced = begin(&setup, first, adding).await.unwrap();
    let kept_for_signing_in = begin(&setup, first, signing_in).await.unwrap();
    let kept_for_other = begin(&setup, other, adding).await.unwrap();

    let replacing = begin(&setup, first, adding).await.unwrap();

    assert_eq!(take(&setup, first, adding, &replaced).await.unwrap(), missing);
    assert_eq!(take(&setup, first, adding, &replacing).await.unwrap(), live);
    assert_eq!(take(&setup, first, signing_in, &kept_for_signing_in).await.unwrap(), live);
    assert_eq!(take(&setup, other, adding, &kept_for_other).await.unwrap(), live);
}

#[tokio::test]
async fn a_challenge_is_expired_from_its_life_on_and_taking_it_then_spends_it() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let adding = database::queries::admin_passkey_challenges::Ceremony::AddPasskey;
    let life = database::queries::admin_passkey_challenges::LIFE;
    let micro = std::time::Duration::from_micros(1);
    let ok = begin(&setup, first, adding).await.unwrap();
    let late = begin(&setup, other, adding).await.unwrap();

    setup.pass(life.checked_sub(micro).unwrap());
    let taken = take(&setup, first, adding, &ok).await.unwrap();
    setup.pass(micro);
    let expired = take(&setup, other, adding, &late).await.unwrap();

    assert_eq!(life, std::time::Duration::from_mins(5));
    assert_eq!(taken, database::queries::admin_passkey_challenges::Taken::Live);
    assert_eq!(expired, database::queries::admin_passkey_challenges::Taken::Expired);
    let again = take(&setup, other, adding, &late).await.unwrap();
    assert_eq!(again, database::queries::admin_passkey_challenges::Taken::Missing);
}

#[tokio::test]
async fn the_expired_challenges_are_deleted_oldest_first_at_most_the_rows_asked() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let adding = database::queries::admin_passkey_challenges::Ceremony::AddPasskey;
    let ceremonies = [
        adding,
        database::queries::admin_passkey_challenges::Ceremony::SignIn,
        database::queries::admin_passkey_challenges::Ceremony::StepUp,
    ];
    let mut begun = Vec::new();
    for ceremony in ceremonies {
        begun.push((ceremony, begin(&setup, first, ceremony).await.unwrap()));
        setup.pass(std::time::Duration::from_secs(1));
    }
    let fresh = begin(&setup, other, adding).await.unwrap();
    let second = std::time::Duration::from_secs(1);
    setup.pass(database::queries::admin_passkey_challenges::LIFE.checked_sub(second).unwrap());
    let two = std::num::NonZeroU16::new(2).unwrap();

    let expire = async |rows_max| {
        let expired = setup.database.write(async move |connection| {
            database::queries::admin_passkey_challenges::expire(connection, rows_max).await
        });
        expired.await.unwrap()
    };
    let runs = [expire(two).await, expire(two).await, expire(two).await];

    assert_eq!(runs, [2, 1, 0]);
    for (ceremony, spent) in &begun {
        let taken = take(&setup, first, *ceremony, spent).await.unwrap();
        assert_eq!(taken, database::queries::admin_passkey_challenges::Taken::Missing);
    }
    let taken = take(&setup, other, adding, &fresh).await.unwrap();
    assert_eq!(taken, database::queries::admin_passkey_challenges::Taken::Live);
}

#[tokio::test]
async fn an_admin_deactivated_with_pending_challenges_loses_them_and_another_keeps_its_own() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let adding = database::queries::admin_passkey_challenges::Ceremony::AddPasskey;
    let ceremonies = [
        adding,
        database::queries::admin_passkey_challenges::Ceremony::SignIn,
        database::queries::admin_passkey_challenges::Ceremony::StepUp,
    ];
    let mut begun = Vec::new();
    for ceremony in ceremonies {
        begun.push((ceremony, begin(&setup, first, ceremony).await.unwrap()));
    }
    let kept = begin(&setup, other, adding).await.unwrap();

    let deactivated = setup.database.write(async move |connection| {
        database::queries::admin_users::deactivate(connection, first).await
    });
    deactivated.await.unwrap();

    let found = setup.database.read(async move |connection| {
        database::queries::admin_users::find(connection, first).await
    });
    assert!(found.await.unwrap().deactivated_at.is_some(), "the admin is deactivated");
    for (ceremony, gone) in &begun {
        let taken = take(&setup, first, *ceremony, gone).await.unwrap();
        assert_eq!(taken, database::queries::admin_passkey_challenges::Taken::Missing);
    }
    let taken = take(&setup, other, adding, &kept).await.unwrap();
    assert_eq!(taken, database::queries::admin_passkey_challenges::Taken::Live);
}

#[tokio::test]
async fn a_live_passkey_is_listed_found_by_name_or_credential_and_holds_it_until_removed() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let (laptop, phone) = (credential(), credential());

    let laptop_id = add(&setup, first, "Laptop", &laptop).await.unwrap();
    let phone_id = add(&setup, first, "Phone", &phone).await.unwrap();

    let listed = live(&setup, first).await.unwrap();
    let listed: Vec<_> = listed
        .iter()
        .map(|passkey| (passkey.id, &*passkey.name, passkey.credential_id.clone()))
        .collect();
    assert_eq!(
        listed,
        [(laptop_id, "Laptop", laptop.id.clone()), (phone_id, "Phone", phone.id.clone())]
    );
    assert_eq!(live(&setup, other).await.unwrap(), []);
    assert_eq!(found(&setup, first, "Laptop").await.unwrap(), Some(laptop_id));
    assert_eq!(found(&setup, first, "laptop").await.unwrap(), None);
    assert_eq!(found(&setup, other, "Laptop").await.unwrap(), None);
    assert_eq!(found_by_credential(&setup, first, &laptop.id).await.unwrap(), Some(laptop_id));
    assert_eq!(found_by_credential(&setup, other, &laptop.id).await.unwrap(), None);
    assert_eq!(found_by_credential(&setup, first, &credential().id).await.unwrap(), None);
    assert!(taken(&setup, &laptop.id).await.unwrap());
    assert!(!taken(&setup, &credential().id).await.unwrap());
    remove(&setup, first, laptop_id).await.unwrap();
    let listed = live(&setup, first).await.unwrap();
    assert_eq!(listed.iter().map(|passkey| passkey.id).collect::<Vec<_>>(), [phone_id]);
    assert_eq!(found(&setup, first, "Laptop").await.unwrap(), None);
    assert_eq!(found_by_credential(&setup, first, &laptop.id).await.unwrap(), None);
    assert!(!taken(&setup, &laptop.id).await.unwrap());
    let twice = remove(&setup, first, laptop_id).await.unwrap_err();
    assert!(matches!(twice, database::Error::RowCount { .. }), "{twice:?}");
    let again = add(&setup, first, "Laptop", &laptop).await.unwrap();
    assert_eq!(found(&setup, first, "Laptop").await.unwrap(), Some(again));
}

#[tokio::test]
async fn a_credential_is_one_admin_s_and_a_name_one_live_passkey_s() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let laptop = credential();
    add(&setup, first, "Laptop", &laptop).await.unwrap();

    let same_credential = add(&setup, other, "Laptop", &laptop).await.unwrap_err();
    let same_name = add(&setup, first, "Laptop", &credential()).await.unwrap_err();

    let credential_unique = "admin_user_passkeys_credential_id_unique";
    assert!(unique(&same_credential, credential_unique), "{same_credential:?}");
    let name_unique = "admin_user_passkeys_name_unique_among_live";
    assert!(unique(&same_name, name_unique), "{same_name:?}");
    add(&setup, other, "Laptop", &credential()).await.unwrap();
}

#[test]
fn a_name_is_1_to_64_characters_with_no_nul() {
    let taken =
        |text: &str| database::queries::admin_user_passkeys::Name::try_from(text.to_owned());
    let at_most = "é".repeat(database::queries::admin_user_passkeys::NAME_CHARACTERS_MAX);

    for text in ["a", " ", "YubiKey 5C", at_most.as_str()] {
        assert_eq!(taken(text).as_deref().ok(), Some(text), "{text:?}");
    }
    assert_eq!(taken(""), Err(database::queries::admin_user_passkeys::NotAName::Empty));
    assert_eq!(taken("a\0"), Err(database::queries::admin_user_passkeys::NotAName::HasNul));
    let past = format!("{at_most}a");
    assert_eq!(taken(&past), Err(database::queries::admin_user_passkeys::NotAName::TooLong(65)));
    let texts = [
        database::queries::admin_user_passkeys::NotAName::Empty,
        database::queries::admin_user_passkeys::NotAName::HasNul,
        database::queries::admin_user_passkeys::NotAName::TooLong(65),
    ]
    .map(|error| error.to_string());
    assert_eq!(
        texts,
        [
            "a passkey's name is not empty",
            "a passkey's name holds no NUL character",
            "a passkey's name is at most 64 characters, where 65 were given",
        ]
    );
    assert_eq!(database::queries::admin_user_passkeys::NAME_CHARACTERS_MAX, 64);
    assert_eq!(database::queries::admin_user_passkeys::LIVE_MAX, 10);
}
