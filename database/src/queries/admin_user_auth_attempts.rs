use crate::Run as _;
use diesel::expression_methods::ExpressionMethods as _;
use std::io::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::ClientAddress)]
pub struct ClientAddress(std::net::IpAddr);

impl From<std::net::IpAddr> for ClientAddress {
    fn from(address: std::net::IpAddr) -> Self {
        let address = address.to_canonical();
        if let std::net::IpAddr::V6(v6) = address {
            assert!(v6.to_ipv4_mapped().is_none(), "{address}: a canonical address isn't mapped");
        }
        Self(address)
    }
}

impl ClientAddress {
    #[must_use]
    pub const fn get(self) -> std::net::IpAddr {
        self.0
    }
}

const PGSQL_AF_INET: u8 = 2;

const PGSQL_AF_INET6: u8 = 3;

const NOT_CIDR: u8 = 0;

impl diesel::serialize::ToSql<crate::schema::sql_types::ClientAddress, diesel::pg::Pg>
    for ClientAddress
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        match self.0 {
            std::net::IpAddr::V4(address) => {
                out.write_all(&[PGSQL_AF_INET, 32, NOT_CIDR, 4])?;
                out.write_all(&address.octets())?;
            },
            std::net::IpAddr::V6(address) => {
                out.write_all(&[PGSQL_AF_INET6, 128, NOT_CIDR, 16])?;
                out.write_all(&address.octets())?;
            },
        }
        Ok(diesel::serialize::IsNull::No)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminAuthKind)]
enum Kind {
    SignIn,
    ChangePassword,
}

impl diesel::serialize::ToSql<crate::schema::sql_types::AdminAuthKind, diesel::pg::Pg> for Kind {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        let label = match self {
            Self::SignIn => "sign_in",
            Self::ChangePassword => "change_password",
        };
        out.write_all(label.as_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminAuthMethod)]
enum Method {
    Password,
}

impl diesel::serialize::ToSql<crate::schema::sql_types::AdminAuthMethod, diesel::pg::Pg>
    for Method
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        let label = match self {
            Self::Password => "password",
        };
        out.write_all(label.as_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    Succeeded,
    WrongPassword,
    LockedOut,
    Deactivated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordChange {
    Succeeded,
    WrongPassword,
    LockedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    SignIn(SignIn),
    ChangePassword(PasswordChange),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminAuthOutcome)]
enum StoredOutcome {
    Succeeded,
    WrongPassword,
    LockedOut,
    Deactivated,
    NoAdmin,
}

impl Attempt {
    const fn stored(self) -> (Kind, StoredOutcome) {
        match self {
            Self::SignIn(SignIn::Succeeded) => (Kind::SignIn, StoredOutcome::Succeeded),
            Self::SignIn(SignIn::WrongPassword) => (Kind::SignIn, StoredOutcome::WrongPassword),
            Self::SignIn(SignIn::LockedOut) => (Kind::SignIn, StoredOutcome::LockedOut),
            Self::SignIn(SignIn::Deactivated) => (Kind::SignIn, StoredOutcome::Deactivated),
            Self::ChangePassword(PasswordChange::Succeeded) => {
                (Kind::ChangePassword, StoredOutcome::Succeeded)
            },
            Self::ChangePassword(PasswordChange::WrongPassword) => {
                (Kind::ChangePassword, StoredOutcome::WrongPassword)
            },
            Self::ChangePassword(PasswordChange::LockedOut) => {
                (Kind::ChangePassword, StoredOutcome::LockedOut)
            },
        }
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::AdminAuthOutcome, diesel::pg::Pg>
    for StoredOutcome
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        let label = match self {
            Self::Succeeded => "succeeded",
            Self::WrongPassword => "wrong_password",
            Self::LockedOut => "locked_out",
            Self::Deactivated => "deactivated",
            Self::NoAdmin => "no_admin",
        };
        out.write_all(label.as_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn admin_users_locked_until(
        admin: diesel::sql_types::Nullable<diesel::sql_types::Integer>,
    ) -> diesel::sql_types::Nullable<diesel::sql_types::Timestamptz>;
}

pub async fn locked_until(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: Option<crate::types::AdminUserId>,
) -> Result<Option<time::OffsetDateTime>, crate::Error> {
    diesel::select(admin_users_locked_until(admin_user_id)).load_one(connection).await
}

type AdminAndLockout = (Option<crate::queries::admin_users::Admin>, Option<time::OffsetDateTime>);

pub async fn find_for_sign_in(
    connection: &mut crate::ReadConnection<'_>,
    email_blind_index: &crate::queries::admin_users::EmailBlindIndex,
) -> Result<AdminAndLockout, crate::Error> {
    let admin =
        crate::queries::admin_users::find_by_email_blind_index(connection, email_blind_index)
            .await?;
    let locked_until = locked_until(connection, admin.as_ref().map(|admin| admin.id)).await?;
    if admin.is_none() {
        assert_eq!(locked_until, None, "an email of no admin is locked out of nothing");
    }
    Ok((admin, locked_until))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveGate {
    Open,
    LockedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Active(ActiveGate),
    Deactivated,
}

#[must_use]
pub fn active_gate(
    locked_until: Option<time::OffsetDateTime>,
    now: crate::TransactionAt,
) -> ActiveGate {
    if locked_until.is_some_and(|until| now.get() < until) {
        ActiveGate::LockedOut
    } else {
        ActiveGate::Open
    }
}

#[must_use]
pub fn gate(
    admin: &crate::queries::admin_users::Admin,
    locked_until: Option<time::OffsetDateTime>,
    now: crate::TransactionAt,
) -> Gate {
    if admin.deactivated_at.is_some() {
        return Gate::Deactivated;
    }
    Gate::Active(active_gate(locked_until, now))
}

#[must_use]
pub const fn sign_in(gate: Gate, verified: &password::Verified) -> SignIn {
    match (gate, verified) {
        (Gate::Deactivated, _) => SignIn::Deactivated,
        (Gate::Active(ActiveGate::LockedOut), _) => SignIn::LockedOut,
        (Gate::Active(ActiveGate::Open), password::Verified::Matches { .. }) => SignIn::Succeeded,
        (Gate::Active(ActiveGate::Open), password::Verified::Wrong) => SignIn::WrongPassword,
    }
}

pub async fn record(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    attempt: Attempt,
    client_address: ClientAddress,
) -> Result<crate::types::AdminAuthAttemptId, crate::Error> {
    let (kind, outcome) = attempt.stored();
    let now = connection.now();
    diesel::insert_into(crate::schema::admin_user_auth_attempts::table)
        .values((
            crate::schema::admin_user_auth_attempts::admin_user_id.eq(admin_user_id),
            crate::schema::admin_user_auth_attempts::kind.eq(kind),
            crate::schema::admin_user_auth_attempts::method.eq(Method::Password),
            crate::schema::admin_user_auth_attempts::outcome.eq(outcome),
            crate::schema::admin_user_auth_attempts::client_address.eq(client_address),
            crate::schema::admin_user_auth_attempts::at.eq(now),
        ))
        .returning(crate::schema::admin_user_auth_attempts::id)
        .get_one(connection)
        .await
}

pub async fn record_of_no_admin(
    connection: &mut crate::WriteConnection<'_>,
    email_blind_index: &crate::queries::admin_users::EmailBlindIndex,
    client_address: ClientAddress,
) -> Result<(), crate::Error> {
    let now = connection.now();
    diesel::insert_into(crate::schema::admin_user_auth_attempts::table)
        .values((
            crate::schema::admin_user_auth_attempts::email_blind_index
                .eq(crate::types::BlindIndex::from(email_blind_index)),
            crate::schema::admin_user_auth_attempts::kind.eq(Kind::SignIn),
            crate::schema::admin_user_auth_attempts::method.eq(Method::Password),
            crate::schema::admin_user_auth_attempts::outcome.eq(StoredOutcome::NoAdmin),
            crate::schema::admin_user_auth_attempts::client_address.eq(client_address),
            crate::schema::admin_user_auth_attempts::at.eq(now),
        ))
        .execute_one(connection)
        .await
}
