use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::BoolExpressionMethods as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::expression_methods::NullableExpressionMethods as _;
use diesel::query_dsl::JoinOnDsl as _;
use diesel::query_dsl::QueryDsl as _;
use sha2::Digest as _;

macro_rules! appear_together {
    ($($left:ident and $right:ident),+ $(,)?) => {
        $(
            impl diesel::query_source::TableNotEqual<crate::schema::$left::table>
                for crate::schema::$right::table
            {
            }

            impl diesel::query_source::TableNotEqual<crate::schema::$right::table>
                for crate::schema::$left::table
            {
            }
        )+
    };
}

appear_together!(
    admin_sessions and admin_user_passwords,
    admin_sessions and admin_user_permissions,
    admin_users and admin_user_passwords,
    admin_user_passwords and admin_user_permissions,
);

pub const IDLE_MAX: std::time::Duration = std::time::Duration::from_mins(30);

pub const LAST_SEEN_STEP: std::time::Duration = std::time::Duration::from_mins(1);

const _: () = assert!(LAST_SEEN_STEP.as_micros() * 10 <= IDLE_MAX.as_micros());

pub const LIFE_MAX: std::time::Duration = std::time::Duration::from_hours(8);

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timeout {
    Idle,
    Expired,
}

impl From<Timeout> for End {
    fn from(timeout: Timeout) -> Self {
        match timeout {
            Timeout::Idle => Self::Idle,
            Timeout::Expired => Self::Expired,
        }
    }
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_sessions, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::AdminSessionId,
    admin_user_id: crate::types::AdminUserId,
    created_at: time::OffsetDateTime,
    last_seen_at: time::OffsetDateTime,
}

#[derive(Debug)]
pub struct Session {
    id: crate::types::AdminSessionId,
    admin_user_id: crate::types::AdminUserId,
    created_at: time::OffsetDateTime,
    last_seen_at: time::OffsetDateTime,
}

impl Session {
    fn from_row(row: Row) -> Result<Self, crate::Error> {
        let Row { id, admin_user_id, created_at, last_seen_at } = row;
        if last_seen_at < created_at || last_seen_at >= created_at + LIFE_MAX {
            let message = format!(
                "session {} was last seen at {last_seen_at}, outside [{created_at}, {})",
                *id,
                created_at + LIFE_MAX,
            );
            return Err(crate::Error::Query(diesel::result::Error::DeserializationError(
                message.into(),
            )));
        }
        Ok(Self { id, admin_user_id, created_at, last_seen_at })
    }

    #[must_use]
    pub const fn id(&self) -> crate::types::AdminSessionId {
        self.id
    }

    #[must_use]
    pub const fn admin_user_id(&self) -> crate::types::AdminUserId {
        self.admin_user_id
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.created_at
    }

    #[must_use]
    pub const fn last_seen_at(&self) -> time::OffsetDateTime {
        self.last_seen_at
    }

    #[must_use]
    pub fn timed_out(&self, now: crate::TransactionAt) -> Option<Timeout> {
        let now = now.get();
        if now >= self.created_at + LIFE_MAX {
            Some(Timeout::Expired)
        } else if now >= self.last_seen_at + IDLE_MAX {
            Some(Timeout::Idle)
        } else {
            None
        }
    }

    #[must_use]
    pub fn last_seen_due(&self, now: crate::TransactionAt) -> bool {
        now.get() >= self.last_seen_at + LAST_SEEN_STEP
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminSessionEnd)]
pub enum End {
    SignedOut,
    Replaced,
    Idle,
    Expired,
    Deactivated,
    PasskeysRemoved,
}

crate::types::sql::enum_to_sql!(
    End as crate::schema::sql_types::AdminSessionEnd,
    {
        Self::SignedOut => "signed_out",
        Self::Replaced => "replaced",
        Self::Idle => "idle",
        Self::Expired => "expired",
        Self::Deactivated => "deactivated",
        Self::PasskeysRemoved => "passkeys_removed",
    },
);

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    sign_in: crate::queries::admin_user_auth_attempts::RecordedSignIn,
    token: &TokenDigest,
) -> Result<crate::types::AdminSessionId, crate::Error> {
    let now = connection.now();
    assert_eq!(sign_in.at(), now, "a session is made in the transaction of its sign-in attempt");
    diesel::insert_into(crate::schema::admin_sessions::table)
        .values((
            crate::schema::admin_sessions::admin_user_id.eq(sign_in.admin_user_id()),
            crate::schema::admin_sessions::sign_in_attempt_id.eq(sign_in.attempt_id()),
            crate::schema::admin_sessions::token_sha256.eq(token),
            crate::schema::admin_sessions::created_at.eq(now),
            crate::schema::admin_sessions::last_seen_at.eq(now),
        ))
        .returning(crate::schema::admin_sessions::id)
        .get_one(connection)
        .await
}

pub async fn find_by_token(
    connection: &mut crate::ReadConnection<'_>,
    token: &TokenDigest,
) -> Result<Option<Session>, crate::Error> {
    let row = crate::schema::admin_sessions::table
        .filter(crate::schema::admin_sessions::token_sha256.eq(token))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    row.map(Session::from_row).transpose()
}

#[derive(Debug)]
pub enum Holder<Grant> {
    TimedOut { id: crate::types::AdminSessionId, timeout: Timeout },
    SignedIn { session: Session, admin: crate::queries::admin_users::ActiveAdmin, grant: Grant },
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_sessions, check_for_backend(diesel::pg::Pg))]
struct HolderRow {
    #[diesel(embed)]
    session: Row,
    #[diesel(embed)]
    admin: crate::queries::admin_users::Row,
    #[diesel(embed)]
    password: crate::queries::admin_user_passwords::Password,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_sessions, check_for_backend(diesel::pg::Pg))]
struct GrantedHolderRow {
    #[diesel(embed)]
    holder: HolderRow,
    #[diesel(select_expression = crate::schema::admin_user_permissions::id.nullable())]
    grant: Option<crate::types::AdminPermissionId>,
}

impl HolderRow {
    fn holder<Grant>(
        self,
        grant: Grant,
        now: crate::TransactionAt,
    ) -> Result<Holder<Grant>, crate::Error> {
        let Self { session, admin, password } = self;
        let session = Session::from_row(session)?;
        if let Some(timeout) = session.timed_out(now) {
            return Ok(Holder::TimedOut { id: session.id(), timeout });
        }
        let admin = crate::queries::admin_users::with_its(admin, password);
        assert_eq!(admin.id, session.admin_user_id(), "a session is joined to its own admin");
        let Some(admin) = admin.active() else {
            let message = format!("session {} is open and its admin is deactivated", *session.id());
            return Err(crate::Error::Query(diesel::result::Error::DeserializationError(
                message.into(),
            )));
        };
        Ok(Holder::SignedIn { session, admin, grant })
    }
}

#[diesel::dsl::auto_type]
fn with_its_admin() -> _ {
    crate::schema::admin_sessions::table
        .inner_join(
            crate::schema::admin_users::table
                .on(crate::schema::admin_sessions::admin_user_id
                    .eq(crate::schema::admin_users::id)),
        )
        .inner_join(
            crate::schema::admin_user_passwords::table
                .on(crate::schema::admin_user_passwords::admin_user_id
                    .eq(crate::schema::admin_users::id)),
        )
}

pub async fn find_holder(
    connection: &mut crate::ReadConnection<'_>,
    token: &TokenDigest,
) -> Result<Option<Holder<()>>, crate::Error> {
    let now = connection.now();
    let row: Option<HolderRow> = with_its_admin()
        .filter(crate::schema::admin_sessions::token_sha256.eq(token))
        .select(HolderRow::as_select())
        .load_at_most_one(connection)
        .await?;
    row.map(|row| row.holder((), now)).transpose()
}

pub async fn find_holder_with_grant(
    connection: &mut crate::ReadConnection<'_>,
    token: &TokenDigest,
    method: crate::queries::admin_user_permissions::PermissionMethod,
) -> Result<Option<Holder<Option<crate::types::AdminPermissionId>>>, crate::Error> {
    let now = connection.now();
    let their_live_grant = crate::schema::admin_user_permissions::admin_user_id
        .eq(crate::schema::admin_users::id)
        .and(crate::queries::admin_user_permissions::is_live(method, now));
    let row: Option<GrantedHolderRow> = with_its_admin()
        .left_join(crate::schema::admin_user_permissions::table.on(their_live_grant))
        .filter(crate::schema::admin_sessions::token_sha256.eq(token))
        .select(GrantedHolderRow::as_select())
        .load_at_most_one(connection)
        .await?;
    row.map(|GrantedHolderRow { holder, grant }| holder.holder(grant, now)).transpose()
}

fn open() -> diesel::dsl::IsNull<crate::schema::admin_sessions::ended_at> {
    crate::schema::admin_sessions::ended_at.is_null()
}

pub async fn touch(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminSessionId,
) -> Result<(), crate::Error> {
    let now = connection.now();
    let session = crate::schema::admin_sessions::table
        .find(id)
        .filter(open())
        .filter(crate::schema::admin_sessions::last_seen_at.le(now))
        .filter(crate::schema::admin_sessions::last_seen_at.gt(now.get() - IDLE_MAX))
        .filter(crate::schema::admin_sessions::created_at.gt(now.get() - LIFE_MAX));
    diesel::update(session)
        .set(crate::schema::admin_sessions::last_seen_at.eq(now))
        .execute_one(connection)
        .await
}

pub async fn end(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminSessionId,
    end: End,
) -> Result<(), crate::Error> {
    let now = connection.now();
    diesel::update(crate::schema::admin_sessions::table.find(id).filter(open()))
        .set((
            crate::schema::admin_sessions::token_sha256.eq(None::<TokenDigest>),
            crate::schema::admin_sessions::ended_at.eq(now),
            crate::schema::admin_sessions::ended_by.eq(end),
        ))
        .execute_one(connection)
        .await
}

pub async fn end_of(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    end: End,
) -> Result<(), crate::Error> {
    let theirs = crate::schema::admin_sessions::admin_user_id.eq(admin_user_id);
    let session = crate::schema::admin_sessions::table.filter(theirs).filter(open());
    let Some(row) = session.select(Row::as_select()).load_at_most_one(connection).await? else {
        return Ok(());
    };
    let session = Session::from_row(row)?;
    let end = session.timed_out(connection.now()).map_or(end, End::from);
    self::end(connection, session.id(), end).await
}
