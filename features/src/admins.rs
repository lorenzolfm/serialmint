pub const EMAIL_BYTES_MAX: usize = 254;

#[derive(Clone, PartialEq, Eq)]
pub struct Email(String);

impl std::fmt::Debug for Email {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Email(..)")
    }
}

impl Email {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

#[must_use]
pub fn masked_email(text: &str) -> String {
    const MASK: &str = "***";
    let Ok(email) = Email::try_from(text.to_owned()) else {
        return MASK.to_owned();
    };
    let parts = email.as_str().split_once('@');
    let (local, domain) = parts.unwrap_or_else(|| unreachable!("an email has one @"));
    let masked: String = local.chars().take(1).chain(MASK.chars()).collect();
    format!("{masked}@{domain}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailError {
    TooLong,
    NotOneAt,
    EmptyPart,
    NotPrintableAscii,
}

impl std::fmt::Display for EmailError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong => write!(formatter, "an email is at most {EMAIL_BYTES_MAX} bytes"),
            Self::NotOneAt => formatter.write_str("an email has one @"),
            Self::EmptyPart => formatter.write_str("an email has something on each side of its @"),
            Self::NotPrintableAscii => {
                formatter.write_str("an email is of printable ASCII, with no space")
            },
        }
    }
}

impl std::error::Error for EmailError {}

impl TryFrom<String> for Email {
    type Error = EmailError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() > EMAIL_BYTES_MAX {
            return Err(EmailError::TooLong);
        }
        if !text.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(EmailError::NotPrintableAscii);
        }
        let Some((local, domain)) = text.split_once('@') else {
            return Err(EmailError::NotOneAt);
        };
        if domain.contains('@') {
            return Err(EmailError::NotOneAt);
        }
        if local.is_empty() || domain.is_empty() {
            return Err(EmailError::EmptyPart);
        }
        Ok(Self(text))
    }
}

#[derive(Debug)]
pub enum Error {
    Database(database::Error),
    Seal(seal::SealError),
    NoRandomness(password::GenerateError),
    Busy(password::Busy),
    Hash(password::HashError),
    HashCancelled(tokio::task::JoinError),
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
            Self::Seal(error) => write!(formatter, "an admin's email didn't seal: {error}"),
            Self::NoRandomness(error) => error.fmt(formatter),
            Self::Busy(error) => write!(formatter, "an admin's password didn't hash: {error}"),
            Self::Hash(error) => write!(formatter, "an admin's password didn't hash: {error}"),
            Self::HashCancelled(error) => {
                write!(formatter, "an admin's password hash was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for Error {}

pub struct Created {
    pub public_id: database::types::Uuidv7,
    pub created_at: time::OffsetDateTime,
    pub may_grant: bool,
}

pub struct CreatedSolo {
    pub public_id: database::types::Uuidv7,
    pub created_at: time::OffsetDateTime,
    pub granted: Vec<crate::admin_permissions::Permission>,
}

pub struct Prepared {
    password: password::Password,
    hash: password::Hash,
    sealed: seal::Ciphertext<database::queries::admin_users::EmailClass>,
    tag: database::queries::admin_users::EmailBlindIndex,
}

impl Prepared {
    #[must_use]
    pub fn password(&self) -> &password::Password {
        &self.password
    }
}

#[must_use]
pub enum PrepareOutcome {
    Prepared(Prepared),
    EmailTaken,
}

#[must_use]
pub enum PrepareSoloOutcome {
    Prepared(Prepared),
    EmailTaken,
    GranterAlreadyExists,
}

#[must_use]
pub enum CreateOutcome {
    Created(Created),
    EmailTaken,
}

#[must_use]
pub enum CreateSoloOutcome {
    Created(CreatedSolo),
    EmailTaken,
    GranterAlreadyExists,
}

pub async fn prepare(
    database: &database::Pool,
    hasher: &password::Hasher,
    cipher: &impl seal::Seal,
    indexes: &blind_index::Indexes,
    email: &Email,
) -> Result<PrepareOutcome, Error> {
    let slot = hasher.slot().map_err(Error::Busy)?;
    let tag = database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let taken = database
        .read(async |connection| {
            database::queries::admin_users::exists_by_email_blind_index(connection, &tag).await
        })
        .await?;
    if taken {
        return Ok(PrepareOutcome::EmailTaken);
    }
    let password = password::Password::generate().map_err(Error::NoRandomness)?;
    let (password, hash) = off_the_workers(move || {
        let hash = slot.hash(&password);
        (password, hash)
    })
    .await
    .map_err(|Cancelled(error)| Error::HashCancelled(error))?;
    let hash = hash.map_err(Error::Hash)?;
    let sealed = cipher.seal(email.as_str()).map_err(Error::Seal)?;
    Ok(PrepareOutcome::Prepared(Prepared { password, hash, sealed, tag }))
}

pub async fn create(
    database: &database::Pool,
    prepared: Prepared,
    host: &database::queries::admin_users::Host,
) -> Result<CreateOutcome, Error> {
    let Prepared { password: _, hash, sealed, tag } = prepared;
    let outcome = database.write(async move |connection| {
        let taken =
            database::queries::admin_users::exists_by_email_blind_index(connection, &tag).await?;

        if taken {
            return Ok(std::ops::ControlFlow::Break(()));
        }

        let created =
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, host).await?;
        let grant = crate::admin_permissions::Permission::GRANT.method();
        let held =
            database::queries::admin_user_permissions::held_by_an_active_admin(connection, grant);
        let may_grant = !held.await?;
        if may_grant {
            let granted = database::queries::admin_user_permissions::grant_at_creation(
                connection, created.id,
            );
            granted.await?;
        }

        Ok(std::ops::ControlFlow::Continue((created, may_grant)))
    });
    let std::ops::ControlFlow::Continue((created, may_grant)) = outcome.await? else {
        return Ok(CreateOutcome::EmailTaken);
    };
    let database::queries::admin_users::Created { id: _, public_id, created_at } = created;
    Ok(CreateOutcome::Created(Created { public_id, created_at, may_grant }))
}

pub async fn prepare_solo(
    database: &database::Pool,
    hasher: &password::Hasher,
    cipher: &impl seal::Seal,
    indexes: &blind_index::Indexes,
    email: &Email,
) -> Result<PrepareSoloOutcome, Error> {
    let slot = hasher.slot().map_err(Error::Busy)?;
    let tag = database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let grant = crate::admin_permissions::Permission::GRANT.method();
    let (taken, granter_exists) = database
        .read(async |connection| {
            let taken =
                database::queries::admin_users::exists_by_email_blind_index(connection, &tag)
                    .await?;
            let granter_exists =
                database::queries::admin_user_permissions::held_by_an_active_admin(
                    connection, grant,
                )
                .await?;
            Ok((taken, granter_exists))
        })
        .await?;
    if granter_exists {
        return Ok(PrepareSoloOutcome::GranterAlreadyExists);
    }
    if taken {
        return Ok(PrepareSoloOutcome::EmailTaken);
    }
    let password = password::Password::generate().map_err(Error::NoRandomness)?;
    let (password, hash) = off_the_workers(move || {
        let hash = slot.hash(&password);
        (password, hash)
    })
    .await
    .map_err(|Cancelled(error)| Error::HashCancelled(error))?;
    let hash = hash.map_err(Error::Hash)?;
    let sealed = cipher.seal(email.as_str()).map_err(Error::Seal)?;
    Ok(PrepareSoloOutcome::Prepared(Prepared { password, hash, sealed, tag }))
}

enum SoloWrite {
    Created(database::queries::admin_users::Created),
    EmailTaken,
    GranterAlreadyExists,
}

pub async fn create_solo(
    database: &database::Pool,
    prepared: Prepared,
    host: &database::queries::admin_users::Host,
) -> Result<CreateSoloOutcome, Error> {
    let Prepared { password: _, hash, sealed, tag } = prepared;
    let outcome = database.write(async move |connection| {
        let grant = crate::admin_permissions::Permission::GRANT.method();
        let granter_exists =
            database::queries::admin_user_permissions::held_by_an_active_admin(connection, grant)
                .await?;
        if granter_exists {
            return Ok(SoloWrite::GranterAlreadyExists);
        }
        let taken =
            database::queries::admin_users::exists_by_email_blind_index(connection, &tag).await?;
        if taken {
            return Ok(SoloWrite::EmailTaken);
        }
        let created =
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, host).await?;
        let granted_ids = database::queries::admin_user_permissions::grant_all_at_creation(
            connection, created.id,
        )
        .await?;
        assert_eq!(
            granted_ids.len(),
            database::queries::admin_user_permissions::PermissionMethod::ALL.len(),
        );
        Ok(SoloWrite::Created(created))
    });
    match outcome.await? {
        SoloWrite::Created(created) => {
            let database::queries::admin_users::Created { id: _, public_id, created_at } = created;
            let granted: Vec<_> = crate::admin_permissions::Rpc::ALL
                .into_iter()
                .filter_map(crate::admin_permissions::Permission::from_rpc)
                .collect();
            assert_eq!(
                granted.len(),
                database::queries::admin_user_permissions::PermissionMethod::ALL.len(),
            );
            Ok(CreateSoloOutcome::Created(CreatedSolo { public_id, created_at, granted }))
        },
        SoloWrite::EmailTaken => Ok(CreateSoloOutcome::EmailTaken),
        SoloWrite::GranterAlreadyExists => Ok(CreateSoloOutcome::GranterAlreadyExists),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum SyncPermissionsOutcome {
    Synced {
        public_id: database::types::Uuidv7,
        granted: Vec<crate::admin_permissions::Permission>,
    },
    NotFound,
    Deactivated,
}

pub async fn sync_permissions(
    database: &database::Pool,
    indexes: &blind_index::Indexes,
    email: &Email,
) -> Result<SyncPermissionsOutcome, database::Error> {
    let tag = database::queries::admin_users::EmailBlindIndex::generate(indexes, email.as_str());
    let synced = database.write(async move |connection| {
        let Some(admin) =
            database::queries::admin_users::find_by_email_blind_index(connection, &tag).await?
        else {
            return Ok(SyncPermissionsOutcome::NotFound);
        };
        let Some(active) = admin.active() else {
            return Ok(SyncPermissionsOutcome::Deactivated);
        };
        let missing =
            database::queries::admin_user_permissions::grant_missing(connection, &active).await?;
        let granted =
            missing.into_iter().map(crate::admin_permissions::Permission::from_method).collect();
        Ok(SyncPermissionsOutcome::Synced { public_id: active.public_id(), granted })
    });
    synced.await
}

#[derive(Debug)]
pub enum Unreadable {
    Open(seal::OpenError),
    Email(EmailError),
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "an admin's email didn't open: {error}"),
            Self::Email(error) => write!(formatter, "invalid stored admin email: {error}"),
        }
    }
}

impl std::error::Error for Unreadable {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedAdmin {
    pub public_id: database::types::Uuidv7,
    pub email: Email,
    pub created_at: time::OffsetDateTime,
    pub deactivated_at: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPage {
    pub admins: Vec<ListedAdmin>,
    pub next_after: Option<database::types::AdminUserId>,
}

pub async fn list(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    cipher: &impl seal::Open,
    after: Option<database::types::AdminUserId>,
    active_only: bool,
) -> Result<Result<ListPage, Unreadable>, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_ADMINS);
    let page = database::queries::admin_users::list(connection, after, active_only).await?;
    let next_after = page.more_after().map(|row| row.id);
    let admins = page.try_map(|row| {
        let email: String = cipher.open(&row.email).map_err(Unreadable::Open)?;
        Ok(ListedAdmin {
            public_id: row.public_id,
            email: Email::try_from(email).map_err(Unreadable::Email)?,
            created_at: row.created_at,
            deactivated_at: row.deactivated_at,
        })
    });
    Ok(admins.map(|admins| ListPage { admins: admins.into_rows(), next_after }))
}

pub(crate) struct Cancelled(pub(crate) tokio::task::JoinError);

pub(crate) async fn off_the_workers<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Cancelled> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => Ok(done),
        Err(error) => match error.try_into_panic() {
            Ok(panicked) => std::panic::resume_unwind(panicked),
            Err(cancelled) => Err(Cancelled(cancelled)),
        },
    }
}

#[cfg(test)]
mod tests {
    use seal::Open as _;

    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    fn now() -> time::OffsetDateTime {
        time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000).unwrap()
    }

    type Setup = (database::testing::TestDatabase, database::Pool, tokio_postgres::Client);

    async fn setup() -> Setup {
        let test_database = database::testing::test_database().await;
        let database = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::MIN,
            CONNECTION_WAIT_MAX,
            std::sync::Arc::new(now),
        )
        .unwrap();
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        (test_database, database, client)
    }

    #[test]
    fn a_masked_email_holds_its_first_character_and_its_domain_alone() {
        for (email, masked) in [
            ("admin@example.com", "a***@example.com"),
            ("a@example.com", "a***@example.com"),
            ("not an email", "***"),
            ("two@at@example.com", "***"),
            ("", "***"),
        ] {
            assert_eq!(crate::admins::masked_email(email), masked, "{email}");
        }
    }

    fn host() -> database::queries::admin_users::Host {
        database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())
            .unwrap()
    }

    fn hasher() -> password::Hasher {
        password::Hasher::new(std::num::NonZeroU8::MIN)
    }

    async fn prepare_with(
        database: &database::Pool,
        hasher: &password::Hasher,
        email: &str,
    ) -> Result<crate::admins::PrepareOutcome, crate::admins::Error> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let email = crate::admins::Email::try_from(email.to_owned()).unwrap();
        crate::admins::prepare(database, hasher, &cipher, &indexes, &email).await
    }

    fn prepared(outcome: crate::admins::PrepareOutcome) -> crate::admins::Prepared {
        let crate::admins::PrepareOutcome::Prepared(prepared) = outcome else {
            panic!("refused before the hash: the email is taken");
        };
        prepared
    }

    struct Made {
        created: crate::admins::Created,
        password: password::Password,
    }

    async fn create_with(
        database: &database::Pool,
        hasher: &password::Hasher,
        email: &str,
    ) -> Result<Option<Made>, crate::admins::Error> {
        let crate::admins::PrepareOutcome::Prepared(prepared) =
            prepare_with(database, hasher, email).await?
        else {
            return Ok(None);
        };
        let password =
            password::Password::try_from(prepared.password().expose().to_owned()).unwrap();
        let crate::admins::CreateOutcome::Created(created) =
            crate::admins::create(database, prepared, &host()).await?
        else {
            panic!("refused past the read: the email is taken");
        };
        Ok(Some(Made { created, password }))
    }

    async fn create(database: &database::Pool, email: &str) -> Option<Made> {
        create_with(database, &hasher(), email).await.unwrap()
    }

    fn made(made: Option<Made>) -> Made {
        made.expect("refused: the email is taken")
    }

    async fn rows(
        client: &tokio_postgres::Client,
    ) -> Vec<(String, Vec<u8>, Vec<u8>, String, String)> {
        let select = "SELECT public_id::text, email::bytea, email_blind_index::bytea, \
                      password_hash::text, created_on_host::text \
                      FROM admin_users JOIN admin_user_passwords ON admin_user_id = id ORDER BY id";
        let rows = client.query(select, &[]).await.unwrap();
        rows.iter()
            .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4)))
            .collect()
    }

    #[tokio::test]
    async fn an_admin_s_row_holds_neither_its_email_nor_its_password() {
        let (_test_database, database, client) = setup().await;

        let admin = made(create(&database, "Admin@Example.com").await);

        assert_eq!(admin.created.created_at, now());
        let [(public_id, email, email_blind_index, password_hash, created_on_host)] =
            <[_; 1]>::try_from(rows(&client).await).unwrap();
        assert_eq!(public_id, admin.created.public_id.to_string());
        assert_eq!(created_on_host, "serialmint-7d9f8b6c4-x2k8q");
        for clear in
            [&b"Admin@Example.com"[..], b"admin@example.com", admin.password.expose().as_bytes()]
        {
            for row in [&email, &email_blind_index, password_hash.as_bytes()] {
                assert!(!row.windows(clear.len()).any(|window| window == clear));
            }
        }
        let email = database::types::SealedBytea::<seal::Sensitive>::try_from(email).unwrap();
        let opened: String = seal::testing::cipher().open(&email).unwrap();
        assert_eq!(opened, "Admin@Example.com");
        let tag = blind_index::AdminEmailLowerBlindIndex::generate(
            &blind_index::testing::indexes(),
            "admin@example.com",
        );
        assert_eq!(email_blind_index, blind_index::Tag::as_bytes(&tag));
        let hasher = hasher();
        let verified = hasher.slot().unwrap().verify(admin.password, &password_hash);
        assert!(matches!(verified, Ok(password::Verified::Current)), "{verified:?}");
        let other = password::Password::generate().unwrap();
        let verified = hasher.slot().unwrap().verify(other, &password_hash);
        assert!(matches!(verified, Ok(password::Verified::Wrong)), "{verified:?}");
    }

    #[tokio::test]
    async fn an_admin_is_refused_while_every_slot_of_the_hasher_is_held() {
        let (_test_database, database, client) = setup().await;
        let hasher = hasher();
        let held = hasher.slot().unwrap();

        let refused = create_with(&database, &hasher, "admin@example.com").await;

        assert!(matches!(refused, Err(crate::admins::Error::Busy(password::Busy))));
        assert_eq!(rows(&client).await.len(), 0);
        drop(held);
        let admin = made(create_with(&database, &hasher, "admin@example.com").await.unwrap());
        assert_eq!(rows(&client).await[0].0, admin.created.public_id.to_string());
    }

    #[tokio::test]
    async fn a_second_admin_of_one_email_in_any_case_is_refused_and_writes_nothing() {
        let (_test_database, database, client) = setup().await;
        let first = made(create(&database, "admin@example.com").await);

        for spelling in ["admin@example.com", "ADMIN@EXAMPLE.COM", "Admin@example.com"] {
            let refused = create(&database, spelling).await;
            assert!(refused.is_none(), "{spelling}");
        }
        let second = made(create(&database, "other@example.com").await);

        assert_ne!(first.password.expose(), second.password.expose());
        let rows = rows(&client).await;
        let public_ids: Vec<_> = rows.into_iter().map(|row| row.0).collect();
        let made = [first.created.public_id.to_string(), second.created.public_id.to_string()];
        assert_eq!(public_ids, made);
    }

    #[tokio::test]
    async fn an_admin_prepared_while_the_email_was_free_is_refused_once_it_is_taken() {
        let (_test_database, database, client) = setup().await;
        let hasher = password::Hasher::new(std::num::NonZeroU8::new(2).unwrap());
        let first = prepared(prepare_with(&database, &hasher, "admin@example.com").await.unwrap());
        let second = prepared(prepare_with(&database, &hasher, "Admin@Example.com").await.unwrap());

        let made = crate::admins::create(&database, first, &host()).await.unwrap();
        let refused = crate::admins::create(&database, second, &host()).await.unwrap();

        let crate::admins::CreateOutcome::Created(made) = made else {
            panic!("refused: the email is taken")
        };
        assert!(matches!(refused, crate::admins::CreateOutcome::EmailTaken));
        let [(public_id, ..)] = <[_; 1]>::try_from(rows(&client).await).unwrap();
        assert_eq!(public_id, made.public_id.to_string());
    }

    #[tokio::test]
    async fn a_prepared_admin_writes_nothing_until_it_is_created() {
        let (_test_database, database, client) = setup().await;

        let outcome = prepare_with(&database, &hasher(), "admin@example.com").await.unwrap();
        let prepared = prepared(outcome);

        assert_eq!(rows(&client).await.len(), 0);
        let made = crate::admins::create(&database, prepared, &host()).await.unwrap();
        let crate::admins::CreateOutcome::Created(made) = made else {
            panic!("refused: the email is taken")
        };
        let [(public_id, ..)] = <[_; 1]>::try_from(rows(&client).await).unwrap();
        assert_eq!(public_id, made.public_id.to_string());
    }

    #[tokio::test]
    async fn a_new_admin_gets_no_grant_when_an_active_admin_holds_a_legacy_grant() {
        let (_test_database, database, client) = setup().await;
        let hasher = hasher();
        let first = prepared(prepare_with(&database, &hasher, "first@example.com").await.unwrap());
        let crate::admins::CreateOutcome::Created(first) =
            crate::admins::create(&database, first, &host()).await.unwrap()
        else {
            panic!("expected first admin to be created")
        };
        assert!(first.may_grant);
        let legacy = format!("/{}/GrantPermission", database::queries::admin_logs::LEGACY_SERVICE);
        client
            .execute("UPDATE admin_user_permissions SET method = $1::text", &[&legacy])
            .await
            .unwrap();

        let second =
            prepared(prepare_with(&database, &hasher, "second@example.com").await.unwrap());
        let crate::admins::CreateOutcome::Created(second) =
            crate::admins::create(&database, second, &host()).await.unwrap()
        else {
            panic!("expected second admin to be created")
        };

        assert!(!second.may_grant);
        let count: i64 = client
            .query_one("SELECT count(*) FROM admin_user_permissions", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(count, 1);
    }

    fn email(text: &str) -> Result<crate::admins::Email, crate::admins::EmailError> {
        crate::admins::Email::try_from(text.to_owned())
    }

    #[test]
    fn an_email_has_one_at_with_something_on_each_side() {
        let longest = format!(
            "{}@example.com",
            "a".repeat(crate::admins::EMAIL_BYTES_MAX - "@example.com".len())
        );
        for text in
            ["admin@example.com", "a@b", "Admin+1@Example.com", "a!#$%&'*/=?^`{|}~@b", &longest]
        {
            assert_eq!(email(text).unwrap().as_str(), text);
        }
        assert_eq!(format!("{:?}", email("admin@example.com").unwrap()), "Email(..)");
    }

    #[test]
    fn an_email_that_breaks_a_rule_is_refused_for_it() {
        let longer = format!(
            "{}@example.com",
            "a".repeat(crate::admins::EMAIL_BYTES_MAX + 1 - "@example.com".len())
        );
        let refused: [(&str, crate::admins::EmailError); 14] = [
            (&longer, crate::admins::EmailError::TooLong),
            ("", crate::admins::EmailError::NotOneAt),
            ("admin", crate::admins::EmailError::NotOneAt),
            ("a@b@c", crate::admins::EmailError::NotOneAt),
            ("@example.com", crate::admins::EmailError::EmptyPart),
            ("admin@", crate::admins::EmailError::EmptyPart),
            ("@", crate::admins::EmailError::EmptyPart),
            ("admin @example.com", crate::admins::EmailError::NotPrintableAscii),
            ("admin@example.com\n", crate::admins::EmailError::NotPrintableAscii),
            ("admin\t@example.com", crate::admins::EmailError::NotPrintableAscii),
            ("admin\0@example.com", crate::admins::EmailError::NotPrintableAscii),
            ("admin\u{7f}@example.com", crate::admins::EmailError::NotPrintableAscii),
            ("admin\u{a0}@example.com", crate::admins::EmailError::NotPrintableAscii),
            ("são@paulo.br", crate::admins::EmailError::NotPrintableAscii),
        ];
        for (text, error) in refused {
            assert_eq!(email(text), Err(error), "{text:?}");
        }
    }

    #[tokio::test]
    async fn solo_bootstrap_grants_all_permissions_once_and_rejects_second_granter() {
        let (_test_database, database, client) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let hasher = hasher();
        let email = crate::admins::Email::try_from("solo@example.com".to_owned()).unwrap();

        let prepared =
            match crate::admins::prepare_solo(&database, &hasher, &cipher, &indexes, &email)
                .await
                .unwrap()
            {
                crate::admins::PrepareSoloOutcome::Prepared(prepared) => prepared,
                other => panic!("expected Prepared, got {:?}", std::mem::discriminant(&other)),
            };
        let second = crate::admins::Email::try_from("second@example.com".to_owned()).unwrap();
        let racing =
            match crate::admins::prepare_solo(&database, &hasher, &cipher, &indexes, &second)
                .await
                .unwrap()
            {
                crate::admins::PrepareSoloOutcome::Prepared(prepared) => prepared,
                other => panic!("expected Prepared, got {:?}", std::mem::discriminant(&other)),
            };
        let created = match crate::admins::create_solo(&database, prepared, &host()).await.unwrap()
        {
            crate::admins::CreateSoloOutcome::Created(created) => created,
            other => panic!("expected Created, got {:?}", std::mem::discriminant(&other)),
        };
        let methods: Vec<_> =
            created.granted.iter().map(|permission| permission.method()).collect();
        assert_eq!(methods, database::queries::admin_user_permissions::PermissionMethod::ALL);
        let count: i64 = client
            .query_one("SELECT count(*) FROM admin_user_permissions", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            usize::try_from(count).unwrap(),
            database::queries::admin_user_permissions::PermissionMethod::ALL.len()
        );

        let raced = crate::admins::create_solo(&database, racing, &host()).await.unwrap();
        assert!(matches!(raced, crate::admins::CreateSoloOutcome::GranterAlreadyExists));

        let refused = crate::admins::prepare_solo(&database, &hasher, &cipher, &indexes, &second)
            .await
            .unwrap();
        assert!(matches!(refused, crate::admins::PrepareSoloOutcome::GranterAlreadyExists));

        client.execute("UPDATE admin_users SET deactivated_at = now()", &[]).await.unwrap();
        let taken = crate::admins::prepare_solo(&database, &hasher, &cipher, &indexes, &email)
            .await
            .unwrap();
        assert!(matches!(taken, crate::admins::PrepareSoloOutcome::EmailTaken));

        let dup_email = crate::admins::Email::try_from("dup@example.com".to_owned()).unwrap();
        let first_dup =
            match crate::admins::prepare_solo(&database, &hasher, &cipher, &indexes, &dup_email)
                .await
                .unwrap()
            {
                crate::admins::PrepareSoloOutcome::Prepared(prepared) => prepared,
                other => panic!("expected Prepared, got {:?}", std::mem::discriminant(&other)),
            };
        let second_dup =
            match crate::admins::prepare_solo(&database, &hasher, &cipher, &indexes, &dup_email)
                .await
                .unwrap()
            {
                crate::admins::PrepareSoloOutcome::Prepared(prepared) => prepared,
                other => panic!("expected Prepared, got {:?}", std::mem::discriminant(&other)),
            };
        let made_dup = crate::admins::create_solo(&database, first_dup, &host()).await.unwrap();
        assert!(matches!(made_dup, crate::admins::CreateSoloOutcome::Created(_)));
        client.execute("UPDATE admin_users SET deactivated_at = now()", &[]).await.unwrap();
        let dup_taken = crate::admins::create_solo(&database, second_dup, &host()).await.unwrap();
        assert!(matches!(dup_taken, crate::admins::CreateSoloOutcome::EmailTaken));
    }

    #[tokio::test]
    async fn sync_permissions_grants_missing_idempotently_and_refuses_unknown_or_deactivated() {
        let (_test_database, database, client) = setup().await;
        let indexes = blind_index::testing::indexes();
        let missing = crate::admins::Email::try_from("missing@example.com".to_owned()).unwrap();
        assert_eq!(
            crate::admins::sync_permissions(&database, &indexes, &missing).await.unwrap(),
            crate::admins::SyncPermissionsOutcome::NotFound,
        );

        let first = made(create(&database, "Admin@Example.com").await);
        let email = crate::admins::Email::try_from("admin@example.com".to_owned()).unwrap();
        let synced = crate::admins::sync_permissions(&database, &indexes, &email).await.unwrap();
        let crate::admins::SyncPermissionsOutcome::Synced { public_id, granted } = synced else {
            panic!("expected Synced, got {synced:?}");
        };
        assert_eq!(public_id, first.created.public_id);
        let grant_permission =
            database::queries::admin_user_permissions::PermissionMethod::GrantPermission;
        let expected_missing: Vec<_> =
            database::queries::admin_user_permissions::PermissionMethod::ALL
                .into_iter()
                .filter(|method| *method != grant_permission)
                .collect();
        let methods: Vec<_> = granted.iter().map(|permission| permission.method()).collect();
        assert_eq!(methods, expected_missing);

        let rerun = crate::admins::sync_permissions(&database, &indexes, &email).await.unwrap();
        assert_eq!(
            rerun,
            crate::admins::SyncPermissionsOutcome::Synced { public_id, granted: Vec::new() },
        );

        client
            .execute(
                "UPDATE admin_users SET deactivated_at = now() WHERE public_id = $1::text::uuid",
                &[&public_id.to_string()],
            )
            .await
            .unwrap();
        assert_eq!(
            crate::admins::sync_permissions(&database, &indexes, &email).await.unwrap(),
            crate::admins::SyncPermissionsOutcome::Deactivated,
        );
    }

    #[tokio::test]
    async fn concurrent_recovery_grants_each_missing_method_once() {
        let setup = crate::admin_sessions::tests::setup().await;
        let other = crate::admin_permissions::tests::pod(&setup);
        let indexes = blind_index::testing::indexes();
        let email = email(crate::admin_sessions::tests::EMAIL).unwrap();
        setup.pass(std::time::Duration::from_secs(1));

        let (first, second) = tokio::join!(
            crate::admins::sync_permissions(&setup.database, &indexes, &email),
            crate::admins::sync_permissions(&other, &indexes, &email),
        );

        let mut counts = [first, second].map(|outcome| {
            let crate::admins::SyncPermissionsOutcome::Synced { granted, .. } = outcome.unwrap()
            else {
                panic!("the admin is active");
            };
            granted.len()
        });
        counts.sort_unstable();
        let methods = database::queries::admin_user_permissions::PermissionMethod::ALL;
        assert_eq!(counts, [0, methods.len() - 1]);
        let rows = setup
            .client
            .query("SELECT method::text FROM admin_user_permissions ORDER BY id", &[])
            .await
            .unwrap();
        let paths: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
        assert_eq!(paths, methods.map(|method| method.to_string()));
    }

    #[test]
    fn an_unreadable_email_is_named_without_its_text() {
        let email = crate::admins::Unreadable::Email(crate::admins::EmailError::NotPrintableAscii);
        let reason = crate::admins::EmailError::NotPrintableAscii;
        assert_eq!(email.to_string(), format!("invalid stored admin email: {reason}"));
    }

    async fn list(
        database: &database::Pool,
        cipher: &seal::Cipher,
        token: &crate::admin_sessions::Token,
        after: Option<database::types::AdminUserId>,
        active_only: bool,
    ) -> Result<
        Result<crate::admins::ListPage, crate::admin_permissions::PermissionRefused>,
        crate::admins::Unreadable,
    > {
        let permission = crate::admin_permissions::Permission::LIST_ADMINS;
        let listed = crate::admin_permissions::tests::run(
            database,
            token,
            permission,
            async |connection, permitted| {
                crate::admins::list(connection, permitted, cipher, after, active_only).await
            },
        );
        listed.await.unwrap().map_or_else(|refused| Ok(Err(refused)), |page| page.map(Ok))
    }

    #[tokio::test]
    async fn list_admins_decrypts_emails_filters_active_only_and_enforces_permission() {
        let setup = crate::admin_sessions::tests::setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let second =
            made(create_with(&setup.database, &setup.hasher, "Second@Example.com").await.unwrap());
        let signed_in = setup.signed_in(setup.password.expose()).await;
        let token = signed_in.token;

        let must_change = list(&setup.database, &cipher, &token, None, false).await;
        assert_eq!(
            must_change.unwrap(),
            Err(crate::admin_permissions::PermissionRefused::MustChangePassword,),
        );

        setup.pass(std::time::Duration::from_secs(1));
        let changed = setup
            .change_with(
                &token,
                setup.password.expose(),
                crate::admin_totp::Offered::Nothing,
                crate::admin_sessions::tests::NEW,
            )
            .await;
        assert!(matches!(changed, crate::admin_sessions::ChangePasswordOutcome::Changed));

        let forbidden = list(&setup.database, &cipher, &token, None, false).await.unwrap();
        assert_eq!(
            forbidden,
            Err(crate::admin_permissions::PermissionRefused::Forbidden(
                crate::admin_permissions::Permission::LIST_ADMINS
            ),),
        );

        let first_email =
            crate::admins::Email::try_from(crate::admin_sessions::tests::EMAIL.to_owned()).unwrap();
        let synced =
            crate::admins::sync_permissions(&setup.database, &indexes, &first_email).await.unwrap();
        assert!(matches!(synced, crate::admins::SyncPermissionsOutcome::Synced { .. }));

        setup
            .client
            .execute(
                "UPDATE admin_users SET deactivated_at = now() WHERE public_id = $1::text::uuid",
                &[&second.created.public_id.to_string()],
            )
            .await
            .unwrap();

        let all = list(&setup.database, &cipher, &token, None, false).await.unwrap();
        let Ok(all) = all else {
            panic!("expected Listed, got {all:?}");
        };
        assert_eq!(all.next_after, None);
        let emails: Vec<_> = all.admins.iter().map(|admin| admin.email.as_str()).collect();
        assert_eq!(emails, [crate::admin_sessions::tests::EMAIL, "Second@Example.com"]);
        assert!(all.admins[0].deactivated_at.is_none());
        assert!(all.admins[1].deactivated_at.is_some());

        let active = list(&setup.database, &cipher, &token, None, true).await.unwrap();
        let Ok(active) = active else {
            panic!("expected Listed, got {active:?}");
        };
        assert_eq!(active.admins.len(), 1);
        assert_eq!(active.admins[0].email.as_str(), crate::admin_sessions::tests::EMAIL);
        assert!(!format!("{active:?}").contains(crate::admin_sessions::tests::EMAIL));

        let malformed: seal::Ciphertext<seal::Sensitive> =
            seal::Seal::seal(&cipher, "invalid@example.com\n").unwrap();
        let changed = setup
            .client
            .execute(
                "UPDATE admin_users SET email = $1::bytea WHERE deactivated_at IS NOT NULL",
                &[&malformed.as_bytes()],
            )
            .await
            .unwrap();
        assert_eq!(changed, 1);
        let invalid = list(&setup.database, &cipher, &token, None, false).await;
        assert!(matches!(
            invalid,
            Err(crate::admins::Unreadable::Email(crate::admins::EmailError::NotPrintableAscii))
        ));
    }
}
