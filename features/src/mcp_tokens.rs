use base64::Engine as _;

pub const PREFIX: &str = "serialmint_mcp_";

const SECRET_TEXT_BYTES: usize = 43;

const _: () =
    assert!(SECRET_TEXT_BYTES == (database::queries::mcp_tokens::TOKEN_BYTES * 4).div_ceil(3));

pub const TOKEN_TEXT_BYTES: usize = PREFIX.len() + SECRET_TEXT_BYTES;

type TokenBytes = [u8; database::queries::mcp_tokens::TOKEN_BYTES];

pub struct Token(Box<zeroize::Zeroizing<TokenBytes>>);

impl zeroize::ZeroizeOnDrop for Token {}

const _: fn(&Token) = |token| wipes(&*token.0);
const _: () = assert!(size_of::<Token>() == size_of::<usize>());

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAToken;

impl std::fmt::Display for NotAToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "an MCP token is '{PREFIX}' and {SECRET_TEXT_BYTES} characters of unpadded base64url"
        )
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
        let secret = text.strip_prefix(PREFIX).ok_or(NotAToken)?;
        if secret.len() != SECRET_TEXT_BYTES {
            return Err(NotAToken);
        }
        let mut bytes = Box::new(zeroize::Zeroizing::new([0; _]));
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode_slice(secret, &mut **bytes)
            .map_err(|_| NotAToken)?;
        assert_eq!(decoded, database::queries::mcp_tokens::TOKEN_BYTES, "a token's text is whole");
        Ok(Self(bytes))
    }

    #[must_use]
    pub fn to_text(&self) -> zeroize::Zeroizing<String> {
        let mut text = zeroize::Zeroizing::new(String::with_capacity(TOKEN_TEXT_BYTES));
        text.push_str(PREFIX);
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode_string(self.0.as_slice(), &mut text);
        assert_eq!(text.len(), TOKEN_TEXT_BYTES);
        assert_eq!(text.capacity(), TOKEN_TEXT_BYTES);
        text
    }

    pub(crate) fn digest(&self) -> database::queries::mcp_tokens::TokenDigest {
        database::queries::mcp_tokens::TokenDigest::digest(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    pub id: database::types::McpTokenId,
    pub public_id: database::types::Uuidv7,
    pub name: database::queries::mcp_tokens::Name,
    permissions: Vec<database::queries::admin_user_permissions::PermissionMethod>,
}

impl Live {
    #[must_use]
    pub fn may_call<T: crate::mcp_tools::Tool>(&self) -> bool {
        self.permissions.contains(&T::PERMISSION.method())
    }
}

pub(crate) async fn unended_with_its_admin(
    connection: &mut database::ReadConnection<'_>,
    digest: &database::queries::mcp_tokens::TokenDigest,
) -> Result<
    Option<(database::queries::mcp_tokens::Unended, database::queries::admin_users::ActiveAdmin)>,
    database::Error,
> {
    let unended = database::queries::mcp_tokens::find_unended(connection, digest).await?;
    let Some(token) = unended else {
        return Ok(None);
    };
    let creator = database::queries::admin_users::find(connection, token.creator).await?;
    Ok(creator.active().map(|creator| (token, creator)))
}

#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum AuthenticateOutcome {
    Live(Live),
    Refused,
}

pub async fn authenticate(
    database: &database::Pool,
    token: &Token,
) -> Result<AuthenticateOutcome, database::Error> {
    let digest = token.digest();
    let found = database.read(async move |connection| {
        let Some((token, creator)) = unended_with_its_admin(connection, &digest).await? else {
            return Ok(AuthenticateOutcome::Refused);
        };
        let permissions = crate::admin_permissions::of_active(connection, &creator).await?;
        let database::queries::mcp_tokens::Unended { id, public_id, name, creator: _ } = token;
        Ok(AuthenticateOutcome::Live(Live { id, public_id, name, permissions }))
    });
    found.await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Create {
    pub name: database::queries::mcp_tokens::Name,
    pub expires_at: time::OffsetDateTime,
}

pub struct Created {
    pub public_id: database::types::Uuidv7,
    pub token: Token,
}

#[must_use]
pub enum CreateOutcome<C = Created> {
    Created(C),
    Refused(crate::admin_permissions::Refused),
    NameTaken,
    Expiry(database::queries::mcp_tokens::NotAnExpiry),
}

pub async fn create(
    database: &database::Pool,
    keys: &crate::admin_step_up::Keys<'_, impl seal::Open>,
    session: &crate::admin_sessions::Token,
    proof: crate::admin_step_up::Proof,
    create: Create,
) -> Result<CreateOutcome, crate::admin_sessions::Error> {
    let fresh = match crate::admin_step_up::prove(database, keys, session, proof).await? {
        std::ops::ControlFlow::Continue(fresh) => fresh,
        std::ops::ControlFlow::Break(refused) => {
            let refused = crate::admin_permissions::Refused::StepUp(refused);
            return Ok(CreateOutcome::Refused(refused));
        },
    };
    let token = Token::generate().map_err(crate::admin_sessions::Error::NoRandomness)?;
    let (session, digest) = (session.digest(), token.digest());
    let created = database.write(async move |connection| {
        record_create(connection, &session, &fresh, &create, &digest).await
    });
    Ok(match created.await? {
        CreateOutcome::Created(public_id) => CreateOutcome::Created(Created { public_id, token }),
        CreateOutcome::Refused(refused) => CreateOutcome::Refused(refused),
        CreateOutcome::NameTaken => CreateOutcome::NameTaken,
        CreateOutcome::Expiry(error) => CreateOutcome::Expiry(error),
    })
}

async fn record_create(
    connection: &mut database::WriteConnection<'_>,
    session: &database::queries::admin_sessions::TokenDigest,
    fresh: &crate::admin_step_up::Fresh,
    create: &Create,
    digest: &database::queries::mcp_tokens::TokenDigest,
) -> Result<CreateOutcome<database::types::Uuidv7>, database::Error> {
    let Create { name, expires_at } = create;
    let permission = crate::admin_permissions::Permission::CREATE_MCP_TOKEN;
    let creating =
        crate::admin_permissions::fresh_admin(connection, session, fresh, permission).await?;
    let creating = match creating {
        std::ops::ControlFlow::Continue(creating) => creating,
        std::ops::ControlFlow::Break(refused) => return Ok(CreateOutcome::Refused(refused)),
    };
    let step_up = database::queries::admin_user_auth_attempts::StepUp::CreateMcpToken;
    let passed = match crate::admin_step_up::judge(connection, &creating, step_up).await? {
        std::ops::ControlFlow::Continue(passed) => passed,
        std::ops::ControlFlow::Break(refused) => {
            let refused = crate::admin_permissions::Refused::StepUp(refused);
            return Ok(CreateOutcome::Refused(refused));
        },
    };
    let expiry = match database::queries::mcp_tokens::Expiry::check(*expires_at, connection.now()) {
        Ok(expiry) => expiry,
        Err(error) => return Ok(CreateOutcome::Expiry(error)),
    };
    if database::queries::mcp_tokens::unrevoked_name_exists(connection, name).await? {
        return Ok(CreateOutcome::NameTaken);
    }
    crate::admin_step_up::record_passed(connection, passed).await?;
    let token = database::queries::mcp_tokens::NewToken {
        name,
        digest,
        creator: creating.admin().id(),
        expiry,
    };
    let public_id = database::queries::mcp_tokens::create(connection, token).await?;
    let made = database::queries::mcp_tokens::find_unended(connection, digest).await?;
    assert_eq!(
        made.map(|made| made.public_id),
        Some(public_id),
        "the token made is the unended one of its digest"
    );
    Ok(CreateOutcome::Created(public_id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum RevokeOutcome {
    Revoked,
    NotFound,
    AlreadyRevoked,
}

pub async fn revoke(
    connection: &mut database::WriteConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    public_id: database::types::Uuidv7,
) -> Result<RevokeOutcome, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::REVOKE_MCP_TOKEN);
    let found = database::queries::mcp_tokens::find_by_public_id(connection, public_id);
    let Some(token) = found.await? else {
        return Ok(RevokeOutcome::NotFound);
    };
    match token.state {
        database::queries::mcp_tokens::State::Active
        | database::queries::mcp_tokens::State::Expired => {},
        database::queries::mcp_tokens::State::Revoked { .. } => {
            return Ok(RevokeOutcome::AlreadyRevoked);
        },
    }
    database::queries::mcp_tokens::revoke(connection, token.id, permitted.admin().id()).await?;
    Ok(RevokeOutcome::Revoked)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub tokens: Vec<database::queries::mcp_tokens::Token<database::types::Uuidv7>>,
    pub next_after: Option<database::types::Uuidv7>,
}

pub async fn list(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    after: Option<database::types::Uuidv7>,
) -> Result<Page, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_MCP_TOKENS);
    let page = database::queries::mcp_tokens::list_after(connection, after).await?;
    let next_after = page.more_after().map(|token| token.public_id);
    let tokens = page.into_rows();
    let mut admin_user_ids: Vec<database::types::AdminUserId> = tokens
        .iter()
        .flat_map(|token| {
            let revoker = match token.state {
                database::queries::mcp_tokens::State::Active
                | database::queries::mcp_tokens::State::Expired => None,
                database::queries::mcp_tokens::State::Revoked { by, at: _ } => Some(by),
            };
            [Some(token.creator), revoker]
        })
        .flatten()
        .collect();
    admin_user_ids.sort_unstable_by_key(|id| **id);
    admin_user_ids.dedup();
    let named = database::queries::admin_users::public_ids(connection, &admin_user_ids);
    let named = named.await?;
    let public_id = |id: database::types::AdminUserId| {
        let found = named.iter().find(|named| named.id == id);
        found.map_or_else(
            || unreachable!("{}: a token's admin exists", *id),
            |named| named.public_id,
        )
    };
    let tokens = tokens.into_iter().map(|token| token.map_admins(public_id)).collect();
    Ok(Page { tokens, next_after })
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) const DAY: std::time::Duration = std::time::Duration::from_hours(24);

    fn name(text: &str) -> database::queries::mcp_tokens::Name {
        database::queries::mcp_tokens::Name::try_from(text.to_owned()).unwrap()
    }

    fn after(
        setup: &crate::admin_sessions::tests::Setup,
        life: std::time::Duration,
    ) -> time::OffsetDateTime {
        *setup.clock.lock().unwrap() + life
    }

    pub(crate) async fn granted(
        setup: &crate::admin_sessions::tests::Setup,
    ) -> crate::admin_permissions::tests::Signed {
        let first = crate::admin_permissions::tests::first(setup).await;
        crate::admin_permissions::tests::issued(setup, "granter@example.com").await;
        grant_all(setup).await;
        first
    }

    async fn grant_all(setup: &crate::admin_sessions::tests::Setup) {
        for method in ["CreateMcpToken", "ListMcpTokens", "RevokeMcpToken"] {
            grant(setup, method).await;
        }
    }

    pub(crate) async fn grant(setup: &crate::admin_sessions::tests::Setup, method: &str) {
        let grant = format!(
            "INSERT INTO admin_user_permissions (
               admin_user_id, method, granted_at, granted_by_admin_user_id
             )
             SELECT id, '/serialmint.admin.v1.AdminService/{method}', created_at,
               (SELECT min(id) FROM admin_users AS granter WHERE granter.id <> admin.id)
             FROM admin_users AS admin"
        );
        setup.client.batch_execute(&grant).await.unwrap();
    }

    pub(crate) async fn end_grants(
        setup: &crate::admin_sessions::tests::Setup,
        method: &str,
        ended: &str,
    ) {
        let at = crate::admin_sessions::tests::micros(*setup.clock.lock().unwrap());
        let end = format!(
            "UPDATE admin_user_permissions AS held SET {ended}
             FROM (SELECT to_timestamp({at} / 1000000.0) AS now) AS clock
             WHERE method = '/serialmint.admin.v1.AdminService/{method}'"
        );
        let changed = setup.client.execute(&end, &[]).await.unwrap();
        assert_ne!(changed, 0, "{method}: a grant to end");
    }

    async fn create_as(
        setup: &crate::admin_sessions::tests::Setup,
        by: &crate::admin_permissions::tests::Signed,
        password: &str,
        create: crate::mcp_tokens::Create,
    ) -> crate::mcp_tokens::CreateOutcome {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let proof = crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
            password: password::Password::try_from(password.to_owned()).unwrap(),
            offered: crate::admin_totp::Offered::Nothing,
            client_address: crate::admin_sessions::tests::client_address(),
        });
        let created =
            crate::mcp_tokens::create(&setup.database, &keys, &by.token, proof, create).await;
        created.unwrap()
    }

    pub(crate) async fn made(
        setup: &crate::admin_sessions::tests::Setup,
        by: &crate::admin_permissions::tests::Signed,
        text: &str,
        life: std::time::Duration,
    ) -> crate::mcp_tokens::Created {
        let create = crate::mcp_tokens::Create { name: name(text), expires_at: after(setup, life) };
        let password = crate::admin_sessions::tests::NEW;
        let crate::mcp_tokens::CreateOutcome::Created(created) =
            create_as(setup, by, password, create).await
        else {
            panic!("{text}: refused");
        };
        created
    }

    pub(crate) async fn token(
        setup: &crate::admin_sessions::tests::Setup,
    ) -> crate::mcp_tokens::Token {
        let by = granted(setup).await;
        grant(setup, "GetSolvency").await;
        made(setup, &by, "a token", DAY).await.token
    }

    async fn live(
        setup: &crate::admin_sessions::tests::Setup,
        token: &crate::mcp_tokens::Token,
    ) -> Option<String> {
        match crate::mcp_tokens::authenticate(&setup.database, token).await.unwrap() {
            crate::mcp_tokens::AuthenticateOutcome::Live(live) => Some((*live.name).to_owned()),
            crate::mcp_tokens::AuthenticateOutcome::Refused => None,
        }
    }

    async fn revoke(
        setup: &crate::admin_sessions::tests::Setup,
        by: &crate::admin_permissions::tests::Signed,
        public_id: database::types::Uuidv7,
    ) -> crate::mcp_tokens::RevokeOutcome {
        revoke_on(&setup.database, &by.token, public_id).await.unwrap()
    }

    async fn revoke_on(
        database: &database::Pool,
        session: &crate::admin_sessions::Token,
        public_id: database::types::Uuidv7,
    ) -> Result<crate::mcp_tokens::RevokeOutcome, crate::admin_permissions::PermissionRefused> {
        let permission = crate::admin_permissions::Permission::REVOKE_MCP_TOKEN;
        let revoked = crate::admin_permissions::tests::run(
            database,
            session,
            permission,
            async |connection, permitted| {
                crate::mcp_tokens::revoke(connection, permitted, public_id).await
            },
        );
        revoked.await.unwrap()
    }

    async fn list(
        setup: &crate::admin_sessions::tests::Setup,
        session: &crate::admin_sessions::Token,
        after: Option<database::types::Uuidv7>,
    ) -> Result<crate::mcp_tokens::Page, crate::admin_permissions::PermissionRefused> {
        let permission = crate::admin_permissions::Permission::LIST_MCP_TOKENS;
        let listed = crate::admin_permissions::tests::run(
            &setup.database,
            session,
            permission,
            async |connection, permitted| {
                crate::mcp_tokens::list(connection, permitted, after).await
            },
        );
        listed.await.unwrap()
    }

    async fn page(
        setup: &crate::admin_sessions::tests::Setup,
        by: &crate::admin_permissions::tests::Signed,
        after: Option<database::types::Uuidv7>,
    ) -> crate::mcp_tokens::Page {
        list(setup, &by.token, after).await.unwrap()
    }

    #[test]
    fn a_token_s_text_is_its_prefix_and_32_bytes_and_reads_back() {
        let token = crate::mcp_tokens::Token::generate().unwrap();
        let text = token.to_text();
        assert!(text.starts_with("serialmint_mcp_"), "a readable prefix");
        assert_eq!(text.len(), crate::mcp_tokens::TOKEN_TEXT_BYTES);
        let read = crate::mcp_tokens::Token::from_text(&text).unwrap();
        assert_eq!(*read.to_text(), *text);
        assert_ne!(*crate::mcp_tokens::Token::generate().unwrap().to_text(), *text);

        let secret = &text[crate::mcp_tokens::PREFIX.len()..];
        for other in [
            String::new(),
            secret.to_owned(),
            format!("SERIALMINT_MCP_{secret}"),
            format!("serialmint_mcp_{}", &secret[1..]),
            format!("serialmint_mcp_{secret}A"),
            format!("serialmint_mcp_{secret}="),
            format!("serialmint_mcp_{}+", &secret[1..]),
            format!("serialmint_mcp_{}B", "A".repeat(42)),
        ] {
            let refused = crate::mcp_tokens::Token::from_text(&other).err();
            assert_eq!(refused, Some(crate::mcp_tokens::NotAToken));
        }
        assert_eq!(
            crate::mcp_tokens::NotAToken.to_string(),
            "an MCP token is 'serialmint_mcp_' and 43 characters of unpadded base64url"
        );
    }

    #[tokio::test]
    async fn a_token_is_stored_as_its_digest_and_lives_until_it_expires() {
        let setup = crate::admin_sessions::tests::setup().await;
        let by = granted(&setup).await;
        let created = made(&setup, &by, "a token", DAY).await;

        let select = "SELECT token_sha256::bytea, public_id::text, created_by_admin_user_id
                      FROM mcp_tokens";
        let row = setup.client.query_one(select, &[]).await.unwrap();
        let digest: [u8; 32] = sha2::Digest::finalize(sha2::Digest::chain_update(
            <sha2::Sha256 as sha2::Digest>::new(),
            created.token.0.as_slice(),
        ))
        .into();
        assert_eq!(row.get::<_, Vec<u8>>(0), digest);
        assert_eq!(row.get::<_, String>(1), created.public_id.to_string());
        assert_eq!(live(&setup, &created.token).await, Some("a token".to_owned()));
        let unknown = crate::mcp_tokens::Token::generate().unwrap();
        assert_eq!(live(&setup, &unknown).await, None);

        setup.pass(std::time::Duration::from_micros(24 * 3600 * 1_000_000 - 1));
        assert!(live(&setup, &created.token).await.is_some());
        setup.pass(std::time::Duration::from_micros(1));
        assert_eq!(live(&setup, &created.token).await, None);
        let listed = page_as_fresh(&setup).await;
        assert_eq!(listed, [database::queries::mcp_tokens::State::Expired]);
    }

    async fn page_as_fresh(
        setup: &crate::admin_sessions::tests::Setup,
    ) -> Vec<database::queries::mcp_tokens::State<database::types::AdminUserId>> {
        let listed = setup.database.read(async |connection| {
            database::queries::mcp_tokens::list_after(connection, None).await
        });
        listed.await.unwrap().into_rows().into_iter().map(|token| token.state).collect()
    }

    #[tokio::test]
    async fn a_token_expires_after_now_and_within_30_days() {
        let setup = crate::admin_sessions::tests::setup().await;
        let by = granted(&setup).await;
        let longest = database::queries::mcp_tokens::LIFE_MAX;
        let (microsecond, nanosecond) = (time::Duration::MICROSECOND, time::Duration::NANOSECOND);
        let now = *setup.clock.lock().unwrap();
        for (life, refused) in [
            (-microsecond, Some(database::queries::mcp_tokens::NotAnExpiry::NotAfterNow)),
            (time::Duration::ZERO, Some(database::queries::mcp_tokens::NotAnExpiry::NotAfterNow)),
            (nanosecond, Some(database::queries::mcp_tokens::NotAnExpiry::NotAfterNow)),
            (microsecond, None),
            (longest, None),
            (longest + microsecond, Some(database::queries::mcp_tokens::NotAnExpiry::PastTheMax)),
        ] {
            let create = crate::mcp_tokens::Create {
                name: name(&format!("t{}", life.whole_nanoseconds()).replace('-', "_")),
                expires_at: now + life,
            };
            let created = create_as(&setup, &by, crate::admin_sessions::tests::NEW, create).await;
            let found = match created {
                crate::mcp_tokens::CreateOutcome::Created(_) => None,
                crate::mcp_tokens::CreateOutcome::Expiry(error) => Some(error),
                crate::mcp_tokens::CreateOutcome::Refused(_)
                | crate::mcp_tokens::CreateOutcome::NameTaken => panic!("{life}"),
            };
            assert_eq!(found, refused, "{life}");
        }
    }

    #[tokio::test]
    async fn a_revoked_token_is_refused_and_frees_its_name_and_an_expired_one_does_not() {
        let setup = crate::admin_sessions::tests::setup().await;
        let by = granted(&setup).await;
        let created = made(&setup, &by, "a token", DAY).await;
        let again =
            || crate::mcp_tokens::Create { name: name("a token"), expires_at: after(&setup, DAY) };
        let new = crate::admin_sessions::tests::NEW;
        let taken = create_as(&setup, &by, new, again()).await;
        assert!(matches!(taken, crate::mcp_tokens::CreateOutcome::NameTaken));

        setup.pass(std::time::Duration::from_secs(1));
        let revoked_at = *setup.clock.lock().unwrap();
        let revoked = revoke(&setup, &by, created.public_id).await;
        assert_eq!(revoked, crate::mcp_tokens::RevokeOutcome::Revoked);

        assert_eq!(live(&setup, &created.token).await, None);
        let revoked = revoke(&setup, &by, created.public_id).await;
        assert_eq!(revoked, crate::mcp_tokens::RevokeOutcome::AlreadyRevoked);
        let unknown = revoke(&setup, &by, by.public_id).await;
        assert_eq!(unknown, crate::mcp_tokens::RevokeOutcome::NotFound);
        let remade = made(&setup, &by, "a token", DAY).await;
        let listed = page(&setup, &by, None).await;
        let states: Vec<_> = listed
            .tokens
            .iter()
            .map(|token| (token.public_id, token.creator, token.state))
            .collect();
        let state =
            database::queries::mcp_tokens::State::Revoked { at: revoked_at, by: by.public_id };
        assert_eq!(
            states,
            [
                (created.public_id, by.public_id, state),
                (remade.public_id, by.public_id, database::queries::mcp_tokens::State::Active),
            ]
        );
        assert_eq!(listed.next_after, None);
        let rest = page(&setup, &by, Some(created.public_id)).await;
        assert_eq!(rest.tokens.len(), 1);
    }

    #[tokio::test]
    async fn an_expired_token_can_be_revoked() {
        let setup = crate::admin_sessions::tests::setup().await;
        let by = granted(&setup).await;
        let second = std::time::Duration::from_secs(1);
        let created = made(&setup, &by, "a token", second).await;
        setup.pass(second);
        let taken =
            crate::mcp_tokens::Create { name: name("a token"), expires_at: after(&setup, DAY) };
        let taken = create_as(&setup, &by, crate::admin_sessions::tests::NEW, taken).await;
        assert!(matches!(taken, crate::mcp_tokens::CreateOutcome::NameTaken));
        let revoked = revoke(&setup, &by, created.public_id).await;
        assert_eq!(revoked, crate::mcp_tokens::RevokeOutcome::Revoked);
    }

    #[tokio::test]
    async fn a_token_dies_with_the_admin_that_made_it_and_not_with_another() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "other@example.com").await;
        grant_all(&setup).await;
        let of_first = made(&setup, &first, "first", DAY).await;
        let of_other = made(&setup, &other, "other", DAY).await;

        let email = crate::admins::Email::try_from("other@example.com".to_owned()).unwrap();
        let indexes = blind_index::testing::indexes();
        let deactivated =
            crate::admin_sessions::deactivate(&setup.database, &indexes, &email).await.unwrap();

        assert!(matches!(deactivated, crate::admin_sessions::DeactivateOutcome::Deactivated));
        assert!(live(&setup, &of_first.token).await.is_some());
        assert_eq!(live(&setup, &of_other.token).await, None);
    }

    #[tokio::test]
    async fn each_call_on_the_tokens_needs_a_session_a_changed_password_and_its_own_grant() {
        let setup = crate::admin_sessions::tests::setup().await;
        let by = crate::admin_permissions::tests::first(&setup).await;
        let create =
            || crate::mcp_tokens::Create { name: name("a token"), expires_at: after(&setup, DAY) };
        let new = crate::admin_sessions::tests::NEW;
        let refused = create_as(&setup, &by, new, create()).await;
        let creates = crate::admin_permissions::Permission::CREATE_MCP_TOKEN;
        assert!(matches!(
            refused,
            crate::mcp_tokens::CreateOutcome::Refused(crate::admin_permissions::Refused::Forbidden(
                refused
            )) if refused == creates
        ));
        let public_id = by.public_id;
        let forbidden =
            |permission| Some(crate::admin_permissions::PermissionRefused::Forbidden(permission));
        let taking = crate::admin_permissions::Permission::REVOKE_MCP_TOKEN;
        let revoked = revoke_on(&setup.database, &by.token, public_id).await;
        assert_eq!(revoked.err(), forbidden(taking));
        let lists = crate::admin_permissions::Permission::LIST_MCP_TOKENS;
        assert_eq!(list(&setup, &by.token, None).await.err(), forbidden(lists));
        let issued = crate::admin_permissions::tests::issued(&setup, "issued@example.com").await;
        let unchanged = issued.signed_in.token;

        grant_all(&setup).await;
        let refused = create_as(&setup, &by, "not the password", create()).await;
        assert!(matches!(
            refused,
            crate::mcp_tokens::CreateOutcome::Refused(crate::admin_permissions::Refused::StepUp(_))
        ));
        let count = "SELECT count(*) FROM mcp_tokens";
        let made: i64 = setup.client.query_one(count, &[]).await.unwrap().get(0);
        assert_eq!(made, 0);

        let must_change = Some(crate::admin_permissions::PermissionRefused::MustChangePassword);
        assert_eq!(list(&setup, &unchanged, None).await.err(), must_change);
        let revoked = revoke_on(&setup.database, &unchanged, public_id).await;
        assert_eq!(revoked.err(), must_change);
        let nobody = crate::admin_sessions::Token::from_text(&"A".repeat(43)).unwrap();
        let no_session = Some(crate::admin_permissions::PermissionRefused::NoSession);
        assert_eq!(list(&setup, &nobody, None).await.err(), no_session);
        let revoked = revoke_on(&setup.database, &nobody, public_id).await;
        assert_eq!(revoked.err(), no_session);
    }

    #[tokio::test]
    async fn two_creates_of_one_name_at_once_on_two_pods_make_one_token() {
        let setup = crate::admin_sessions::tests::setup().await;
        let by = granted(&setup).await;
        let pods = [
            crate::admin_permissions::tests::pod(&setup),
            crate::admin_permissions::tests::pod(&setup),
        ];
        let session = by.token.digest();
        for round in 0..5 {
            let nothing = crate::admin_totp::Offered::Nothing;
            let fresh =
                crate::admin_step_up::tests::fresh_with(&setup.database, &by.token, nothing).await;
            let create = crate::mcp_tokens::Create {
                name: name(&format!("round {round}")),
                expires_at: after(&setup, DAY),
            };
            let barrier = tokio::sync::Barrier::new(2);
            let on = async |pod: &database::Pool| {
                let digest = crate::mcp_tokens::Token::generate().unwrap().digest();
                barrier.wait().await;
                let created = pod.write(async |connection| {
                    let create = (&create, &digest);
                    crate::mcp_tokens::record_create(
                        connection, &session, &fresh, create.0, create.1,
                    )
                    .await
                });
                created.await.unwrap()
            };

            let (one, two) = tokio::join!(on(&pods[0]), on(&pods[1]));

            let made = [&one, &two]
                .into_iter()
                .filter(|made| matches!(made, crate::mcp_tokens::CreateOutcome::Created(_)));
            let taken = [&one, &two]
                .into_iter()
                .filter(|made| matches!(made, crate::mcp_tokens::CreateOutcome::NameTaken));
            assert_eq!((made.count(), taken.count()), (1, 1), "round {round}");
        }
        let count = "SELECT count(*) FROM mcp_tokens";
        let made: i64 = setup.client.query_one(count, &[]).await.unwrap().get(0);
        assert_eq!(made, 5);
    }

    #[tokio::test]
    async fn two_revokes_of_one_token_at_once_on_two_pods_revoke_it_once() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "other@example.com").await;
        grant_all(&setup).await;
        let pods = [
            crate::admin_permissions::tests::pod(&setup),
            crate::admin_permissions::tests::pod(&setup),
        ];
        for round in 0..5 {
            let created = made(&setup, &first, &format!("round {round}"), DAY).await;
            let barrier = tokio::sync::Barrier::new(2);
            let on = async |pod: &database::Pool, by: &crate::admin_sessions::Token| {
                barrier.wait().await;
                revoke_on(pod, by, created.public_id).await.unwrap()
            };

            let (one, two) = tokio::join!(on(&pods[0], &first.token), on(&pods[1], &other.token));

            let mut outcomes = [one, two];
            outcomes.sort_by_key(|outcome| *outcome != crate::mcp_tokens::RevokeOutcome::Revoked);
            assert_eq!(
                outcomes,
                [
                    crate::mcp_tokens::RevokeOutcome::Revoked,
                    crate::mcp_tokens::RevokeOutcome::AlreadyRevoked,
                ],
                "round {round}"
            );
        }
    }
}
