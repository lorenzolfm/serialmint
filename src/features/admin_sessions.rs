use base64::Engine as _;

pub const TOKEN_TEXT_BYTES: usize = 43;

const _: () =
    assert!(TOKEN_TEXT_BYTES == (database::queries::admin_sessions::TOKEN_BYTES * 4).div_ceil(3));

type TokenBytes = [u8; database::queries::admin_sessions::TOKEN_BYTES];

pub struct Token(Box<zeroize::Zeroizing<TokenBytes>>);

impl zeroize::ZeroizeOnDrop for Token {}

const _: fn(&Token) = |token| wipes(&*token.0);
const _: () = assert!(size_of::<Token>() == size_of::<usize>());

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAToken;

impl std::fmt::Display for NotAToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a session token is {TOKEN_TEXT_BYTES} characters of unpadded base64url")
    }
}

impl std::error::Error for NotAToken {}

impl Token {
    fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = Box::new(zeroize::Zeroizing::new([0; _]));
        getrandom::fill(&mut **bytes)?;
        Ok(Self(bytes))
    }

    pub fn from_text(text: &str) -> Result<Self, NotAToken> {
        if text.len() != TOKEN_TEXT_BYTES {
            return Err(NotAToken);
        }
        let mut bytes = Box::new(zeroize::Zeroizing::new([0; _]));
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode_slice(text, &mut **bytes)
            .map_err(|_| NotAToken)?;
        assert_eq!(
            decoded,
            database::queries::admin_sessions::TOKEN_BYTES,
            "a token's text is whole"
        );
        Ok(Self(bytes))
    }

    #[must_use]
    pub fn to_text(&self) -> zeroize::Zeroizing<String> {
        let mut text = zeroize::Zeroizing::new(String::with_capacity(TOKEN_TEXT_BYTES));
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode_string(self.0.as_slice(), &mut text);
        assert_eq!(text.len(), TOKEN_TEXT_BYTES);
        assert_eq!(text.capacity(), TOKEN_TEXT_BYTES);
        text
    }

    fn digest(&self) -> database::queries::admin_sessions::TokenDigest {
        database::queries::admin_sessions::TokenDigest::of(&self.0)
    }
}

#[derive(Debug)]
pub enum Error {
    Database(database::Error),
    Busy(password::Busy),
    Hash(password::HashError),
    HashCancelled(tokio::task::JoinError),
    Verify(password::VerifyError),
    NoRandomness(getrandom::Error),
}

impl From<database::Error> for Error {
    fn from(error: database::Error) -> Self {
        Self::Database(error)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => error.fmt(formatter),
            Self::Busy(error) => write!(formatter, "an admin's password wasn't checked: {error}"),
            Self::Hash(error) => write!(formatter, "an admin's password didn't hash: {error}"),
            Self::HashCancelled(error) => {
                write!(formatter, "an admin's password check was cancelled: {error}")
            },
            Self::Verify(error) => write!(formatter, "an admin's password wasn't checked: {error}"),
            Self::NoRandomness(error) => {
                write!(formatter, "the OS's RNG gave no session token: {error}")
            },
        }
    }
}

impl std::error::Error for Error {}

pub struct SignedIn {
    pub token: Token,
    pub password_must_change: bool,
}

pub enum SignInOutcome {
    SignedIn(SignedIn),
    Refused,
}

fn password_must_change(admin: &database::queries::admin_users::Admin) -> bool {
    admin.password.source == database::queries::admin_user_passwords::Source::Issued
}

fn may_sign_in(
    admin: &database::queries::admin_users::Admin,
    now: database::TransactionAt,
) -> bool {
    admin.deactivated_at.is_none() && !admin.is_locked(now)
}

struct Found {
    hash: String,
    may_sign_in: bool,
}

impl Found {
    fn of(admin: &database::queries::admin_users::Admin, now: database::TransactionAt) -> Self {
        Self { hash: admin.password.hash.as_str().to_owned(), may_sign_in: may_sign_in(admin, now) }
    }
}

struct Checked {
    found: Found,
    verified: password::Verified,
}

fn wants_rehash(checked: &Checked) -> bool {
    checked.found.may_sign_in && checked.verified == password::Verified::Matches { rehash: true }
}

fn check(
    slot: password::Slot,
    password: &password::Password,
    found: Option<Found>,
) -> Result<Option<Checked>, password::VerifyError> {
    let Some(found) = found else {
        drop(slot.refuse(password));
        return Ok(None);
    };
    let verified = slot.verify(password, &found.hash)?;
    Ok(Some(Checked { found, verified }))
}

async fn count_failure(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::Admin,
) -> Result<(), database::Error> {
    let failure = database::queries::admin_users::Failure::after(admin, connection.now());
    database::queries::admin_users::record_failure(connection, &failure).await
}

pub async fn sign_in(
    database: &database::Database,
    hasher: &password::Hasher,
    indexes: &blind_index::Indexes,
    email: &crate::features::admins::Email,
    password: password::Password,
) -> Result<SignInOutcome, Error> {
    let slot = hasher.slot().map_err(Error::Busy)?;
    let tag = || database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let read_tag = tag();
    let found = database
        .read(async move |connection| {
            let admin =
                database::queries::admin_users::find_by_email_blind_index(connection, &read_tag)
                    .await?;
            let now = connection.now();
            Ok(admin.map(|admin| Found::of(&admin, now)))
        })
        .await?;
    let (password, checked) = crate::features::admins::off_the_workers(move || {
        let checked = check(slot, &password, found);
        (password, checked)
    })
    .await
    .map_err(hash_cancelled)?;
    let checked = checked.map_err(Error::Verify)?;
    let rehashed = if checked.as_ref().is_some_and(wants_rehash) {
        rehash(hasher, password).await?
    } else {
        None
    };
    let token = Token::generate().map_err(Error::NoRandomness)?;
    let digest = token.digest();
    let write_tag = tag();
    let signed_in = database.write(async move |connection| {
        record_sign_in(connection, &write_tag, checked.as_ref(), rehashed.as_ref(), &digest).await
    });
    let Some(password_must_change) = signed_in.await? else {
        return Ok(SignInOutcome::Refused);
    };
    Ok(SignInOutcome::SignedIn(SignedIn { token, password_must_change }))
}

async fn record_sign_in(
    connection: &mut database::WriteConnection<'_>,
    tag: &database::queries::admin_users::EmailBlindIndex,
    checked: Option<&Checked>,
    rehashed: Option<&password::Hash>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<Option<bool>, database::Error> {
    let admin = database::queries::admin_users::find_by_email_blind_index(connection, tag).await?;
    let (Some(admin), Some(checked)) = (admin, checked) else {
        return Ok(None);
    };
    if rehashed.is_some() {
        assert!(wants_rehash(checked), "a hash is made again only for a weaker one");
    }
    let unchanged = admin.password.hash.as_str() == checked.found.hash;
    if may_sign_in(&admin, connection.now()) && unchanged {
        match checked.verified {
            password::Verified::Wrong => {
                count_failure(connection, &admin).await?;
                Ok(None)
            },
            password::Verified::Matches { .. } => {
                open_session(connection, &admin, rehashed, digest).await.map(Some)
            },
        }
    } else {
        Ok(None)
    }
}

async fn open_session(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::Admin,
    rehashed: Option<&password::Hash>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<bool, database::Error> {
    database::queries::admin_users::record_success(connection, admin.id).await?;
    if let Some(hash) = rehashed {
        database::queries::admin_user_passwords::rehash(connection, admin.id, hash).await?;
    }
    let replaced = database::queries::admin_sessions::End::Replaced;
    database::queries::admin_sessions::end_of(connection, admin.id, replaced).await?;
    database::queries::admin_sessions::create(connection, admin.id, digest).await?;
    Ok(password_must_change(admin))
}

async fn rehash(
    hasher: &password::Hasher,
    password: password::Password,
) -> Result<Option<password::Hash>, Error> {
    let Ok(slot) = hasher.slot() else {
        return Ok(None);
    };
    let made = crate::features::admins::off_the_workers(move || slot.hash(&password))
        .await
        .map_err(hash_cancelled)?;
    made.map(Some).map_err(Error::Hash)
}

async fn hash_chosen(
    hasher: &password::Hasher,
    password: password::Chosen,
) -> Result<password::Hash, Error> {
    let slot = hasher.slot().map_err(Error::Busy)?;
    let made = crate::features::admins::off_the_workers(move || slot.hash(&password))
        .await
        .map_err(hash_cancelled)?;
    made.map_err(Error::Hash)
}

fn hash_cancelled(error: crate::features::admins::Cancelled) -> Error {
    Error::HashCancelled(error.0)
}

#[derive(Debug)]
pub struct FullSession {
    public_id: database::types::Uuidv7,
}

impl FullSession {
    #[must_use]
    pub const fn public_id(&self) -> database::types::Uuidv7 {
        self.public_id
    }
}

#[derive(Debug)]
pub enum Authenticated {
    Full(FullSession),
    MustChangePassword,
}

impl Authenticated {
    fn of(
        session: &database::queries::admin_sessions::Session,
        admin: &database::queries::admin_users::Admin,
    ) -> Self {
        assert_eq!(session.admin_user_id, admin.id, "a session is its admin's");
        if password_must_change(admin) {
            Self::MustChangePassword
        } else {
            Self::Full(FullSession { public_id: admin.public_id })
        }
    }
}

enum Lookup {
    NoSession,
    Ends(database::types::AdminSessionId, database::queries::admin_sessions::End),
    Open {
        session: database::queries::admin_sessions::Session,
        admin: database::queries::admin_users::Admin,
    },
}

async fn look_up(
    connection: &mut database::ReadConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<Lookup, database::Error> {
    let Some(session) =
        database::queries::admin_sessions::find_by_token(connection, digest).await?
    else {
        return Ok(Lookup::NoSession);
    };
    if let Some(end) = session.timed_out(connection.now()) {
        return Ok(Lookup::Ends(session.id, end));
    }
    let admin = database::queries::admin_users::find(connection, session.admin_user_id).await?;
    assert!(admin.deactivated_at.is_none(), "an open session's admin is active");
    Ok(Lookup::Open { session, admin })
}

async fn authenticated(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<
    Option<(database::queries::admin_sessions::Session, database::queries::admin_users::Admin)>,
    database::Error,
> {
    match look_up(connection, digest).await? {
        Lookup::NoSession => Ok(None),
        Lookup::Ends(session_id, end) => {
            database::queries::admin_sessions::end(connection, session_id, end).await?;
            Ok(None)
        },
        Lookup::Open { session, admin } => {
            if session.last_seen_due(connection.now()) {
                database::queries::admin_sessions::touch(connection, session.id).await?;
            }
            Ok(Some((session, admin)))
        },
    }
}

enum Answer {
    Read(Option<Authenticated>),
    Write,
}

pub async fn authenticate(
    database: &database::Database,
    token: &Token,
) -> Result<Option<Authenticated>, Error> {
    let digest = token.digest();
    let answer = database.read(async move |connection| {
        let answer = match look_up(connection, &digest).await? {
            Lookup::NoSession => Answer::Read(None),
            Lookup::Ends(..) => Answer::Write,
            Lookup::Open { session, admin } => {
                if session.last_seen_due(connection.now()) {
                    Answer::Write
                } else {
                    Answer::Read(Some(Authenticated::of(&session, &admin)))
                }
            },
        };
        Ok(answer)
    });
    match answer.await? {
        Answer::Read(authenticated) => Ok(authenticated),
        Answer::Write => {
            let digest = token.digest();
            let written = database.write(async move |connection| {
                let found = authenticated(connection, &digest).await?;
                Ok(found.map(|(session, admin)| Authenticated::of(&session, &admin)))
            });
            Ok(written.await?)
        },
    }
}

pub async fn sign_out(database: &database::Database, token: &Token) -> Result<bool, Error> {
    let digest = token.digest();
    let signed_out = database.write(async move |connection| {
        let Some((session, _)) = authenticated(connection, &digest).await? else {
            return Ok(false);
        };
        let end = database::queries::admin_sessions::End::SignedOut;
        database::queries::admin_sessions::end(connection, session.id, end).await?;
        Ok(true)
    });
    Ok(signed_out.await?)
}

pub enum ChangePasswordOutcome {
    Changed,
    NoSession,
    WrongPassword,
    SamePassword,
    LockedOut,
    ChangedMeanwhile,
}

enum Change {
    WrongCurrent,
    To(password::Hash),
}

pub async fn change_password(
    database: &database::Database,
    hasher: &password::Hasher,
    token: &Token,
    current: password::Password,
    new: password::Chosen,
) -> Result<ChangePasswordOutcome, Error> {
    if new.is(&current) {
        return Ok(ChangePasswordOutcome::SamePassword);
    }
    let slot = hasher.slot().map_err(Error::Busy)?;
    let digest = token.digest();
    let found = database.write(async move |connection| {
        let found = authenticated(connection, &digest).await?;
        let now = connection.now();
        Ok(found.map(|(_, admin)| Found::of(&admin, now)))
    });
    let Some(found) = found.await? else {
        return Ok(ChangePasswordOutcome::NoSession);
    };
    if !found.may_sign_in {
        return Ok(ChangePasswordOutcome::LockedOut);
    }
    let (found, verified) = crate::features::admins::off_the_workers(move || {
        let verified = slot.verify(&current, &found.hash);
        (found, verified)
    })
    .await
    .map_err(hash_cancelled)?;
    let change = match verified.map_err(Error::Verify)? {
        password::Verified::Matches { .. } => Change::To(hash_chosen(hasher, new).await?),
        password::Verified::Wrong => Change::WrongCurrent,
    };
    let digest = token.digest();
    let changed = database.write(async move |connection| {
        record_change(connection, &digest, &found.hash, &change).await
    });
    Ok(changed.await?)
}

async fn record_change(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    hash_read: &str,
    change: &Change,
) -> Result<ChangePasswordOutcome, database::Error> {
    let Some((_, admin)) = authenticated(connection, digest).await? else {
        return Ok(ChangePasswordOutcome::NoSession);
    };
    if admin.is_locked(connection.now()) {
        return Ok(ChangePasswordOutcome::LockedOut);
    }
    let unchanged = admin.password.hash.as_str() == hash_read;
    if unchanged {
        match change {
            Change::WrongCurrent => {
                count_failure(connection, &admin).await?;
                Ok(ChangePasswordOutcome::WrongPassword)
            },
            Change::To(hash) => {
                database::queries::admin_users::record_success(connection, admin.id).await?;
                database::queries::admin_user_passwords::choose(connection, admin.id, hash).await?;
                Ok(ChangePasswordOutcome::Changed)
            },
        }
    } else {
        Ok(ChangePasswordOutcome::ChangedMeanwhile)
    }
}

pub enum DeactivateOutcome {
    Deactivated,
    NotFound,
    AlreadyDeactivated,
}

pub async fn deactivate(
    database: &database::Database,
    indexes: &blind_index::Indexes,
    email: &crate::features::admins::Email,
) -> Result<DeactivateOutcome, Error> {
    let tag = database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let deactivated = database.write(async move |connection| {
        let Some(admin) =
            database::queries::admin_users::find_by_email_blind_index(connection, &tag).await?
        else {
            return Ok(DeactivateOutcome::NotFound);
        };
        if admin.deactivated_at.is_some() {
            return Ok(DeactivateOutcome::AlreadyDeactivated);
        }
        database::queries::admin_users::deactivate(connection, admin.id).await?;
        Ok(DeactivateOutcome::Deactivated)
    });
    Ok(deactivated.await?)
}

#[cfg(test)]
mod tests {
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    const EMAIL: &str = "admin@example.com";

    fn start() -> time::OffsetDateTime {
        time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000).unwrap()
    }

    struct Setup {
        _test_database: database::testing::TestDatabase,
        database: database::Database,
        client: tokio_postgres::Client,
        clock: std::sync::Arc<std::sync::Mutex<time::OffsetDateTime>>,
        hasher: password::Hasher,
        password: password::Password,
    }

    impl Setup {
        fn pass(&self, by: std::time::Duration) {
            let mut now = self.clock.lock().unwrap();
            *now += by;
        }

        async fn sign_in(&self, password: &str) -> crate::features::admin_sessions::SignInOutcome {
            self.sign_in_as(EMAIL, password).await.unwrap()
        }

        async fn sign_in_as(
            &self,
            email: &str,
            password: &str,
        ) -> Result<
            crate::features::admin_sessions::SignInOutcome,
            crate::features::admin_sessions::Error,
        > {
            let email = crate::features::admins::Email::try_from(email.to_owned()).unwrap();
            let password = password::Password::try_from(password.to_owned()).unwrap();
            let indexes = blind_index::testing::indexes();
            crate::features::admin_sessions::sign_in(
                &self.database,
                &self.hasher,
                &indexes,
                &email,
                password,
            )
            .await
        }

        async fn signed_in(&self, password: &str) -> crate::features::admin_sessions::SignedIn {
            match self.sign_in(password).await {
                crate::features::admin_sessions::SignInOutcome::SignedIn(signed_in) => signed_in,
                crate::features::admin_sessions::SignInOutcome::Refused => panic!("refused"),
            }
        }

        async fn refused(&self, password: &str) -> bool {
            matches!(
                self.sign_in(password).await,
                crate::features::admin_sessions::SignInOutcome::Refused
            )
        }

        async fn authenticated(
            &self,
            token: &crate::features::admin_sessions::Token,
        ) -> Option<crate::features::admin_sessions::Authenticated> {
            crate::features::admin_sessions::authenticate(&self.database, token).await.unwrap()
        }

        async fn change(
            &self,
            token: &crate::features::admin_sessions::Token,
            current: &str,
            new: &str,
        ) -> crate::features::admin_sessions::ChangePasswordOutcome {
            crate::features::admin_sessions::change_password(
                &self.database,
                &self.hasher,
                token,
                password::Password::try_from(current.to_owned()).unwrap(),
                password::Password::chosen(new.to_owned()).unwrap(),
            )
            .await
            .unwrap()
        }

        async fn row(&self) -> (i32, Option<i64>, String) {
            let select = "SELECT failed_sign_ins::int4, \
                            (extract(epoch FROM locked_until) * 1000000)::int8, \
                            password_hash::text \
                          FROM admin_users JOIN admin_user_passwords ON admin_user_id = id";
            let row = self.client.query_one(select, &[]).await.unwrap();
            (row.get(0), row.get(1), row.get(2))
        }

        async fn sessions(&self) -> Vec<String> {
            let ends = "SELECT coalesce(ended_by::text, 'open') FROM admin_sessions ORDER BY id";
            let rows = self.client.query(ends, &[]).await.unwrap();
            rows.iter().map(|row| row.get(0)).collect()
        }
    }

    async fn setup() -> Setup {
        let test_database = database::testing::test_database().await;
        let clock = std::sync::Arc::new(std::sync::Mutex::new(start()));
        let read = std::sync::Arc::clone(&clock);
        let database = database::Database::build_with_clock(
            test_database.url(),
            std::num::NonZeroUsize::MIN,
            CONNECTION_WAIT_MAX,
            std::sync::Arc::new(move || *read.lock().unwrap()),
        )
        .unwrap();
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let email = crate::features::admins::Email::try_from(EMAIL.to_owned()).unwrap();
        let prepared =
            crate::features::admins::prepare(&database, &hasher, &cipher, &indexes, &email).await;
        let crate::features::admins::PrepareOutcome::Prepared(prepared) = prepared.unwrap() else {
            panic!("the email is taken");
        };
        let password =
            password::Password::try_from(prepared.password().expose().to_owned()).unwrap();
        let host =
            database::queries::admin_users::Host::try_from("scaffold-7d9f8b6c4-x2k8q".to_owned())
                .unwrap();
        crate::features::admins::create(&database, prepared, &host).await.unwrap();
        Setup { _test_database: test_database, database, client, clock, hasher, password }
    }

    const NEW: &str = "correct horse battery staple";

    fn micros(at: time::OffsetDateTime) -> i64 {
        i64::try_from(at.unix_timestamp_nanos() / 1000).unwrap()
    }

    #[tokio::test]
    async fn the_admin_s_password_signs_in_to_a_session_whose_token_is_stored_as_its_digest() {
        let setup = setup().await;

        let signed_in = setup.signed_in(setup.password.expose()).await;

        assert!(signed_in.password_must_change);
        let row = setup.client.query_one("SELECT token_sha256::bytea FROM admin_sessions", &[]);
        let stored: Vec<u8> = row.await.unwrap().get(0);
        let token = signed_in.token.to_text();
        let raw = crate::features::admin_sessions::Token::from_text(&token).unwrap();
        assert_eq!(stored.len(), 32);
        assert!(!stored.windows(32).any(|window| window == raw.0.as_slice()));
        let digest = <sha2::Sha256 as sha2::Digest>::digest(raw.0.as_slice());
        assert_eq!(stored, digest.as_slice());
        let authenticated = setup.authenticated(&signed_in.token).await.unwrap();
        assert!(matches!(
            authenticated,
            crate::features::admin_sessions::Authenticated::MustChangePassword
        ));
    }

    #[tokio::test]
    async fn an_unknown_email_and_a_wrong_password_are_refused_alike_and_each_takes_the_hasher() {
        let setup = setup().await;

        assert!(setup.refused("not the password").await);
        let unknown = setup.sign_in_as("other@example.com", setup.password.expose()).await;
        assert!(matches!(unknown, Ok(crate::features::admin_sessions::SignInOutcome::Refused)));
        let held = setup.hasher.slot().unwrap();
        for email in [EMAIL, "other@example.com"] {
            let busy = setup.sign_in_as(email, "not the password").await;
            assert!(
                matches!(busy, Err(crate::features::admin_sessions::Error::Busy(password::Busy))),
                "{email}"
            );
        }
        drop(held);
        assert_eq!(setup.row().await.0, 1);
        assert_eq!(setup.sessions().await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn the_fifth_failure_locks_the_admin_out_with_its_password_too_until_the_lockout_ends() {
        let setup = setup().await;
        for failed in 1..=4 {
            assert!(setup.refused("not the password").await);
            assert_eq!(setup.row().await.0, failed);
            assert_eq!(setup.row().await.1, None);
        }

        assert!(setup.refused("not the password").await);

        let (failed, locked_until, _) = setup.row().await;
        let until = micros(start() + std::time::Duration::from_mins(1));
        assert_eq!((failed, locked_until), (5, Some(until)));
        assert!(setup.refused(setup.password.expose()).await);
        assert!(setup.refused("not the password").await);
        assert_eq!(setup.row().await.0, 5);
        setup.pass(std::time::Duration::from_mins(1) - std::time::Duration::from_micros(1));
        assert!(setup.refused(setup.password.expose()).await);
        setup.pass(std::time::Duration::from_micros(1));
        setup.signed_in(setup.password.expose()).await;
        assert_eq!(setup.row().await.0, 0);
        assert_eq!(setup.row().await.1, None);
    }

    #[tokio::test]
    async fn each_failure_past_the_fifth_locks_the_admin_out_for_twice_as_long() {
        let setup = setup().await;
        for _ in 1..=5 {
            assert!(setup.refused("not the password").await);
        }
        let mut lockout = std::time::Duration::from_mins(1);
        for failed in 6..=12 {
            setup.pass(lockout);
            lockout = (lockout * 2).min(std::time::Duration::from_hours(1));

            assert!(setup.refused("not the password").await);

            let now = *setup.clock.lock().unwrap();
            assert_eq!(setup.row().await.0, failed);
            assert_eq!(setup.row().await.1, Some(micros(now + lockout)), "{failed}");
        }
    }

    #[tokio::test]
    async fn a_session_ends_after_30_minutes_idle_or_8_hours_after_sign_in() {
        let setup = setup().await;
        let idle = setup.signed_in(setup.password.expose()).await.token;

        setup.pass(std::time::Duration::from_mins(30) - std::time::Duration::from_micros(1));
        assert!(setup.authenticated(&idle).await.is_some());
        setup.pass(std::time::Duration::from_mins(30) - std::time::Duration::from_micros(1));
        assert!(setup.authenticated(&idle).await.is_some());
        setup.pass(std::time::Duration::from_mins(30));
        assert!(setup.authenticated(&idle).await.is_none());
        assert_eq!(setup.sessions().await, ["idle"]);

        let busy = setup.signed_in(setup.password.expose()).await.token;
        for _ in 0..(8 * 60 / 10 - 1) {
            setup.pass(std::time::Duration::from_mins(10));
            assert!(setup.authenticated(&busy).await.is_some());
        }
        setup.pass(std::time::Duration::from_mins(10) - std::time::Duration::from_micros(1));
        assert!(setup.authenticated(&busy).await.is_some());
        setup.pass(std::time::Duration::from_micros(1));
        assert!(setup.authenticated(&busy).await.is_none());
        assert_eq!(setup.sessions().await, ["idle", "expired"]);
    }

    #[tokio::test]
    async fn a_sign_in_ends_the_admin_s_session_and_a_refused_one_leaves_it() {
        let setup = setup().await;
        let before = setup.signed_in(setup.password.expose()).await.token;

        let after = setup.signed_in(setup.password.expose()).await.token;

        assert_eq!(setup.sessions().await, ["replaced", "open"]);
        assert!(setup.authenticated(&before).await.is_none());
        assert!(setup.authenticated(&after).await.is_some());
        assert!(setup.refused("not the password").await);
        assert!(setup.authenticated(&after).await.is_some());
    }

    #[tokio::test]
    async fn a_sign_in_ends_a_session_that_timed_out_unseen_for_its_timeout() {
        let setup = setup().await;
        setup.signed_in(setup.password.expose()).await;
        setup.pass(database::queries::admin_sessions::IDLE_MAX);

        setup.signed_in(setup.password.expose()).await;

        assert_eq!(setup.sessions().await, ["idle", "open"]);
        setup.pass(database::queries::admin_sessions::LIFE_MAX);
        setup.signed_in(setup.password.expose()).await;
        assert_eq!(setup.sessions().await, ["idle", "expired", "open"]);
    }

    #[test]
    fn a_weaker_hash_is_hashed_again_only_where_the_admin_read_may_sign_in() {
        let wants = |verified, may_sign_in| {
            let found = crate::features::admin_sessions::Found { hash: String::new(), may_sign_in };
            let checked = crate::features::admin_sessions::Checked { found, verified };
            crate::features::admin_sessions::wants_rehash(&checked)
        };
        let weaker = || password::Verified::Matches { rehash: true };

        assert!(wants(weaker(), true));
        assert!(!wants(weaker(), false));
        let others = || [password::Verified::Matches { rehash: false }, password::Verified::Wrong];
        for (verified, again) in others().into_iter().zip(others()) {
            assert!(!wants(verified, true), "{again:?}");
            assert!(!wants(again, false));
        }
    }

    async fn last_seen(setup: &Setup) -> i64 {
        let select =
            "SELECT (extract(epoch FROM last_seen_at) * 1000000)::int8 FROM admin_sessions";
        setup.client.query_one(select, &[]).await.unwrap().get(0)
    }

    #[tokio::test]
    async fn a_request_moves_last_seen_at_only_once_a_minute_has_passed_since_it_last_did() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        let step = database::queries::admin_sessions::LAST_SEEN_STEP;

        setup.pass(step.checked_sub(std::time::Duration::from_micros(1)).unwrap());
        assert!(setup.authenticated(&token).await.is_some());
        assert_eq!(last_seen(&setup).await, micros(start()));
        setup.pass(std::time::Duration::from_micros(1));
        assert!(setup.authenticated(&token).await.is_some());
        assert_eq!(last_seen(&setup).await, micros(start() + step));

        setup.pass(database::queries::admin_sessions::IDLE_MAX);

        assert!(setup.authenticated(&token).await.is_none());
        assert_eq!(setup.sessions().await, ["idle"]);
    }

    #[tokio::test]
    async fn a_signed_out_session_is_refused() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;

        assert!(crate::features::admin_sessions::sign_out(&setup.database, &token).await.unwrap());

        assert!(setup.authenticated(&token).await.is_none());
        assert!(!crate::features::admin_sessions::sign_out(&setup.database, &token).await.unwrap());
        assert_eq!(setup.sessions().await, ["signed_out"]);
    }

    #[tokio::test]
    async fn a_password_change_needs_the_current_one_and_keeps_its_session() {
        let setup = setup().await;
        let current = setup.signed_in(setup.password.expose()).await.token;

        let wrong = setup.change(&current, "not the password", NEW).await;
        assert!(matches!(
            wrong,
            crate::features::admin_sessions::ChangePasswordOutcome::WrongPassword
        ));
        assert_eq!(setup.row().await.0, 1);
        let same = setup.change(&current, setup.password.expose(), setup.password.expose()).await;
        assert!(matches!(
            same,
            crate::features::admin_sessions::ChangePasswordOutcome::SamePassword
        ));
        setup.pass(std::time::Duration::from_secs(1));

        let changed = setup.change(&current, setup.password.expose(), NEW).await;

        assert!(matches!(changed, crate::features::admin_sessions::ChangePasswordOutcome::Changed));
        assert_eq!(setup.row().await.0, 0);
        let kept = setup.authenticated(&current).await.unwrap();
        assert!(matches!(kept, crate::features::admin_sessions::Authenticated::Full(_)));
        assert!(setup.refused(setup.password.expose()).await);
        assert!(!setup.signed_in(NEW).await.password_must_change);
        let row = setup.client.query_one(
            "SELECT source::text, set_at - created_at = INTERVAL '1 second' \
             FROM admin_users JOIN admin_user_passwords ON admin_user_id = id",
            &[],
        );
        let row = row.await.unwrap();
        assert_eq!((row.get::<_, String>(0), row.get::<_, bool>(1)), ("chosen".to_owned(), true));
    }

    #[tokio::test]
    async fn wrong_current_passwords_lock_the_admin_out_and_a_change_then_is_refused() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        for _ in 1..=5 {
            let wrong = setup.change(&token, "not the password", NEW).await;
            assert!(matches!(
                wrong,
                crate::features::admin_sessions::ChangePasswordOutcome::WrongPassword
            ));
        }
        let (failed, locked_until, hash) = setup.row().await;
        let until = micros(start() + std::time::Duration::from_mins(1));
        assert_eq!((failed, locked_until), (5, Some(until)));

        let refused = setup.change(&token, setup.password.expose(), NEW).await;

        assert!(matches!(
            refused,
            crate::features::admin_sessions::ChangePasswordOutcome::LockedOut
        ));
        assert_eq!(setup.row().await, (5, Some(until), hash));
        assert!(matches!(
            setup.authenticated(&token).await.unwrap(),
            crate::features::admin_sessions::Authenticated::MustChangePassword
        ));
    }

    #[tokio::test]
    async fn a_password_change_checked_against_a_hash_since_replaced_changes_nothing() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        let before = setup.row().await;
        let hash = setup.hasher.slot().unwrap().hash(&password::Password::generate().unwrap());
        let change = crate::features::admin_sessions::Change::To(hash.unwrap());
        let digest = token.digest();

        let recorded = setup.database.write(async |connection| {
            let read = "$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHQ$aGFzaA";
            crate::features::admin_sessions::record_change(connection, &digest, read, &change).await
        });

        assert!(matches!(
            recorded.await.unwrap(),
            crate::features::admin_sessions::ChangePasswordOutcome::ChangedMeanwhile
        ));
        assert_eq!(setup.row().await, before);
    }

    #[tokio::test]
    async fn a_password_change_on_no_session_changes_nothing() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        crate::features::admin_sessions::sign_out(&setup.database, &token).await.unwrap();
        let hash = setup.row().await.2;

        let refused = setup.change(&token, setup.password.expose(), NEW).await;

        assert!(matches!(
            refused,
            crate::features::admin_sessions::ChangePasswordOutcome::NoSession
        ));
        assert_eq!(setup.row().await.2, hash);
    }

    #[tokio::test]
    async fn a_deactivated_admin_has_no_session_and_signs_in_no_more() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        let indexes = blind_index::testing::indexes();
        let deactivate = async |email: &str| {
            let email = crate::features::admins::Email::try_from(email.to_owned()).unwrap();
            crate::features::admin_sessions::deactivate(&setup.database, &indexes, &email)
                .await
                .unwrap()
        };

        let deactivated = deactivate("Admin@Example.com").await;

        assert!(matches!(
            deactivated,
            crate::features::admin_sessions::DeactivateOutcome::Deactivated
        ));
        assert_eq!(setup.sessions().await, ["deactivated"]);
        assert!(setup.authenticated(&token).await.is_none());
        let other = "SELECT deactivated_at = ended_at FROM admin_users, admin_sessions";
        assert!(setup.client.query_one(other, &[]).await.unwrap().get::<_, bool>(0));
        assert!(setup.refused(setup.password.expose()).await);
        assert_eq!(setup.row().await.0, 0);
        assert!(matches!(
            deactivate(EMAIL).await,
            crate::features::admin_sessions::DeactivateOutcome::AlreadyDeactivated
        ));
        assert!(matches!(
            deactivate("other@example.com").await,
            crate::features::admin_sessions::DeactivateOutcome::NotFound
        ));
    }

    #[tokio::test]
    async fn a_hash_under_weaker_parameters_is_hashed_again_at_a_sign_in_that_succeeds() {
        let setup = setup().await;
        let parameters = argon2::Params::new(19 * 1024, 2, 1, Some(password::HASH_BYTES)).unwrap();
        let argon2 =
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, parameters);
        let weaker = argon2::PasswordHasher::hash_password_with_salt(
            &argon2,
            setup.password.expose().as_bytes(),
            &[7; password::SALT_BYTES],
        )
        .unwrap()
        .to_string();
        setup
            .client
            .batch_execute("ALTER DOMAIN argon2id_hash DROP CONSTRAINT argon2id_hash_phc")
            .await
            .unwrap();
        let rehashed = "UPDATE admin_user_passwords SET password_hash = $1::text::argon2id_hash";
        setup.client.execute(rehashed, &[&weaker]).await.unwrap();

        setup.signed_in(setup.password.expose()).await;

        let stored = setup.row().await.2;
        assert!(stored.starts_with("$argon2id$v=19$m=65536,t=3,p=4$"), "{stored}");
        let verified = setup.hasher.slot().unwrap().verify(&setup.password, &stored);
        assert_eq!(verified, Ok(password::Verified::Matches { rehash: false }));
        let must_change = setup.signed_in(setup.password.expose()).await.password_must_change;
        assert!(must_change);
    }

    #[test]
    fn a_token_is_43_characters_of_unpadded_base64url_and_nothing_else() {
        let token = crate::features::admin_sessions::Token::generate().unwrap();
        let text = token.to_text();
        assert_eq!(text.len(), crate::features::admin_sessions::TOKEN_TEXT_BYTES);
        let again = crate::features::admin_sessions::Token::from_text(&text).unwrap();
        assert_eq!(again.0.as_slice(), token.0.as_slice());
        assert_ne!(crate::features::admin_sessions::Token::generate().unwrap().to_text(), text);

        let refused = [
            String::new(),
            text[..42].to_owned(),
            format!("{}A", text.as_str()),
            format!("{}=", &text[..42]),
            format!("{}+", &text[..42]),
            format!("{}/", &text[..42]),
            format!("{} ", &text[..42]),
            "A".repeat(42) + "B",
        ];
        for text in refused {
            let refused = crate::features::admin_sessions::Token::from_text(&text).err();
            assert_eq!(refused, Some(crate::features::admin_sessions::NotAToken), "{text}");
        }
        assert_eq!(
            crate::features::admin_sessions::NotAToken.to_string(),
            "a session token is 43 characters of unpadded base64url"
        );
    }
}
