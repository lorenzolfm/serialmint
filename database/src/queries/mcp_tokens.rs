use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;
use sha2::Digest as _;

pub const LIFE_MAX: time::Duration = time::Duration::hours(720);

pub const NAME_BYTES_MAX: usize = 64;

pub const PAGE_ROWS: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const TOKEN_BYTES: usize = 32;

pub const DIGEST_BYTES: usize = 32;

const _: () = assert!(size_of::<sha2::digest::Output<sha2::Sha256>>() == DIGEST_BYTES);

#[derive(diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::Sha256)]
pub struct TokenDigest([u8; DIGEST_BYTES]);

impl std::fmt::Debug for TokenDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TokenDigest(..)")
    }
}

impl TokenDigest {
    #[must_use]
    pub fn digest(token: &[u8; TOKEN_BYTES]) -> Self {
        Self(sha2::Sha256::digest(token).into())
    }
}

crate::types::sql::delegate_to_sql!(
    TokenDigest as crate::schema::sql_types::Sha256 => Binary,
    |value| value.0.as_slice(),
);

#[derive(
    Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::McpTokenName)]
pub struct Name(String);

impl std::ops::Deref for Name {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAName;

impl std::fmt::Display for NotAName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "an MCP token's name is an ASCII letter or digit and up to {} more ASCII letters, \
             digits, spaces, '.', '_' and '-'",
            NAME_BYTES_MAX - 1
        )
    }
}

impl std::error::Error for NotAName {}

impl TryFrom<String> for Name {
    type Error = NotAName;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let [first, rest @ ..] = text.as_bytes() else {
            return Err(NotAName);
        };
        let plain =
            |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'.' | b'_' | b'-');
        if !first.is_ascii_alphanumeric()
            || !rest.iter().all(plain)
            || rest.len() > NAME_BYTES_MAX - 1
        {
            return Err(NotAName);
        }
        Ok(Self(text))
    }
}

crate::types::sql::delegate_to_sql!(
    Name as crate::schema::sql_types::McpTokenName => Text,
    |value| value.0.as_str(),
);

crate::types::sql::delegate_from_sql!(
    Name as crate::schema::sql_types::McpTokenName => Text(String),
    try_from "an mcp_token_name:",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAnExpiry {
    NotAfterNow,
    PastTheMax,
}

impl std::fmt::Display for NotAnExpiry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAfterNow => formatter.write_str("an MCP token expires after it is made"),
            Self::PastTheMax => write!(
                formatter,
                "an MCP token expires at most {} days after it is made",
                LIFE_MAX.whole_days()
            ),
        }
    }
}

impl std::error::Error for NotAnExpiry {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expiry(time::OffsetDateTime);

impl Expiry {
    pub fn check(at: time::OffsetDateTime, now: crate::TransactionAt) -> Result<Self, NotAnExpiry> {
        let at = at.truncate_to_microsecond();
        if at <= now.get() {
            return Err(NotAnExpiry::NotAfterNow);
        }
        if at > now.get() + LIFE_MAX {
            return Err(NotAnExpiry::PastTheMax);
        }
        Ok(Self(at))
    }
}

pub struct NewToken<'a> {
    pub name: &'a Name,
    pub digest: &'a TokenDigest,
    pub creator: crate::types::AdminUserId,
    pub expiry: Expiry,
}

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    token: NewToken<'_>,
) -> Result<crate::types::Uuidv7, crate::Error> {
    let NewToken { name, digest, creator, expiry: Expiry(expires_at) } = token;
    let now = connection.now();
    assert!(expires_at > now.get(), "{expires_at}: an expiry after now");
    let public_id = crate::types::Uuidv7::new(now);
    diesel::insert_into(crate::schema::mcp_tokens::table)
        .values((
            crate::schema::mcp_tokens::public_id.eq(public_id),
            crate::schema::mcp_tokens::name.eq(name),
            crate::schema::mcp_tokens::token_sha256.eq(digest),
            crate::schema::mcp_tokens::created_at.eq(now),
            crate::schema::mcp_tokens::created_by_admin_user_id.eq(creator),
            crate::schema::mcp_tokens::expires_at.eq(expires_at),
        ))
        .execute_one(connection)
        .await?;
    Ok(public_id)
}

fn unrevoked() -> diesel::dsl::IsNull<crate::schema::mcp_tokens::revoked_at> {
    crate::schema::mcp_tokens::revoked_at.is_null()
}

pub async fn unrevoked_name_exists(
    connection: &mut crate::ReadConnection<'_>,
    name: &Name,
) -> Result<bool, crate::Error> {
    let named = crate::schema::mcp_tokens::table
        .filter(crate::schema::mcp_tokens::name.eq(name.clone()))
        .filter(unrevoked());
    diesel::select(diesel::dsl::exists(named)).load_one(connection).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unended {
    pub id: crate::types::McpTokenId,
    pub public_id: crate::types::Uuidv7,
    pub name: Name,
    pub creator: crate::types::AdminUserId,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::mcp_tokens, check_for_backend(diesel::pg::Pg))]
struct UnendedRow {
    id: crate::types::McpTokenId,
    public_id: crate::types::Uuidv7,
    name: Name,
    created_by_admin_user_id: crate::types::AdminUserId,
}

pub async fn find_unended(
    connection: &mut crate::ReadConnection<'_>,
    digest: &TokenDigest,
) -> Result<Option<Unended>, crate::Error> {
    let now = connection.now();
    let found: Option<UnendedRow> = crate::schema::mcp_tokens::table
        .filter(crate::schema::mcp_tokens::token_sha256.eq(digest))
        .filter(unrevoked())
        .filter(crate::schema::mcp_tokens::expires_at.gt(now))
        .select(UnendedRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(found.map(|row| {
        let UnendedRow { id, public_id, name, created_by_admin_user_id: creator } = row;
        Unended { id, public_id, name, creator }
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State<Admin> {
    Active,
    Expired,
    Revoked { at: time::OffsetDateTime, by: Admin },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token<Admin> {
    pub id: crate::types::McpTokenId,
    pub public_id: crate::types::Uuidv7,
    pub name: Name,
    pub created_at: time::OffsetDateTime,
    pub creator: Admin,
    pub expires_at: time::OffsetDateTime,
    pub state: State<Admin>,
}

impl<Admin> Token<Admin> {
    pub fn map_admins<Named>(self, named: impl Fn(Admin) -> Named) -> Token<Named> {
        let Self { id, public_id, name, created_at, creator, expires_at, state } = self;
        let state = match state {
            State::Active => State::Active,
            State::Expired => State::Expired,
            State::Revoked { at, by } => State::Revoked { at, by: named(by) },
        };
        let creator = named(creator);
        Token { id, public_id, name, created_at, creator, expires_at, state }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::mcp_tokens, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::McpTokenId,
    public_id: crate::types::Uuidv7,
    name: Name,
    created_at: time::OffsetDateTime,
    created_by_admin_user_id: crate::types::AdminUserId,
    expires_at: time::OffsetDateTime,
    revoked_at: Option<time::OffsetDateTime>,
    revoked_by_admin_user_id: Option<crate::types::AdminUserId>,
}

impl Token<crate::types::AdminUserId> {
    fn from_row(row: Row, now: crate::TransactionAt) -> Self {
        let Row {
            id,
            public_id,
            name,
            created_at,
            created_by_admin_user_id: creator,
            expires_at,
            revoked_at,
            revoked_by_admin_user_id,
        } = row;
        let state = match (revoked_at, revoked_by_admin_user_id) {
            (None, None) if expires_at > now.get() => State::Active,
            (None, None) => State::Expired,
            (Some(at), Some(by)) => State::Revoked { at, by },
            (at, by) => {
                unreachable!("{}: revoked at {at:?} by {by:?}, one without the other", *id)
            },
        };
        Self { id, public_id, name, created_at, creator, expires_at, state }
    }
}

pub async fn find_by_public_id(
    connection: &mut crate::ReadConnection<'_>,
    public_id: crate::types::Uuidv7,
) -> Result<Option<Token<crate::types::AdminUserId>>, crate::Error> {
    let now = connection.now();
    let row: Option<Row> = crate::schema::mcp_tokens::table
        .filter(crate::schema::mcp_tokens::public_id.eq(public_id))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(row.map(|row| Token::from_row(row, now)))
}

pub async fn list_after(
    connection: &mut crate::ReadConnection<'_>,
    after: Option<crate::types::Uuidv7>,
) -> Result<crate::Page<Token<crate::types::AdminUserId>>, crate::Error> {
    let now = connection.now();
    let mut list = crate::schema::mcp_tokens::table
        .select(Row::as_select())
        .order(crate::schema::mcp_tokens::public_id)
        .into_boxed();
    if let Some(after) = after {
        list = list.filter(crate::schema::mcp_tokens::public_id.gt(after));
    }
    let page: crate::Page<Row> = list.load_page(connection, PAGE_ROWS).await?;
    let page = page.map(|row| Token::from_row(row, now));
    for pair in page.rows().windows(2) {
        assert!(*pair[0].public_id < *pair[1].public_id, "a page is in its tokens' order");
    }
    if let Some(after) = after {
        for token in page.rows() {
            assert!(*token.public_id > *after, "a page is of the tokens after {}", *after);
        }
    }
    Ok(page)
}

pub async fn revoke(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::McpTokenId,
    revoker: crate::types::AdminUserId,
) -> Result<(), crate::Error> {
    let now = connection.now();
    let token = crate::schema::mcp_tokens::table.find(id).filter(unrevoked());
    diesel::update(token)
        .set((
            crate::schema::mcp_tokens::token_sha256.eq(None::<TokenDigest>),
            crate::schema::mcp_tokens::revoked_at.eq(now),
            crate::schema::mcp_tokens::revoked_by_admin_user_id.eq(revoker),
        ))
        .execute_one(connection)
        .await
}
