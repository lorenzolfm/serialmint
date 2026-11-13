use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub type EmailClass = seal::Sensitive;

pub type EmailBlindIndex = blind_index::AdminEmailLowerBlindIndex;

#[derive(Debug, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::Argon2idHash)]
pub struct PasswordHash<'hash>(&'hash str);

impl<'hash> From<&'hash password::Hash> for PasswordHash<'hash> {
    fn from(hash: &'hash password::Hash) -> Self {
        Self(hash.as_str())
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::Argon2idHash, diesel::pg::Pg>
    for PasswordHash<'_>
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Text, diesel::pg::Pg>::to_sql(
            self.0,
            &mut out.reborrow(),
        )
    }
}

pub const HOST_SIZE_MAX: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::Hostname)]
pub struct Host(String);

impl std::ops::Deref for Host {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::fmt::Display for Host {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    Empty,
    TooLong,
    NotOfAHostname,
}

impl std::fmt::Display for HostError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("a hostname is empty"),
            Self::TooLong => write!(formatter, "a hostname is at most {HOST_SIZE_MAX} bytes"),
            Self::NotOfAHostname => formatter.write_str(
                "a hostname is of letters, digits, '.' and '-', and starts with a letter or digit",
            ),
        }
    }
}

impl std::error::Error for HostError {}

impl TryFrom<String> for Host {
    type Error = HostError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let Some(&first) = text.as_bytes().first() else {
            return Err(HostError::Empty);
        };
        if text.len() > HOST_SIZE_MAX {
            return Err(HostError::TooLong);
        }
        let rest = text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte));
        if !first.is_ascii_alphanumeric() || !rest {
            return Err(HostError::NotOfAHostname);
        }
        Ok(Self(text))
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::Hostname, diesel::pg::Pg> for Host {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Text, diesel::pg::Pg>::to_sql(
            self.0.as_str(),
            &mut out.reborrow(),
        )
    }
}

#[derive(
    Debug, Clone, PartialEq, diesel::deserialize::Queryable, diesel::expression::Selectable,
)]
#[diesel(table_name = crate::schema::admin_users, check_for_backend(diesel::pg::Pg))]
pub struct Created {
    pub public_id: crate::types::Uuidv7,
    pub created_at: time::OffsetDateTime,
}

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    email: &seal::Ciphertext<EmailClass>,
    email_blind_index: &EmailBlindIndex,
    password_hash: &password::Hash,
    created_on_host: &Host,
) -> Result<Created, crate::Error> {
    let now = connection.now();
    let public_id = crate::types::Uuidv7::new(now);
    let insert = diesel::insert_into(crate::schema::admin_users::table).values((
        crate::schema::admin_users::public_id.eq(public_id),
        crate::schema::admin_users::created_at.eq(now),
        crate::schema::admin_users::email.eq(crate::types::SealedBytea::from(email)),
        crate::schema::admin_users::email_blind_index
            .eq(crate::types::BlindIndex::from(email_blind_index)),
        crate::schema::admin_users::password_hash.eq(PasswordHash::from(password_hash)),
        crate::schema::admin_users::created_on_host.eq(created_on_host),
    ));
    let stored: Created = insert.returning(Created::as_returning()).get_one(connection).await?;
    assert_eq!(stored, Created { public_id, created_at: now.get() });
    Ok(stored)
}

pub async fn exists_by_email_blind_index(
    connection: &mut crate::ReadConnection<'_>,
    email_blind_index: &EmailBlindIndex,
) -> Result<bool, crate::Error> {
    let email_blind_index = crate::types::BlindIndex::from(email_blind_index);
    let find = crate::schema::admin_users::table
        .filter(crate::schema::admin_users::email_blind_index.eq(email_blind_index));
    diesel::select(diesel::dsl::exists(find)).load_one(connection).await
}
