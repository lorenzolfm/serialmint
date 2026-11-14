use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub type EmailClass = seal::Sensitive;

pub type EmailBlindIndex = blind_index::AdminEmailLowerBlindIndex;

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

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_users, check_for_backend(diesel::pg::Pg))]
struct Made {
    id: crate::types::AdminUserId,
    public_id: crate::types::Uuidv7,
    created_at: time::OffsetDateTime,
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
        crate::schema::admin_users::created_on_host.eq(created_on_host),
        crate::schema::admin_users::failed_sign_ins.eq(crate::types::NonNegativeInteger::ZERO),
    ));
    let made: Made = insert.returning(Made::as_returning()).get_one(connection).await?;
    let stored = Created { public_id: made.public_id, created_at: made.created_at };
    assert_eq!(stored, Created { public_id, created_at: now.get() });
    crate::queries::admin_user_passwords::issue_first(connection, made.id, password_hash).await?;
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

pub const LOCKOUT_FAILURES_MIN: i32 = 5;

pub const LOCKOUT_FIRST: std::time::Duration = std::time::Duration::from_mins(1);

pub const LOCKOUT_MAX: std::time::Duration = std::time::Duration::from_hours(1);

#[must_use]
pub fn lockout(failed_sign_ins: crate::types::NonNegativeInteger) -> Option<std::time::Duration> {
    let failed = *failed_sign_ins;
    if failed >= LOCKOUT_FAILURES_MIN {
        let doublings = u32::try_from(failed - LOCKOUT_FAILURES_MIN)
            .unwrap_or_else(|_| unreachable!("a count at its minimum or past it: {failed}"));
        let lockout = 2_u32
            .checked_pow(doublings)
            .and_then(|times| LOCKOUT_FIRST.checked_mul(times))
            .map_or(LOCKOUT_MAX, |lockout| lockout.min(LOCKOUT_MAX));
        assert!(lockout >= LOCKOUT_FIRST, "{lockout:?}");
        assert!(lockout <= LOCKOUT_MAX, "{lockout:?}");
        Some(lockout)
    } else {
        None
    }
}

#[derive(Debug, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_users, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::AdminUserId,
    public_id: crate::types::Uuidv7,
    created_at: time::OffsetDateTime,
    failed_sign_ins: crate::types::NonNegativeInteger,
    locked_until: Option<time::OffsetDateTime>,
    deactivated_at: Option<time::OffsetDateTime>,
}

#[derive(Debug)]
pub struct Admin {
    pub id: crate::types::AdminUserId,
    pub public_id: crate::types::Uuidv7,
    pub created_at: time::OffsetDateTime,
    pub password: crate::queries::admin_user_passwords::Password,
    pub failed_sign_ins: crate::types::NonNegativeInteger,
    pub locked_until: Option<time::OffsetDateTime>,
    pub deactivated_at: Option<time::OffsetDateTime>,
}

impl Admin {
    #[must_use]
    pub fn is_locked(&self, now: crate::TransactionAt) -> bool {
        self.locked_until.is_some_and(|until| now.get() < until)
    }
}

#[derive(Debug)]
pub struct Failure {
    admin_user_id: crate::types::AdminUserId,
    failed_sign_ins: crate::types::NonNegativeInteger,
    at: time::OffsetDateTime,
    locked_until: Option<time::OffsetDateTime>,
}

impl Failure {
    #[must_use]
    pub fn after(admin: &Admin, now: crate::TransactionAt) -> Self {
        assert!(!admin.is_locked(now), "a failure during a lockout isn't counted");
        let failed_sign_ins = admin.failed_sign_ins.checked_increment().unwrap_or_else(|| {
            unreachable!("a count past five grows once a lockout of a minute or more ends")
        });
        let at = now.get();
        let locked_until = lockout(failed_sign_ins).map(|lockout| at + lockout);
        Self { admin_user_id: admin.id, failed_sign_ins, at, locked_until }
    }
}

async fn with_its_password(
    connection: &mut crate::ReadConnection<'_>,
    row: Row,
) -> Result<Admin, crate::Error> {
    let password = crate::queries::admin_user_passwords::find(connection, row.id).await?;
    let Row { id, public_id, created_at, failed_sign_ins, locked_until, deactivated_at } = row;
    Ok(Admin { id, public_id, created_at, password, failed_sign_ins, locked_until, deactivated_at })
}

pub async fn find_by_email_blind_index(
    connection: &mut crate::ReadConnection<'_>,
    email_blind_index: &EmailBlindIndex,
) -> Result<Option<Admin>, crate::Error> {
    let email_blind_index = crate::types::BlindIndex::from(email_blind_index);
    let row = crate::schema::admin_users::table
        .filter(crate::schema::admin_users::email_blind_index.eq(email_blind_index))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    match row {
        None => Ok(None),
        Some(row) => with_its_password(connection, row).await.map(Some),
    }
}

pub async fn find(
    connection: &mut crate::ReadConnection<'_>,
    id: crate::types::AdminUserId,
) -> Result<Admin, crate::Error> {
    let row = crate::schema::admin_users::table.find(id).select(Row::as_select());
    let row = row.load_one(connection).await?;
    with_its_password(connection, row).await
}

pub async fn record_failure(
    connection: &mut crate::WriteConnection<'_>,
    failure: &Failure,
) -> Result<(), crate::Error> {
    let Failure { admin_user_id, failed_sign_ins, at, locked_until } = *failure;
    diesel::update(crate::schema::admin_users::table.find(admin_user_id))
        .set((
            crate::schema::admin_users::failed_sign_ins.eq(failed_sign_ins),
            crate::schema::admin_users::last_failed_at.eq(Some(at)),
            crate::schema::admin_users::locked_until.eq(locked_until),
        ))
        .execute_one(connection)
        .await
}

pub async fn record_success(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminUserId,
) -> Result<(), crate::Error> {
    let never: Option<time::OffsetDateTime> = None;
    diesel::update(crate::schema::admin_users::table.find(id))
        .set((
            crate::schema::admin_users::failed_sign_ins.eq(crate::types::NonNegativeInteger::ZERO),
            crate::schema::admin_users::last_failed_at.eq(never),
            crate::schema::admin_users::locked_until.eq(never),
        ))
        .execute_one(connection)
        .await
}

pub async fn deactivate(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminUserId,
) -> Result<(), crate::Error> {
    let end = crate::queries::admin_sessions::End::Deactivated;
    crate::queries::admin_sessions::end_of(connection, id, end).await?;
    let now = connection.now();
    diesel::update(crate::schema::admin_users::table.find(id))
        .set(crate::schema::admin_users::deactivated_at.eq(now))
        .execute_one(connection)
        .await
}
