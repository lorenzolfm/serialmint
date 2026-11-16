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

    pub(crate) fn digest(&self) -> database::queries::admin_sessions::TokenDigest {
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
    Generate(totp::GenerateError),
    Seal(seal::SealError),
    Open(seal::OpenError),
    Turn(database::lock::Error),
    NoTurn,
    QueueFull,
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
            Self::Generate(error) => error.fmt(formatter),
            Self::Seal(error) => write!(formatter, "an admin's TOTP secret didn't seal: {error}"),
            Self::Open(error) => write!(formatter, "an admin's sealed value didn't open: {error}"),
            Self::Turn(error) => write!(formatter, "an admin's write took no turn: {error}"),
            Self::NoTurn => write!(
                formatter,
                "an admin's write waited {}s for its turn and got none",
                TURN_WAIT_MAX.as_secs()
            ),
            Self::QueueFull => write!(
                formatter,
                "an admin's write found {TURN_QUEUE_MAX} writes already queued for a turn"
            ),
        }
    }
}

impl std::error::Error for Error {}

pub const TURN_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

pub const TURN_QUEUE_MAX: usize = 16;

const _: () = assert!(TURN_QUEUE_MAX >= 1);
const _: () = assert!(TURN_QUEUE_MAX <= tokio::sync::Semaphore::MAX_PERMITS);

pub struct Turns {
    queue: tokio::sync::Semaphore,
    turns: tokio::sync::Mutex<database::lock::Turns>,
}

impl Turns {
    #[must_use]
    pub fn new(database: &database::Database) -> Self {
        Self {
            queue: tokio::sync::Semaphore::new(TURN_QUEUE_MAX),
            turns: tokio::sync::Mutex::new(database.turns(database::lock::Lock::AdminAuth)),
        }
    }

    pub(crate) async fn write<T, Body>(
        &self,
        database: &database::Database,
        body: Body,
    ) -> Result<T, Error>
    where
        Body: AsyncFn(&mut database::WriteConnection<'_>) -> Result<T, database::Error>,
    {
        let queued = match self.queue.try_acquire() {
            Ok(queued) => queued,
            Err(tokio::sync::TryAcquireError::NoPermits) => return Err(Error::QueueFull),
            Err(tokio::sync::TryAcquireError::Closed) => {
                unreachable!("the queue for an admin's turn is never closed")
            },
        };
        let deadline = tokio::time::Instant::now() + TURN_WAIT_MAX;
        let mut turns = tokio::time::timeout_at(deadline, self.turns.lock())
            .await
            .map_err(|_| Error::NoTurn)?;
        let turn = tokio::time::timeout_at(deadline, turns.take()).await;
        let turn = turn.map_err(|_| Error::NoTurn)?.map_err(Error::Turn)?;
        let written = database.write(body).await;
        if let Err(error) = turn.release().await {
            tracing::warn!(%error, "an admin's turn to write ended with its session");
        }
        drop(turns);
        drop(queued);
        Ok(written?)
    }
}

pub struct SignedIn {
    pub token: Token,
    pub password_must_change: bool,
}

pub enum SignInOutcome {
    SignedIn(SignedIn),
    Refused,
}

pub(crate) fn password_must_change(
    password: &database::queries::admin_user_passwords::Password,
) -> bool {
    password.source == database::queries::admin_user_passwords::Source::Issued
}

struct Found {
    hash: String,
    may_sign_in: bool,
}

impl Found {
    fn of(
        admin: &database::queries::admin_users::Admin,
        locked_until: Option<time::OffsetDateTime>,
        now: database::TransactionAt,
    ) -> Self {
        let gate = database::queries::admin_user_auth_attempts::gate(admin, locked_until, now);
        let open = database::queries::admin_user_auth_attempts::ActiveGate::Open;
        let may_sign_in = gate == database::queries::admin_user_auth_attempts::Gate::Active(open);
        Self { hash: admin.password.hash.as_str().to_owned(), may_sign_in }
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

pub async fn sign_in(
    database: &database::Database,
    turns: &Turns,
    hasher: &password::Hasher,
    cipher: &impl seal::Open,
    indexes: &blind_index::Indexes,
    email: &crate::features::admins::Email,
    password: password::Password,
    offered: crate::features::admin_totp::Offered,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<SignInOutcome, Error> {
    let slot = hasher.slot().map_err(Error::Busy)?;
    let factor = crate::features::admin_totp::Factor::of(offered, indexes);
    let tag = || database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let read_tag = tag();
    let found = database
        .read(async move |connection| {
            let found = database::queries::admin_user_auth_attempts::find_for_sign_in(
                connection, &read_tag,
            )
            .await?;
            let now = connection.now();
            let admin = found.admin.map(|admin| Found::of(&admin, found.locked_until, now));
            Ok((admin, found.totp))
        })
        .await?;
    let (found, totp) = found;
    let (password, checked) = crate::features::admins::off_the_workers(move || {
        let checked = check(slot, &password, found);
        (password, checked)
    })
    .await
    .map_err(hash_cancelled)?;
    let checked = checked.map_err(Error::Verify)?;
    let password_check = checked.as_ref().map_or(
        database::queries::admin_user_auth_attempts::PasswordCheck::Wrong,
        |checked| {
            database::queries::admin_user_auth_attempts::PasswordCheck::from(&checked.verified)
        },
    );
    let method = factor.method();
    let second =
        crate::features::admin_totp::open_for(cipher, totp.as_ref(), factor, password_check)
            .map_err(Error::Open)?;
    let rehashed = if checked.as_ref().is_some_and(wants_rehash) {
        rehash(hasher, password).await?
    } else {
        None
    };
    let token = Token::generate().map_err(Error::NoRandomness)?;
    let digest = token.digest();
    let write_tag = tag();
    let signed_in = turns.write(database, async move |connection| {
        record_sign_in(
            connection,
            &write_tag,
            checked.as_ref(),
            rehashed.as_ref(),
            method,
            &second,
            &digest,
            client_address,
        )
        .await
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
    method: database::queries::admin_user_auth_attempts::Method,
    second: &crate::features::admin_totp::Second,
    digest: &database::queries::admin_sessions::TokenDigest,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<Option<bool>, database::Error> {
    let database::queries::admin_user_auth_attempts::ForSignIn { admin, locked_until, totp } =
        database::queries::admin_user_auth_attempts::find_for_sign_in(connection, tag).await?;
    let factor_check = match crate::features::admin_totp::pair_as_now(second, totp) {
        Ok(paired) => {
            Ok(crate::features::admin_totp::check_second_factor(connection, &paired).await?)
        },
        Err(changed) => Err(changed),
    };
    let Some(admin) = admin else {
        database::queries::admin_user_auth_attempts::record_of_no_admin(
            connection,
            tag,
            method,
            client_address,
        )
        .await?;
        return Ok(None);
    };
    let Some(checked) = checked else {
        return Ok(None);
    };
    if rehashed.is_some() {
        assert!(wants_rehash(checked), "a hash is made again only for a weaker one");
    }
    if admin.password.hash.as_str() != checked.found.hash {
        return Ok(None);
    }
    let Ok(second) = factor_check else {
        return Ok(None);
    };
    let gate =
        database::queries::admin_user_auth_attempts::gate(&admin, locked_until, connection.now());
    let password =
        database::queries::admin_user_auth_attempts::PasswordCheck::from(&checked.verified);
    let attempt =
        database::queries::admin_user_auth_attempts::Attempt::sign_in(gate, password, second);
    let attempt_id = database::queries::admin_user_auth_attempts::record(
        connection,
        admin.id,
        attempt,
        client_address,
    )
    .await?;
    match attempt.outcome() {
        database::queries::admin_user_auth_attempts::SignIn::Succeeded(passed) => {
            crate::features::admin_totp::spend(connection, passed, attempt_id).await?;
            let opened = open_session(connection, &admin, attempt_id, rehashed, digest).await?;
            Ok(Some(opened))
        },
        database::queries::admin_user_auth_attempts::SignIn::WrongPassword
        | database::queries::admin_user_auth_attempts::SignIn::WrongSecondFactor
        | database::queries::admin_user_auth_attempts::SignIn::MissingSecondFactor
        | database::queries::admin_user_auth_attempts::SignIn::LockedOut
        | database::queries::admin_user_auth_attempts::SignIn::Deactivated => Ok(None),
    }
}

async fn open_session(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::Admin,
    attempt: database::types::AdminAuthAttemptId,
    rehashed: Option<&password::Hash>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<bool, database::Error> {
    if let Some(hash) = rehashed {
        database::queries::admin_user_passwords::rehash(connection, admin.id, hash).await?;
    }
    let replaced = database::queries::admin_sessions::End::Replaced;
    database::queries::admin_sessions::end_of(connection, admin.id, replaced).await?;
    database::queries::admin_sessions::create(connection, admin.id, attempt, digest).await?;
    Ok(password_must_change(&admin.password))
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

pub(crate) fn hash_cancelled(error: crate::features::admins::Cancelled) -> Error {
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
        admin: &database::queries::admin_users::ActiveAdmin,
    ) -> Self {
        assert_eq!(session.admin_user_id, admin.id, "a session is its admin's");
        if password_must_change(&admin.password) {
            Self::MustChangePassword
        } else {
            Self::Full(FullSession { public_id: admin.public_id })
        }
    }
}

pub(crate) enum Lookup {
    NoSession,
    Ends(database::types::AdminSessionId, database::queries::admin_sessions::End),
    Open {
        session: database::queries::admin_sessions::Session,
        admin: database::queries::admin_users::ActiveAdmin,
    },
}

pub(crate) async fn look_up(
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
    let Some(admin) = admin.active() else {
        unreachable!("an open session's admin is active");
    };
    Ok(Lookup::Open { session, admin })
}

pub(crate) async fn authenticated(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<
    Option<(
        database::queries::admin_sessions::Session,
        database::queries::admin_users::ActiveAdmin,
    )>,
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

#[derive(Clone, Copy)]
pub(crate) enum FreshRefused {
    NoSession,
    MustChangePassword,
}

pub(crate) async fn fresh_session(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
) -> Result<Result<database::queries::admin_users::ActiveAdmin, FreshRefused>, database::Error> {
    let Some((_, admin)) = authenticated(connection, digest).await? else {
        return Ok(Err(FreshRefused::NoSession));
    };
    if password_must_change(&admin.password) {
        return Ok(Err(FreshRefused::MustChangePassword));
    }
    Ok(Ok(admin))
}

pub(crate) async fn gate(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::ActiveAdmin,
) -> Result<database::queries::admin_user_auth_attempts::ActiveGate, database::Error> {
    let locked_until =
        database::queries::admin_user_auth_attempts::locked_until(connection, Some(admin.id))
            .await?;
    Ok(database::queries::admin_user_auth_attempts::active_gate(locked_until, connection.now()))
}

pub(crate) async fn may_sign_in(
    connection: &mut database::WriteConnection<'_>,
    admin: &database::queries::admin_users::ActiveAdmin,
) -> Result<bool, database::Error> {
    let gate = gate(connection, admin).await?;
    Ok(gate == database::queries::admin_user_auth_attempts::ActiveGate::Open)
}

pub(crate) async fn verify<T: Send + 'static>(
    slot: password::Slot,
    password: password::Password,
    found: T,
    hash: fn(&T) -> &String,
) -> Result<(T, password::Verified), Error> {
    let (found, verified) = crate::features::admins::off_the_workers(move || {
        let verified = slot.verify(&password, hash(&found));
        (found, verified)
    })
    .await
    .map_err(hash_cancelled)?;
    Ok((found, verified.map_err(Error::Verify)?))
}

enum Answer {
    Read(Option<Authenticated>),
    Write,
}

pub async fn authenticate(
    database: &database::Database,
    turns: &Turns,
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
            let written = turns.write(database, async move |connection| {
                let found = authenticated(connection, &digest).await?;
                Ok(found.map(|(session, admin)| Authenticated::of(&session, &admin)))
            });
            written.await
        },
    }
}

pub async fn sign_out(
    database: &database::Database,
    turns: &Turns,
    token: &Token,
) -> Result<bool, Error> {
    let digest = token.digest();
    let found = database.read(async move |connection| {
        let lookup = look_up(connection, &digest).await?;
        Ok(!matches!(lookup, Lookup::NoSession))
    });
    if !found.await? {
        return Ok(false);
    }
    let digest = token.digest();
    let signed_out = turns.write(database, async move |connection| {
        let Some((session, _)) = authenticated(connection, &digest).await? else {
            return Ok(false);
        };
        let end = database::queries::admin_sessions::End::SignedOut;
        database::queries::admin_sessions::end(connection, session.id, end).await?;
        Ok(true)
    });
    signed_out.await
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
    turns: &Turns,
    hasher: &password::Hasher,
    cipher: &impl seal::Open,
    indexes: &blind_index::Indexes,
    token: &Token,
    current: password::Password,
    offered: crate::features::admin_totp::Offered,
    new: password::Chosen,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<ChangePasswordOutcome, Error> {
    if new.is(&current) {
        return Ok(ChangePasswordOutcome::SamePassword);
    }
    let factor = crate::features::admin_totp::Factor::of(offered, indexes);
    let slot = hasher.slot().map_err(Error::Busy)?;
    let digest = token.digest();
    let found = turns.write(database, async move |connection| {
        let Some((_, admin)) = authenticated(connection, &digest).await? else {
            return Ok(None);
        };
        let may_sign_in = may_sign_in(connection, &admin).await?;
        let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
        let found = Found { hash: admin.password.hash.as_str().to_owned(), may_sign_in };
        Ok(Some((found, totp)))
    });
    let Some((found, totp)) = found.await? else {
        return Ok(ChangePasswordOutcome::NoSession);
    };
    if !found.may_sign_in {
        return Ok(ChangePasswordOutcome::LockedOut);
    }
    let (found, verified) = verify(slot, current, found, |found| &found.hash).await?;
    let password_check =
        database::queries::admin_user_auth_attempts::PasswordCheck::from(&verified);
    let second =
        crate::features::admin_totp::open_for(cipher, totp.as_ref(), factor, password_check)
            .map_err(Error::Open)?;
    let change = match verified {
        password::Verified::Matches { .. } => Change::To(hash_chosen(hasher, new).await?),
        password::Verified::Wrong => Change::WrongCurrent,
    };
    let digest = token.digest();
    let changed = turns.write(database, async move |connection| {
        let changing = Changing { hash_read: &found.hash, change: &change, second: &second };
        record_change(connection, &digest, changing, client_address).await
    });
    changed.await
}

struct Changing<'changing> {
    hash_read: &'changing str,
    change: &'changing Change,
    second: &'changing crate::features::admin_totp::Second,
}

async fn record_change(
    connection: &mut database::WriteConnection<'_>,
    digest: &database::queries::admin_sessions::TokenDigest,
    changing: Changing<'_>,
    client_address: database::queries::admin_user_auth_attempts::ClientAddress,
) -> Result<ChangePasswordOutcome, database::Error> {
    let Changing { hash_read, change, second } = changing;
    let Some((_, admin)) = authenticated(connection, digest).await? else {
        return Ok(ChangePasswordOutcome::NoSession);
    };
    if admin.password.hash.as_str() != hash_read {
        return Ok(ChangePasswordOutcome::ChangedMeanwhile);
    }
    let gate = gate(connection, &admin).await?;
    let totp = database::queries::admin_user_totps::find_on(connection, Some(admin.id)).await?;
    let (password, chosen) = match change {
        Change::To(hash) => {
            (database::queries::admin_user_auth_attempts::PasswordCheck::Matches, Some(hash))
        },
        Change::WrongCurrent => {
            (database::queries::admin_user_auth_attempts::PasswordCheck::Wrong, None)
        },
    };
    let Ok(paired) = crate::features::admin_totp::pair_as_now(second, totp) else {
        return Ok(ChangePasswordOutcome::ChangedMeanwhile);
    };
    let second = crate::features::admin_totp::check_second_factor(connection, &paired).await?;
    let attempt = database::queries::admin_user_auth_attempts::Attempt::change_password(
        gate, password, second,
    );
    let attempt_id = database::queries::admin_user_auth_attempts::record(
        connection,
        admin.id,
        attempt,
        client_address,
    )
    .await?;
    let (chosen, answer) = match attempt.outcome() {
        database::queries::admin_user_auth_attempts::FreshSignIn::Succeeded(passed) => {
            (chosen.map(|hash| (hash, passed)), ChangePasswordOutcome::Changed)
        },
        database::queries::admin_user_auth_attempts::FreshSignIn::WrongPassword
        | database::queries::admin_user_auth_attempts::FreshSignIn::WrongSecondFactor
        | database::queries::admin_user_auth_attempts::FreshSignIn::MissingSecondFactor => {
            (None, ChangePasswordOutcome::WrongPassword)
        },
        database::queries::admin_user_auth_attempts::FreshSignIn::LockedOut => {
            (None, ChangePasswordOutcome::LockedOut)
        },
    };
    if let Some((hash, passed)) = chosen {
        crate::features::admin_totp::spend(connection, passed, attempt_id).await?;
        database::queries::admin_user_passwords::choose(connection, admin.id, hash).await?;
    }
    Ok(answer)
}

pub enum DeactivateOutcome {
    Deactivated,
    NotFound,
    AlreadyDeactivated,
}

pub async fn deactivate(
    database: &database::Database,
    turns: &Turns,
    indexes: &blind_index::Indexes,
    email: &crate::features::admins::Email,
) -> Result<DeactivateOutcome, Error> {
    let tag = database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let deactivated = turns.write(database, async move |connection| {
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
    deactivated.await
}

#[cfg(test)]
pub(crate) mod tests {
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    pub(crate) const EMAIL: &str = "admin@example.com";

    const SOURCE: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7));

    pub(crate) fn client_address() -> database::queries::admin_user_auth_attempts::ClientAddress {
        database::queries::admin_user_auth_attempts::ClientAddress::from(SOURCE)
    }

    pub(crate) fn start() -> time::OffsetDateTime {
        time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000).unwrap()
    }

    pub(crate) struct Setup {
        pub(crate) test_database: database::testing::TestDatabase,
        pub(crate) database: database::Database,
        pub(crate) client: tokio_postgres::Client,
        pub(crate) clock: std::sync::Arc<std::sync::Mutex<time::OffsetDateTime>>,
        pub(crate) hasher: password::Hasher,
        pub(crate) turns: crate::features::admin_sessions::Turns,
        pub(crate) password: password::Password,
    }

    impl Setup {
        pub(crate) fn pass(&self, by: std::time::Duration) {
            let mut now = self.clock.lock().unwrap();
            *now += by;
        }

        pub(crate) async fn sign_in(
            &self,
            password: &str,
        ) -> crate::features::admin_sessions::SignInOutcome {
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
            let nothing = crate::features::admin_totp::Offered::Nothing;
            self.sign_in_with(email, password, nothing).await
        }

        pub(crate) async fn sign_in_with(
            &self,
            email: &str,
            password: &str,
            offered: crate::features::admin_totp::Offered,
        ) -> Result<
            crate::features::admin_sessions::SignInOutcome,
            crate::features::admin_sessions::Error,
        > {
            let email = crate::features::admins::Email::try_from(email.to_owned()).unwrap();
            let password = password::Password::try_from(password.to_owned()).unwrap();
            let indexes = blind_index::testing::indexes();
            crate::features::admin_sessions::sign_in(
                &self.database,
                &self.turns,
                &self.hasher,
                &seal::testing::cipher(),
                &indexes,
                &email,
                password,
                offered,
                client_address(),
            )
            .await
        }

        pub(crate) async fn signed_in(
            &self,
            password: &str,
        ) -> crate::features::admin_sessions::SignedIn {
            match self.sign_in(password).await {
                crate::features::admin_sessions::SignInOutcome::SignedIn(signed_in) => signed_in,
                crate::features::admin_sessions::SignInOutcome::Refused => panic!("refused"),
            }
        }

        pub(crate) async fn refused(&self, password: &str) -> bool {
            matches!(
                self.sign_in(password).await,
                crate::features::admin_sessions::SignInOutcome::Refused
            )
        }

        pub(crate) async fn authenticated(
            &self,
            token: &crate::features::admin_sessions::Token,
        ) -> Option<crate::features::admin_sessions::Authenticated> {
            let authenticated =
                crate::features::admin_sessions::authenticate(&self.database, &self.turns, token);
            authenticated.await.unwrap()
        }

        async fn change(
            &self,
            token: &crate::features::admin_sessions::Token,
            current: &str,
            new: &str,
        ) -> crate::features::admin_sessions::ChangePasswordOutcome {
            let nothing = crate::features::admin_totp::Offered::Nothing;
            self.change_with(token, current, nothing, new).await
        }

        pub(crate) async fn change_with(
            &self,
            token: &crate::features::admin_sessions::Token,
            current: &str,
            offered: crate::features::admin_totp::Offered,
            new: &str,
        ) -> crate::features::admin_sessions::ChangePasswordOutcome {
            crate::features::admin_sessions::change_password(
                &self.database,
                &self.turns,
                &self.hasher,
                &seal::testing::cipher(),
                &blind_index::testing::indexes(),
                token,
                password::Password::try_from(current.to_owned()).unwrap(),
                offered,
                password::Password::chosen(new.to_owned()).unwrap(),
                client_address(),
            )
            .await
            .unwrap()
        }

        async fn row(&self) -> (i64, Option<i64>, String) {
            let select = "SELECT password_hash::text FROM admin_user_passwords";
            let hash = self.client.query_one(select, &[]).await.unwrap().get(0);
            let failed = "SELECT count(*) FROM admin_user_auth_attempts
                          WHERE outcome = 'wrong_password' AND id > coalesce((
                            SELECT max(id) FROM admin_user_auth_attempts
                            WHERE outcome = 'succeeded'
                          ), 0)";
            let failed = self.client.query_one(failed, &[]).await.unwrap().get(0);
            let locked_until = self.database.read(async |connection| {
                let admin = database::queries::admin_users::find_by_email_blind_index(
                    connection,
                    &database::queries::admin_users::EmailBlindIndex::generate(
                        &blind_index::testing::indexes(),
                        EMAIL,
                    ),
                )
                .await?;
                let id = admin.map(|admin| admin.id);
                database::queries::admin_user_auth_attempts::locked_until(connection, id).await
            });
            (failed, locked_until.await.unwrap().map(micros), hash)
        }

        pub(crate) async fn attempts(&self) -> Vec<String> {
            let select = "SELECT concat_ws(' ', kind, outcome, client_address) \
                          FROM admin_user_auth_attempts ORDER BY id";
            let rows = self.client.query(select, &[]).await.unwrap();
            rows.iter().map(|row| row.get(0)).collect()
        }

        pub(crate) async fn sessions(&self) -> Vec<String> {
            let ends = "SELECT coalesce(ended_by::text, 'open') FROM admin_sessions ORDER BY id";
            let rows = self.client.query(ends, &[]).await.unwrap();
            rows.iter().map(|row| row.get(0)).collect()
        }
    }

    pub(crate) async fn setup() -> Setup {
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
        let turns = crate::features::admin_sessions::Turns::new(&database);
        Setup { test_database, database, client, clock, hasher, turns, password }
    }

    pub(crate) const NEW: &str = "correct horse battery staple";

    pub(crate) fn micros(at: time::OffsetDateTime) -> i64 {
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
        let attempts = setup.attempts().await;
        assert_eq!(
            attempts,
            ["sign_in wrong_password 203.0.113.7", "sign_in no_admin 203.0.113.7"]
        );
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
        let attempts = setup.attempts().await;
        let outcomes: Vec<&str> =
            attempts.iter().map(|attempt| attempt.split(' ').nth(1).unwrap()).collect();
        let mut expected = vec!["wrong_password"; 5];
        expected.extend(["locked_out"; 3]);
        expected.push("succeeded");
        assert_eq!(outcomes, expected);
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

        assert!(
            crate::features::admin_sessions::sign_out(&setup.database, &setup.turns, &token)
                .await
                .unwrap()
        );

        assert!(setup.authenticated(&token).await.is_none());
        assert!(
            !crate::features::admin_sessions::sign_out(&setup.database, &setup.turns, &token)
                .await
                .unwrap()
        );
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
        let attempts = setup.attempts().await.len();

        let refused = setup.change(&token, setup.password.expose(), NEW).await;

        assert!(matches!(
            refused,
            crate::features::admin_sessions::ChangePasswordOutcome::LockedOut
        ));
        assert_eq!(setup.row().await, (5, Some(until), hash));
        assert_eq!(setup.attempts().await.len(), attempts);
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

        let second =
            crate::features::admin_totp::Second::Off(crate::features::admin_totp::Factor::Nothing);
        let recorded = setup.database.write(async |connection| {
            let changing = crate::features::admin_sessions::Changing {
                hash_read: "$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHQ$aGFzaA",
                change: &change,
                second: &second,
            };
            crate::features::admin_sessions::record_change(
                connection,
                &digest,
                changing,
                client_address(),
            )
            .await
        });

        assert!(matches!(
            recorded.await.unwrap(),
            crate::features::admin_sessions::ChangePasswordOutcome::ChangedMeanwhile
        ));
        assert_eq!(setup.row().await, before);
        assert_eq!(setup.attempts().await, ["sign_in succeeded 203.0.113.7"]);
    }

    #[tokio::test]
    async fn a_password_change_on_no_session_changes_nothing() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;
        crate::features::admin_sessions::sign_out(&setup.database, &setup.turns, &token)
            .await
            .unwrap();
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
            crate::features::admin_sessions::deactivate(
                &setup.database,
                &setup.turns,
                &indexes,
                &email,
            )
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
        let attempts = setup.attempts().await;
        assert_eq!(attempts.last().map(String::as_str), Some("sign_in deactivated 203.0.113.7"));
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

    #[tokio::test]
    async fn a_password_change_records_an_attempt_only_where_it_checks_the_current_password() {
        let setup = setup().await;
        let token = setup.signed_in(setup.password.expose()).await.token;

        setup.change(&token, "not the password", NEW).await;
        setup.change(&token, setup.password.expose(), setup.password.expose()).await;
        setup.pass(std::time::Duration::from_secs(1));
        setup.change(&token, setup.password.expose(), NEW).await;
        crate::features::admin_sessions::sign_out(&setup.database, &setup.turns, &token)
            .await
            .unwrap();
        setup.change(&token, NEW, "another new password, as long").await;

        assert_eq!(
            setup.attempts().await,
            [
                "sign_in succeeded 203.0.113.7",
                "change_password wrong_password 203.0.113.7",
                "change_password succeeded 203.0.113.7",
            ]
        );
    }

    #[tokio::test]
    async fn two_admins_signing_in_together_on_two_pods_take_turns_and_never_conflict() {
        const ROUNDS: usize = 100;
        let setup = setup().await;
        let other = "other@example.com";
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let email = crate::features::admins::Email::try_from(other.to_owned()).unwrap();
        let prepared = crate::features::admins::prepare(
            &setup.database,
            &setup.hasher,
            &cipher,
            &indexes,
            &email,
        );
        let crate::features::admins::PrepareOutcome::Prepared(prepared) = prepared.await.unwrap()
        else {
            panic!("the email is taken");
        };
        let host = database::queries::admin_users::Host::try_from("scaffold-0".to_owned()).unwrap();
        crate::features::admins::create(&setup.database, prepared, &host).await.unwrap();
        let connections = std::num::NonZeroUsize::new(4).unwrap();
        let url = setup.test_database.url();
        let database = database::Database::build(url, connections, CONNECTION_WAIT_MAX).unwrap();
        let sign_ins = async |email: &str| {
            let turns = crate::features::admin_sessions::Turns::new(&database);
            let tag = database::queries::admin_users::EmailBlindIndex::generate(&indexes, email);
            let hash = database.read(async |connection| {
                let admin =
                    database::queries::admin_users::find_by_email_blind_index(connection, &tag);
                Ok(admin.await?.unwrap().password.hash.as_str().to_owned())
            });
            let hash = hash.await.unwrap();
            for _ in 0..ROUNDS {
                let checked = crate::features::admin_sessions::Checked {
                    found: crate::features::admin_sessions::Found {
                        hash: hash.clone(),
                        may_sign_in: true,
                    },
                    verified: password::Verified::Matches { rehash: false },
                };
                let digest = crate::features::admin_sessions::Token::generate().unwrap().digest();
                let second = crate::features::admin_totp::Second::Off(
                    crate::features::admin_totp::Factor::Nothing,
                );
                let signed_in = turns.write(&database, async |connection| {
                    crate::features::admin_sessions::record_sign_in(
                        connection,
                        &tag,
                        Some(&checked),
                        None,
                        database::queries::admin_user_auth_attempts::Method::Password,
                        &second,
                        &digest,
                        client_address(),
                    )
                    .await
                });
                assert_eq!(signed_in.await.unwrap(), Some(true), "{email}");
            }
        };

        tokio::join!(sign_ins(EMAIL), sign_ins(other));

        let sessions = setup.sessions().await;
        assert_eq!(sessions.len(), 2 * ROUNDS);
        assert_eq!(sessions.iter().filter(|session| *session == "open").count(), 2);
    }

    #[tokio::test]
    async fn a_write_takes_a_place_in_the_queue_and_a_sign_out_of_no_session_takes_none() {
        let setup = setup().await;
        let sign_out = async |token| {
            crate::features::admin_sessions::sign_out(&setup.database, &setup.turns, token).await
        };
        let queue_max = u32::try_from(crate::features::admin_sessions::TURN_QUEUE_MAX).unwrap();
        let token = setup.signed_in(setup.password.expose()).await.token;
        let unknown = crate::features::admin_sessions::Token::generate().unwrap();

        let all_but_one = setup.turns.queue.try_acquire_many(queue_max - 1).unwrap();
        assert!(sign_out(&token).await.unwrap());
        let token = setup.signed_in(setup.password.expose()).await.token;
        let last = setup.turns.queue.try_acquire().unwrap();
        assert!(!sign_out(&unknown).await.unwrap());
        let refused = sign_out(&token).await;

        assert!(matches!(refused, Err(crate::features::admin_sessions::Error::QueueFull)));
        assert_eq!(setup.sessions().await, ["signed_out", "open"]);
        drop((all_but_one, last));
        assert!(sign_out(&token).await.unwrap());
    }

    #[tokio::test]
    async fn a_sign_in_or_a_change_whose_totp_was_turned_on_since_its_read_is_not_recorded() {
        let setup = setup().await;
        let token = crate::features::admin_totp::tests::full(&setup).await;
        let (secret, _) = crate::features::admin_totp::tests::turned_on(&setup, &token).await;
        let indexes = blind_index::testing::indexes();
        let tag = database::queries::admin_users::EmailBlindIndex::generate(&indexes, EMAIL);
        let hash = "SELECT password_hash::text FROM admin_user_passwords";
        let hash: String = setup.client.query_one(hash, &[]).await.unwrap().get(0);
        let step = crate::features::admin_totp::tests::now_step(&setup);
        let offered =
            crate::features::admin_totp::Offered::Totp(totp::testing::code(&secret, step));
        let second = crate::features::admin_totp::Second::Off(
            crate::features::admin_totp::Factor::of(offered, &indexes),
        );
        let checked = crate::features::admin_sessions::Checked {
            found: crate::features::admin_sessions::Found { hash: hash.clone(), may_sign_in: true },
            verified: password::Verified::Matches { rehash: false },
        };
        let digest = crate::features::admin_sessions::Token::generate().unwrap().digest();
        let before = crate::features::admin_totp::tests::attempts(&setup).await;

        let signed_in = setup.database.write(async |connection| {
            crate::features::admin_sessions::record_sign_in(
                connection,
                &tag,
                Some(&checked),
                None,
                database::queries::admin_user_auth_attempts::Method::PasswordAndTotp,
                &second,
                &digest,
                client_address(),
            )
            .await
        });

        assert_eq!(signed_in.await.unwrap(), None);
        let other =
            password::Password::try_from("another horse battery staple".to_owned()).unwrap();
        let change = crate::features::admin_sessions::Change::To(
            setup.hasher.slot().unwrap().hash(&other).unwrap(),
        );
        let session = token.digest();
        let changed = setup.database.write(async |connection| {
            let changing = crate::features::admin_sessions::Changing {
                hash_read: &hash,
                change: &change,
                second: &second,
            };
            crate::features::admin_sessions::record_change(
                connection,
                &session,
                changing,
                client_address(),
            )
            .await
        });
        assert!(matches!(
            changed.await.unwrap(),
            crate::features::admin_sessions::ChangePasswordOutcome::ChangedMeanwhile
        ));
        assert_eq!(crate::features::admin_totp::tests::attempts(&setup).await, before);
        let hash_now = "SELECT password_hash::text FROM admin_user_passwords";
        let hash_now: String = setup.client.query_one(hash_now, &[]).await.unwrap().get(0);
        assert_eq!(hash_now, hash);
    }
}
