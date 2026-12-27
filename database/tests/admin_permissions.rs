#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

fn start() -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp_nanos(1_762_600_000_123_456_000)
        .unwrap_or_else(|error| unreachable!("a time of 2026: {error}"))
}

struct Setup {
    test_database: database::testing::TestDatabase,
    database: database_runtime::Database,
    clock: std::sync::Arc<std::sync::Mutex<time::OffsetDateTime>>,
}

impl Setup {
    fn pass(&self, by: time::Duration) {
        let mut now = self.clock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *now += by;
    }

    fn now(&self) -> time::OffsetDateTime {
        *self.clock.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

async fn setup() -> Result<Setup, database::BuildError> {
    let test_database = database::testing::test_database().await;
    let clock = std::sync::Arc::new(std::sync::Mutex::new(start()));
    let read = std::sync::Arc::clone(&clock);
    let (database, _close) = database_runtime::Database::build_with_clock(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        std::sync::Arc::new(move || {
            *read.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        }),
        database::Budgeting::WhenScoped,
    );
    Ok(Setup { test_database, database, clock })
}

async fn made(
    setup: &Setup,
    email: &str,
    at_creation: bool,
) -> Result<
    (database::queries::admin_users::Created, Option<database::types::AdminPermissionId>),
    Box<dyn std::error::Error>,
> {
    let sealed = seal::testing::cipher().seal(email)?;
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot()?.hash(&password::Password::generate()?)?;
    let tag = database::queries::admin_users::EmailBlindIndex::generate(
        &blind_index::testing::indexes(),
        email,
    );
    let host =
        database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())?;
    let created = setup.database.write(async move |connection| {
        let created =
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host).await?;
        if !at_creation {
            return Ok((created, None));
        }
        let granted =
            database::queries::admin_user_permissions::grant_at_creation(connection, created.id);
        Ok((created, Some(granted.await?)))
    });
    let created = created.await?;
    setup.pass(time::Duration::seconds(1));
    Ok(created)
}

async fn admin(
    setup: &Setup,
    email: &str,
) -> Result<database::queries::admin_users::Created, Box<dyn std::error::Error>> {
    Ok(made(setup, email, false).await?.0)
}

async fn root(
    setup: &Setup,
    email: &str,
) -> Result<
    (database::queries::admin_users::Created, database::types::AdminPermissionId),
    Box<dyn std::error::Error>,
> {
    let (created, granted) = made(setup, email, true).await?;
    let granted = granted.ok_or("a root is granted at its creation")?;
    Ok((created, granted))
}

const METHODS: [database::queries::admin_user_permissions::PermissionMethod; 22] =
    database::queries::admin_user_permissions::PermissionMethod::ALL;

const GRANT: database::queries::admin_user_permissions::PermissionMethod =
    database::queries::admin_user_permissions::PermissionMethod::GrantPermission;

const REVOKE: database::queries::admin_user_permissions::PermissionMethod =
    database::queries::admin_user_permissions::PermissionMethod::RevokePermission;

const LIST: database::queries::admin_user_permissions::PermissionMethod =
    database::queries::admin_user_permissions::PermissionMethod::ListPermissions;

const fn stored(
    method: database::queries::admin_user_permissions::PermissionMethod,
) -> database::queries::admin_user_permissions::StoredMethod {
    database::queries::admin_user_permissions::StoredMethod::Current(method)
}

fn fresh(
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

fn client_address() -> database::queries::admin_user_auth_attempts::ClientAddress {
    database::queries::admin_user_auth_attempts::ClientAddress::from(std::net::IpAddr::V4(
        std::net::Ipv4Addr::new(203, 0, 113, 7),
    ))
}

async fn grant(
    setup: &Setup,
    to: database::types::AdminUserId,
    method: database::queries::admin_user_permissions::PermissionMethod,
    by: database::types::AdminUserId,
    expires_at: Option<time::OffsetDateTime>,
) -> Result<database::types::AdminPermissionId, database::Error> {
    let granted = setup.database.write(async move |connection| {
        let attempt = fresh(database::queries::admin_user_auth_attempts::StepUp::GrantPermission);
        database::queries::admin_user_auth_attempts::record(
            connection,
            by,
            attempt,
            client_address(),
        )
        .await?;
        database::queries::admin_user_permissions::grant(connection, to, method, by, expires_at)
            .await
    });
    granted.await
}

async fn live(
    setup: &Setup,
    of: database::types::AdminUserId,
    method: database::queries::admin_user_permissions::PermissionMethod,
) -> Result<Option<database::types::AdminPermissionId>, database::Error> {
    let found = setup.database.read(async move |connection| {
        database::queries::admin_user_permissions::live(connection, of, method).await
    });
    found.await
}

async fn held(
    setup: &Setup,
    method: database::queries::admin_user_permissions::PermissionMethod,
) -> Result<bool, database::Error> {
    let held = setup.database.read(async move |connection| {
        database::queries::admin_user_permissions::held_by_an_active_admin(connection, method).await
    });
    held.await
}

async fn revoke(
    setup: &Setup,
    id: database::types::AdminPermissionId,
    by: database::types::AdminUserId,
) -> Result<(), database::Error> {
    let revoked = setup.database.write(async move |connection| {
        let attempt = fresh(database::queries::admin_user_auth_attempts::StepUp::RevokePermission);
        database::queries::admin_user_auth_attempts::record(
            connection,
            by,
            attempt,
            client_address(),
        )
        .await?;
        database::queries::admin_user_permissions::revoke(connection, id, by).await
    });
    revoked.await
}

async fn granting(
    setup: &Setup,
) -> Result<
    (database::queries::admin_users::Created, database::queries::admin_users::Created),
    Box<dyn std::error::Error>,
> {
    let (first, _) = root(setup, "first@example.com").await?;
    let other = admin(setup, "other@example.com").await?;
    grant(setup, other.id, GRANT, first.id, None).await?;
    grant(setup, first.id, REVOKE, other.id, None).await?;
    Ok((first, other))
}

#[tokio::test]
async fn an_expiry_is_after_now_and_at_most_its_max_on() {
    let setup = setup().await.unwrap();
    let now = setup.now();
    let max = database::queries::admin_user_permissions::EXPIRY_MAX;
    let micro = time::Duration::microseconds(1);
    let at = database::queries::admin_user_permissions::Expiry::At;
    let never = database::queries::admin_user_permissions::Expiry::Never;
    let not_after_now = database::queries::admin_user_permissions::NotAnExpiry::NotAfterNow;
    let past_the_max = database::queries::admin_user_permissions::NotAnExpiry::PastTheMax;

    let checks = [
        (never, Ok(None)),
        (at(now - max), Err(not_after_now)),
        (at(now - micro), Err(not_after_now)),
        (at(now), Err(not_after_now)),
        (at(now + micro), Ok(Some(now + micro))),
        (at(now + max), Ok(Some(now + max))),
        (at(now + max + micro), Err(past_the_max)),
    ];

    for (expiry, expected) in checks {
        let checked =
            setup.database.read(async move |connection| Ok(expiry.check(connection.now())));
        assert_eq!(checked.await.unwrap(), expected, "{expiry:?}");
    }
    assert_eq!(max, time::Duration::hours(8760));
    assert_eq!(not_after_now.to_string(), "a grant expires after it is made");
    assert_eq!(past_the_max.to_string(), "a grant expires at most 8760 hours after it is made");
}

async fn live_methods(
    setup: &Setup,
    of: database::types::AdminUserId,
) -> Result<Vec<database::queries::admin_user_permissions::PermissionMethod>, database::Error> {
    let found = setup.database.read(async move |connection| {
        database::queries::admin_user_permissions::live_methods(connection, of).await
    });
    found.await
}

#[tokio::test]
async fn an_admin_s_live_methods_are_the_ones_the_gate_lets_it_call_by_name() {
    let setup = setup().await.unwrap();
    let (first, _) = granting(&setup).await.unwrap();
    let other = admin(&setup, "third@example.com").await.unwrap();
    let soon = setup.now() + time::Duration::minutes(10);
    assert_eq!(live_methods(&setup, other.id).await.unwrap(), []);

    let revoking = grant(&setup, other.id, REVOKE, first.id, None).await.unwrap();
    grant(&setup, other.id, LIST, first.id, Some(soon)).await.unwrap();

    assert_eq!(live_methods(&setup, other.id).await.unwrap(), [LIST, REVOKE]);
    setup.pass(-time::Duration::microseconds(1));
    assert_eq!(live_methods(&setup, other.id).await.unwrap(), []);
    setup.pass(time::Duration::minutes(10));
    assert_eq!(live_methods(&setup, other.id).await.unwrap(), [LIST, REVOKE]);
    setup.pass(time::Duration::microseconds(1));
    assert_eq!(live_methods(&setup, other.id).await.unwrap(), [REVOKE]);
    revoke(&setup, revoking, first.id).await.unwrap();
    assert_eq!(live_methods(&setup, other.id).await.unwrap(), []);
}

#[tokio::test]
async fn a_grant_is_live_for_its_admin_and_method_until_it_expires_or_is_revoked() {
    let setup = setup().await.unwrap();
    let (first, granter) = granting(&setup).await.unwrap();
    let other = admin(&setup, "third@example.com").await.unwrap();
    let soon = setup.now() + time::Duration::minutes(10);

    let expiring = grant(&setup, other.id, LIST, first.id, Some(soon)).await.unwrap();

    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), Some(expiring));
    assert_eq!(live(&setup, first.id, LIST).await.unwrap(), None);
    assert_eq!(live(&setup, granter.id, LIST).await.unwrap(), None);
    assert_eq!(live(&setup, other.id, REVOKE).await.unwrap(), None);
    setup.pass(-time::Duration::microseconds(1));
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), None);
    setup.pass(time::Duration::microseconds(1));
    setup.pass(time::Duration::minutes(10) - time::Duration::microseconds(1));
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), Some(expiring));
    setup.pass(time::Duration::microseconds(1));
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), None);
    let expired = revoke(&setup, expiring, first.id).await.unwrap_err();
    assert!(matches!(expired, database::Error::RowCount { .. }), "{expired:?}");
    let lasting = grant(&setup, other.id, LIST, first.id, None).await.unwrap();
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), Some(lasting));
    revoke(&setup, lasting, first.id).await.unwrap();
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), None);
    let twice = revoke(&setup, lasting, first.id).await.unwrap_err();
    assert!(matches!(twice, database::Error::RowCount { .. }), "{twice:?}");
}

async fn granted(
    setup: &Setup,
    of: database::types::AdminUserId,
    method: database::queries::admin_user_permissions::PermissionMethod,
) -> Result<Option<database::types::AdminPermissionId>, database::Error> {
    let found = setup.database.read(async move |connection| {
        database::queries::admin_user_permissions::granted(connection, of, method).await
    });
    found.await
}

#[tokio::test]
async fn a_grant_is_granted_before_it_is_live_until_it_expires_or_is_revoked() {
    let setup = setup().await.unwrap();
    let (first, granter) = granting(&setup).await.unwrap();
    let other = admin(&setup, "third@example.com").await.unwrap();
    let soon = setup.now() + time::Duration::minutes(10);

    let expiring = grant(&setup, other.id, LIST, first.id, Some(soon)).await.unwrap();

    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), Some(expiring));
    assert_eq!(granted(&setup, first.id, LIST).await.unwrap(), None);
    assert_eq!(granted(&setup, granter.id, LIST).await.unwrap(), None);
    assert_eq!(granted(&setup, other.id, REVOKE).await.unwrap(), None);
    setup.pass(-time::Duration::microseconds(1));
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), None);
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), Some(expiring));
    setup.pass(time::Duration::minutes(10));
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), Some(expiring));
    setup.pass(time::Duration::microseconds(1));
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), None);
    let lasting = grant(&setup, other.id, LIST, first.id, None).await.unwrap();
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), Some(lasting));
    revoke(&setup, lasting, first.id).await.unwrap();
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), None);
}

#[tokio::test]
async fn a_method_is_held_while_an_active_admin_has_a_live_grant_of_it() {
    let setup = setup().await.unwrap();

    assert!(!held(&setup, GRANT).await.unwrap());
    let (first, created) = root(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    assert_eq!(live(&setup, first.id, GRANT).await.unwrap(), Some(created));
    assert!(held(&setup, GRANT).await.unwrap());
    assert!(!held(&setup, LIST).await.unwrap());
    let soon = setup.now() + time::Duration::minutes(1);
    grant(&setup, other.id, LIST, first.id, Some(soon)).await.unwrap();
    assert!(held(&setup, LIST).await.unwrap());
    setup.pass(time::Duration::minutes(1));
    assert!(!held(&setup, LIST).await.unwrap());
    let deactivated = setup.database.write(async move |connection| {
        database::queries::admin_users::deactivate(connection, first.id).await
    });
    deactivated.await.unwrap();
    assert!(!held(&setup, GRANT).await.unwrap());
}

#[tokio::test]
async fn an_admin_is_found_by_its_public_id_and_named_by_it() {
    let setup = setup().await.unwrap();
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let unknown = uuid::Uuid::parse_str("01900000-0000-7000-8000-000000000000").unwrap();
    let unknown = database::types::Uuidv7::try_from(unknown).unwrap();

    let read = setup.database.read(async move |connection| {
        let found = database::queries::admin_users::find_by_public_id(connection, other.public_id);
        let found = found.await?.map(|admin| (admin.id, admin.public_id));
        let none = database::queries::admin_users::find_by_public_id(connection, unknown).await?;
        let named =
            database::queries::admin_users::public_ids(connection, &[first.id, other.id]).await?;
        Ok((found, none.is_none(), named))
    });
    let (found, none, mut named) = read.await.unwrap();

    assert_eq!(found, Some((other.id, other.public_id)));
    assert!(none);
    named.sort_by_key(|named| *named.id);
    let named: Vec<_> = named.iter().map(|named| (named.id, named.public_id)).collect();
    assert_eq!(named, [(first.id, first.public_id), (other.id, other.public_id)]);
}

#[tokio::test]
async fn an_admin_s_grants_are_paged_by_id_with_their_method() {
    let setup = setup().await.unwrap();
    let (first, _) = granting(&setup).await.unwrap();
    let other = admin(&setup, "third@example.com").await.unwrap();
    let rows = usize::from(database::queries::admin_user_permissions::PAGE_ROWS.get());
    for _ in 0..rows {
        let id = grant(&setup, other.id, LIST, first.id, None).await.unwrap();
        revoke(&setup, id, first.id).await.unwrap();
    }
    grant(&setup, other.id, GRANT, first.id, None).await.unwrap();

    let paged = setup.database.read(async move |connection| {
        let page = database::queries::admin_user_permissions::list_granted_to(
            connection,
            other.id,
            None,
            database::queries::admin_user_permissions::ListStatus::All,
        )
        .await?;
        let last = page.more_after().map(|grant| *grant.id);
        let rest = database::queries::admin_user_permissions::list_granted_to(
            connection,
            other.id,
            last,
            database::queries::admin_user_permissions::ListStatus::All,
        );
        Ok((page, last, rest.await?))
    });
    let (page, last, rest) = paged.await.unwrap();

    assert_eq!(page.rows().len(), rows);
    assert!(page.rows().iter().all(|grant| grant.method == stored(LIST)));
    assert!(page.rows().iter().all(|grant| grant.revocation.map(|by| by.by) == Some(first.id)));
    assert_eq!(last, page.rows().last().map(|grant| *grant.id));
    let [granted] = rest.rows() else {
        panic!("{} grants after the page", rest.rows().len());
    };
    assert_eq!(granted.method, stored(GRANT));
    let never = database::queries::admin_user_permissions::Expiry::Never;
    assert_eq!(
        granted.granter,
        database::queries::admin_user_permissions::Granter::Admin { by: first.id, expiry: never }
    );
    assert_eq!(granted.revocation, None);
    assert_eq!(rest.more_after(), None);
}

#[test]
fn a_permission_method_is_named_by_one_of_its_names_and_by_nothing_else() {
    for method in database::queries::admin_user_permissions::PermissionMethod::ALL {
        let named =
            database::queries::admin_user_permissions::PermissionMethod::named(method.name());
        assert_eq!(named, Some(method));
    }
    for name in
        ["ResolvePendingMelt", "SignIn", "Nothing", "", "ListCron", "ListCronss", "listCrons"]
    {
        let named = database::queries::admin_user_permissions::PermissionMethod::named(name);
        assert_eq!(named, None, "{name}");
    }
}

#[test]
fn a_stored_path_takes_current_or_legacy_service_while_name_of_path_takes_current_alone() {
    let current = format!("/{}/WhoAmI", database::queries::admin_logs::SERVICE);
    let legacy = format!("/{}/WhoAmI", database::queries::admin_logs::LEGACY_SERVICE);

    assert_eq!(database::queries::admin_logs::Method::name_of_path(&current), Some("WhoAmI"));
    assert_eq!(database::queries::admin_logs::Method::name_of_path(&legacy), None);
    assert_eq!(
        database::queries::admin_logs::Method::name_of_stored_path(&current),
        Some("WhoAmI")
    );
    assert_eq!(database::queries::admin_logs::Method::name_of_stored_path(&legacy), Some("WhoAmI"));
    for invalid in [
        "serialmint.admin.v1.AdminService/WhoAmI",
        "cashu_mint.admin.v1.AdminService/WhoAmI",
        "/serialmint.admin.v1.AdminService",
        "/cashu_mint.admin.v1.AdminService",
        "/other.admin.v1.AdminService/WhoAmI",
    ] {
        assert_eq!(database::queries::admin_logs::Method::name_of_path(invalid), None, "{invalid}");
        assert_eq!(
            database::queries::admin_logs::Method::name_of_stored_path(invalid),
            None,
            "{invalid}"
        );
    }
}

#[tokio::test]
async fn a_legacy_cashu_mint_grant_is_live_held_listed_and_revocable() {
    let setup = setup().await.unwrap();
    let (client, connection) =
        tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let first = admin(&setup, "first@example.com").await.unwrap();
    let other = admin(&setup, "other@example.com").await.unwrap();
    let legacy_grant =
        format!("/{}/GrantPermission", database::queries::admin_logs::LEGACY_SERVICE);
    let legacy_list = format!("/{}/ListPermissions", database::queries::admin_logs::LEGACY_SERVICE);
    let granted_at = std::time::SystemTime::from(setup.now());
    let first_id: i64 = client
        .query_one(
            "INSERT INTO admin_user_permissions (admin_user_id, method, granted_at)
             VALUES ($1, $2::text, $3)
             RETURNING id",
            &[&*first.id, &legacy_grant, &std::time::SystemTime::from(first.created_at)],
        )
        .await
        .unwrap()
        .get(0);
    let other_id: i64 = client
        .query_one(
            "INSERT INTO admin_user_permissions
               (admin_user_id, method, granted_at, granted_by_admin_user_id)
             VALUES ($1, $2::text, $3, $4)
             RETURNING id",
            &[&*other.id, &legacy_list, &granted_at, &*first.id],
        )
        .await
        .unwrap()
        .get(0);

    assert_eq!(live(&setup, first.id, GRANT).await.unwrap().map(|id| *id), Some(first_id));
    assert_eq!(granted(&setup, first.id, GRANT).await.unwrap().map(|id| *id), Some(first_id));
    assert_eq!(live(&setup, first.id, LIST).await.unwrap(), None);
    assert!(held(&setup, GRANT).await.unwrap());
    assert!(!held(&setup, REVOKE).await.unwrap());

    let other_live = live(&setup, other.id, LIST).await.unwrap().unwrap();
    assert_eq!(*other_live, other_id);
    assert_eq!(live_methods(&setup, other.id).await.unwrap(), [LIST]);
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), Some(other_live));

    let listed = setup
        .database
        .read(async move |connection| {
            let first_page = database::queries::admin_user_permissions::list_granted_to(
                connection,
                first.id,
                None,
                database::queries::admin_user_permissions::ListStatus::All,
            )
            .await?;
            let other_page = database::queries::admin_user_permissions::list_granted_to(
                connection,
                other.id,
                None,
                database::queries::admin_user_permissions::ListStatus::All,
            )
            .await?;
            Ok((first_page, other_page))
        })
        .await
        .unwrap();
    let (first_page, other_page) = listed;
    let [first_row] = first_page.rows() else {
        panic!("expected 1 grant for first, got {}", first_page.rows().len());
    };
    assert_eq!(first_row.method, stored(GRANT));
    assert_eq!(first_row.granter, database::queries::admin_user_permissions::Granter::AtCreation);
    let [other_row] = other_page.rows() else {
        panic!("expected 1 grant for other, got {}", other_page.rows().len());
    };
    assert_eq!(other_row.method, stored(LIST));
    assert_eq!(
        other_row.granter,
        database::queries::admin_user_permissions::Granter::Admin {
            by: first.id,
            expiry: database::queries::admin_user_permissions::Expiry::Never,
        }
    );

    revoke(&setup, other_live, first.id).await.unwrap();
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), None);
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), None);
    assert!(!held(&setup, LIST).await.unwrap());
    let after_revoke = setup
        .database
        .read(async move |connection| {
            database::queries::admin_user_permissions::list_granted_to(
                connection,
                other.id,
                None,
                database::queries::admin_user_permissions::ListStatus::All,
            )
            .await
        })
        .await
        .unwrap();
    let [revoked_row] = after_revoke.rows() else {
        panic!("expected 1 grant after revoke, got {}", after_revoke.rows().len());
    };
    assert_eq!(revoked_row.method, stored(LIST));
    assert_eq!(revoked_row.revocation.map(|revocation| revocation.by), Some(first.id));
}

#[tokio::test]
async fn grant_missing_inserts_only_unheld_methods_idempotently() {
    let setup = setup().await.unwrap();
    let (first, _) = root(&setup, "first@example.com").await.unwrap();
    let missing = setup
        .database
        .write(async move |connection| {
            let admin = database::queries::admin_users::find(connection, first.id).await?;
            let admin = admin.active().unwrap();
            database::queries::admin_user_permissions::grant_missing(connection, &admin).await
        })
        .await
        .unwrap();
    let expected: Vec<_> = database::queries::admin_user_permissions::PermissionMethod::ALL
        .into_iter()
        .filter(|method| *method != GRANT)
        .collect();
    assert_eq!(missing, expected);
    let page = setup
        .database
        .read(async move |connection| {
            database::queries::admin_user_permissions::list_granted_to(
                connection,
                first.id,
                None,
                database::queries::admin_user_permissions::ListStatus::All,
            )
            .await
        })
        .await
        .unwrap();
    let (bootstrap, recovered) = page.rows().split_first().unwrap();
    assert_eq!(bootstrap.granter, database::queries::admin_user_permissions::Granter::AtCreation);
    assert_eq!(recovered.len(), expected.len());
    for grant in recovered {
        assert_eq!(grant.granter, database::queries::admin_user_permissions::Granter::Host);
        assert_eq!(grant.granted_at, setup.now());
        let method = grant.method.current().unwrap();
        assert_eq!(live(&setup, first.id, method).await.unwrap(), Some(grant.id));
    }

    let rerun = setup
        .database
        .write(async move |connection| {
            let admin = database::queries::admin_users::find(connection, first.id).await?;
            let admin = admin.active().unwrap();
            database::queries::admin_user_permissions::grant_missing(connection, &admin).await
        })
        .await
        .unwrap();
    assert_eq!(rerun, Vec::new());
}

#[tokio::test]
async fn a_retired_grant_stays_listed_but_is_not_live_and_never_granted_again() {
    let retired = database::queries::admin_user_permissions::RetiredMethod::ResolvePendingMelt;
    let setup = setup().await.unwrap();
    let (first, _) = root(&setup, "first@example.com").await.unwrap();
    let recover = async || {
        setup
            .database
            .write(async move |connection| {
                let admin = database::queries::admin_users::find(connection, first.id).await?;
                let admin = admin.active().unwrap();
                database::queries::admin_user_permissions::grant_missing(connection, &admin).await
            })
            .await
            .unwrap()
    };
    assert_eq!(recover().await.len(), METHODS.len() - 1);
    let (client, connection) =
        tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    let connection = tokio::spawn(connection);
    let path = "/serialmint.admin.v1.AdminService/ResolvePendingMelt";
    let inserted = client
        .execute(
            "INSERT INTO admin_user_permissions (admin_user_id, method, granted_at)
             VALUES ($1, $2::text, $3)",
            &[&*first.id, &path, &std::time::SystemTime::from(setup.now())],
        )
        .await
        .unwrap();
    assert_eq!(inserted, 1);

    let methods = live_methods(&setup, first.id).await.unwrap();
    assert_eq!(methods.len(), METHODS.len());
    assert!(METHODS.iter().all(|method| methods.contains(method)), "{methods:?}");
    assert_eq!(recover().await, []);
    let page = setup
        .database
        .read(async move |connection| {
            database::queries::admin_user_permissions::list_granted_to(
                connection,
                first.id,
                None,
                database::queries::admin_user_permissions::ListStatus::All,
            )
            .await
        })
        .await
        .unwrap();
    let last = page.rows().last().unwrap();
    assert_eq!(
        last.method,
        database::queries::admin_user_permissions::StoredMethod::Retired(retired)
    );
    assert_eq!(last.method.to_string(), path);
    assert_eq!(last.method.current(), None);
    drop(client);
    connection.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_self_revoke_cannot_update_the_grant_even_through_the_query() {
    let setup = setup().await.unwrap();
    let (first, _) = granting(&setup).await.unwrap();
    let permission = live(&setup, first.id, REVOKE).await.unwrap().unwrap();

    let refused = revoke(&setup, permission, first.id).await.unwrap_err();

    assert!(matches!(refused, database::Error::RowCount { .. }), "{refused:?}");
    assert_eq!(live(&setup, first.id, REVOKE).await.unwrap(), Some(permission));
}

#[tokio::test]
async fn recovery_keeps_held_grants_and_replaces_revoked_and_expired_grants() {
    let setup = setup().await.unwrap();
    let (first, other) = granting(&setup).await.unwrap();
    let expires = setup.now() + time::Duration::seconds(1);
    let expiring = grant(&setup, other.id, LIST, first.id, Some(expires)).await.unwrap();
    let original = live(&setup, other.id, GRANT).await.unwrap().unwrap();
    let recover = async || {
        setup
            .database
            .write(async move |connection| {
                let admin = database::queries::admin_users::find(connection, other.id).await?;
                let admin = admin.active().unwrap();
                database::queries::admin_user_permissions::grant_missing(connection, &admin).await
            })
            .await
            .unwrap()
    };

    setup.pass(-time::Duration::microseconds(1));
    let added = recover().await;
    assert!(!added.contains(&GRANT));
    assert!(!added.contains(&LIST));
    assert_eq!(granted(&setup, other.id, LIST).await.unwrap(), Some(expiring));
    setup.pass(time::Duration::microseconds(1));
    revoke(&setup, original, first.id).await.unwrap();
    assert_eq!(recover().await, [GRANT]);
    assert_eq!(live(&setup, other.id, LIST).await.unwrap(), Some(expiring));

    setup.pass(time::Duration::seconds(1));
    assert_eq!(recover().await, [LIST]);
    let replacement = live(&setup, other.id, LIST).await.unwrap().unwrap();
    assert_ne!(replacement, expiring);
    assert_eq!(recover().await, Vec::new());
}

#[tokio::test]
async fn live_and_past_filters_partition_grants_and_live_fits_in_one_page() {
    const PAGES_MAX: usize = 16;

    let setup = setup().await.unwrap();
    let (first, _) = granting(&setup).await.unwrap();
    let other = admin(&setup, "history@example.com").await.unwrap();
    let rows = usize::from(database::queries::admin_user_permissions::PAGE_ROWS.get()) + 5;
    let mut expected_past = Vec::new();
    for _ in 0..rows {
        let id = grant(&setup, other.id, LIST, first.id, None).await.unwrap();
        revoke(&setup, id, first.id).await.unwrap();
        expected_past.push(*id);
    }

    let expiring = setup.now() + time::Duration::seconds(1);
    let expired_id = grant(&setup, other.id, REVOKE, first.id, Some(expiring)).await.unwrap();
    expected_past.push(*expired_id);

    let (client, connection) =
        tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    let connection = tokio::spawn(connection);
    let current_retired = format!("/{}/ResolvePendingMelt", database::queries::admin_logs::SERVICE);
    let legacy_retired =
        format!("/{}/ResolvePendingMelt", database::queries::admin_logs::LEGACY_SERVICE);
    let granted_at = std::time::SystemTime::from(setup.now());
    for path in [&current_retired, &legacy_retired] {
        let id: i64 = client
            .query_one(
                "INSERT INTO admin_user_permissions
                   (admin_user_id, method, granted_at, granted_by_admin_user_id)
                 VALUES ($1, $2::text, $3, $4)
                 RETURNING id",
                &[&*other.id, path, &granted_at, &*first.id],
            )
            .await
            .unwrap()
            .get(0);
        expected_past.push(id);
    }
    drop(client);
    connection.await.unwrap().unwrap();

    setup.pass(time::Duration::seconds(2));
    let live_never = grant(&setup, other.id, GRANT, first.id, None).await.unwrap();
    let future = setup.now() + time::Duration::hours(1);
    let live_future = grant(&setup, other.id, LIST, first.id, Some(future)).await.unwrap();

    let live_page = setup
        .database
        .read(async move |connection| {
            database::queries::admin_user_permissions::list_granted_to(
                connection,
                other.id,
                None,
                database::queries::admin_user_permissions::ListStatus::Live,
            )
            .await
        })
        .await
        .unwrap();
    let live_ids: Vec<_> = live_page.rows().iter().map(|grant| *grant.id).collect();
    assert_eq!(live_ids, [*live_never, *live_future]);
    assert_eq!(live_page.more_after(), None);

    let past_ids = setup
        .database
        .read(async move |connection| {
            let mut ids = Vec::new();
            let mut after = None;
            for _ in 0..PAGES_MAX {
                let page = database::queries::admin_user_permissions::list_granted_to(
                    connection,
                    other.id,
                    after,
                    database::queries::admin_user_permissions::ListStatus::Past,
                )
                .await?;
                ids.extend(page.rows().iter().map(|grant| *grant.id));
                match page.more_after() {
                    Some(last) => after = Some(*last.id),
                    None => return Ok(ids),
                }
            }
            panic!("past pagination exceeded {PAGES_MAX} pages");
        })
        .await
        .unwrap();
    assert_eq!(past_ids, expected_past);

    let all_ids = setup
        .database
        .read(async move |connection| {
            let mut ids = Vec::new();
            let mut after = None;
            for _ in 0..PAGES_MAX {
                let page = database::queries::admin_user_permissions::list_granted_to(
                    connection,
                    other.id,
                    after,
                    database::queries::admin_user_permissions::ListStatus::All,
                )
                .await?;
                ids.extend(page.rows().iter().map(|grant| *grant.id));
                match page.more_after() {
                    Some(last) => after = Some(*last.id),
                    None => return Ok(ids),
                }
            }
            panic!("all pagination exceeded {PAGES_MAX} pages");
        })
        .await
        .unwrap();
    let mut combined = expected_past;
    combined.extend([*live_never, *live_future]);
    assert_eq!(all_ids, combined);
}

const SEED_INDEX_PERMISSIONS: &str = "
    INSERT INTO admin_users (
      public_id, created_at, email, email_blind_index, created_on_host
    )
    SELECT
      ('01a1bb07-9a00-7e5f-8a6b-' || lpad(to_hex(n), 12, '0'))::uuid,
      TIMESTAMPTZ '2026-11-08 12:00:00+00',
      decode(rpad('0001', 62, '0'), 'hex'),
      decode(lpad(to_hex(n), 64, '0'), 'hex'),
      'serialmint-7d9f8b6c4-x2k8q'
    FROM generate_series(1, 101) AS n;
    INSERT INTO admin_user_permissions (
      admin_user_id, method, granted_at, granted_by_admin_user_id,
      revoked_at, revoked_by_admin_user_id
    )
    SELECT
      2 + (n % 100),
      '/serialmint.admin.v1.AdminService/ListPermissions',
      TIMESTAMPTZ '2026-11-08 12:00:00+00',
      1,
      TIMESTAMPTZ '2026-11-08 12:00:00+00',
      1
    FROM generate_series(0, 27999) AS n;
    INSERT INTO admin_user_permissions (
      admin_user_id, method, granted_at, granted_by_admin_user_id
    )
    VALUES (
      2,
      '/serialmint.admin.v1.AdminService/GrantPermission',
      TIMESTAMPTZ '2026-11-08 12:00:00+00',
      1
    );
    ANALYZE admin_users;
    ANALYZE admin_user_permissions";

#[tokio::test]
async fn list_granted_to_uses_indexes_without_sorting_for_live_and_past_queries() {
    let setup = setup().await.unwrap();
    let (client, connection) =
        tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    let connection = tokio::spawn(connection);
    client.batch_execute(SEED_INDEX_PERMISSIONS).await.unwrap();
    let target_id: i32 = client
        .query_one(
            "SELECT id FROM admin_users WHERE public_id = '01a1bb07-9a00-7e5f-8a6b-000000000002'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let now = std::time::SystemTime::from(
        time::OffsetDateTime::from_unix_timestamp(1_794_139_200).unwrap(),
    );
    let retired = format!("/{}/ResolvePendingMelt", database::queries::admin_logs::SERVICE);
    let legacy_retired =
        format!("/{}/ResolvePendingMelt", database::queries::admin_logs::LEGACY_SERVICE);

    let live_plan: String = client
        .query(
            "EXPLAIN SELECT p.id, p.method, p.granted_at, u.created_at,
                    p.granted_by_admin_user_id, p.expires_at,
                    p.revoked_at, p.revoked_by_admin_user_id
             FROM admin_user_permissions p
             INNER JOIN admin_users u ON u.id = p.admin_user_id
             WHERE p.admin_user_id = $1
               AND p.revoked_at IS NULL
               AND (p.expires_at IS NULL OR p.expires_at > $2)
               AND p.method <> $3::text
               AND p.method <> $4::text
             ORDER BY p.id
             LIMIT 101",
            &[&target_id, &now, &retired, &legacy_retired],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        live_plan.contains("admin_user_permissions_unrevoked_by_admin_user"),
        "expected partial index scan for live query, got:\n{live_plan}"
    );
    assert!(!live_plan.contains("Sort"), "expected no sort node for live query, got:\n{live_plan}");

    let past_first_page_plan: String = client
        .query(
            "EXPLAIN SELECT p.id, p.method, p.granted_at, u.created_at,
                    p.granted_by_admin_user_id, p.expires_at,
                    p.revoked_at, p.revoked_by_admin_user_id
             FROM admin_user_permissions p
             INNER JOIN admin_users u ON u.id = p.admin_user_id
             WHERE p.admin_user_id = $1
               AND (
                 p.revoked_at IS NOT NULL
                 OR (p.expires_at IS NOT NULL AND p.expires_at <= $2)
                 OR p.method = $3::text
                 OR p.method = $4::text
               )
             ORDER BY p.id
             LIMIT 101",
            &[&target_id, &now, &retired, &legacy_retired],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        past_first_page_plan.contains("admin_user_permissions_by_admin_user"),
        "expected ordered index scan for first past page, got:\n{past_first_page_plan}"
    );
    assert!(
        !past_first_page_plan.contains("Sort"),
        "expected no sort node for first past page, got:\n{past_first_page_plan}"
    );

    let past_plan: String = client
        .query(
            "EXPLAIN SELECT p.id, p.method, p.granted_at, u.created_at,
                    p.granted_by_admin_user_id, p.expires_at,
                    p.revoked_at, p.revoked_by_admin_user_id
             FROM admin_user_permissions p
             INNER JOIN admin_users u ON u.id = p.admin_user_id
             WHERE p.admin_user_id = $1
               AND p.id > $2
               AND (
                 p.revoked_at IS NOT NULL
                 OR (p.expires_at IS NOT NULL AND p.expires_at <= $3)
                 OR p.method = $4::text
                 OR p.method = $5::text
               )
             ORDER BY p.id
             LIMIT 101",
            &[&target_id, &10_i64, &now, &retired, &legacy_retired],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<_, String>(0))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        past_plan.contains("admin_user_permissions_by_admin_user"),
        "expected ordered index scan for past query, got:\n{past_plan}"
    );
    assert!(!past_plan.contains("Sort"), "expected no sort node for past query, got:\n{past_plan}");

    drop(client);
    connection.await.unwrap().unwrap();
}
