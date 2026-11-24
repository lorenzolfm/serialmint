use crate::Run as _;
use diesel::BoolExpressionMethods as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

diesel::joinable!(
    crate::schema::admin_user_permissions -> crate::schema::admin_users (admin_user_id)
);

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::admin_user_permissions::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_user_permissions::table>
    for crate::schema::admin_users::table
{
}

pub const EXPIRY_MAX: time::Duration = time::Duration::hours(8760);

pub const PAGE_ROWS: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const GRANT_PERMISSION: crate::queries::admin_logs::Method =
    match crate::queries::admin_logs::Method::new(
        crate::queries::admin_logs::SERVICE,
        "GrantPermission",
    ) {
        Ok(method) => method,
        Err(_) => panic!("GrantPermission makes a method of admin_method"),
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    Never,
    At(time::OffsetDateTime),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAnExpiry {
    NotAfterNow,
    PastTheMax,
}

impl std::fmt::Display for NotAnExpiry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAfterNow => formatter.write_str("a grant expires after it is made"),
            Self::PastTheMax => write!(
                formatter,
                "a grant expires at most {} hours after it is made",
                EXPIRY_MAX.whole_hours()
            ),
        }
    }
}

impl std::error::Error for NotAnExpiry {}

impl Expiry {
    pub fn check(
        self,
        now: crate::TransactionAt,
    ) -> Result<Option<time::OffsetDateTime>, NotAnExpiry> {
        let Self::At(at) = self else {
            return Ok(None);
        };
        if at <= now.get() {
            return Err(NotAnExpiry::NotAfterNow);
        }
        if at > now.get() + EXPIRY_MAX {
            return Err(NotAnExpiry::PastTheMax);
        }
        Ok(Some(at))
    }
}

pub async fn grant(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    method: crate::queries::admin_logs::Method,
    granter: crate::types::AdminUserId,
    expires_at: Option<time::OffsetDateTime>,
) -> Result<crate::types::AdminPermissionId, crate::Error> {
    assert_ne!(granter, admin_user_id, "no admin grants to themselves");
    let now = connection.now();
    if let Some(at) = expires_at {
        assert!(at > now.get(), "{at}: an expiry after now");
        assert!(at <= now.get() + EXPIRY_MAX, "{at}: an expiry at most its max on");
    }
    insert(connection, admin_user_id, method, Some(granter), expires_at).await
}

pub async fn grant_at_creation(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
) -> Result<crate::types::AdminPermissionId, crate::Error> {
    insert(connection, admin_user_id, GRANT_PERMISSION, None, None).await
}

async fn insert(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    method: crate::queries::admin_logs::Method,
    granted_by: Option<crate::types::AdminUserId>,
    expires_at: Option<time::OffsetDateTime>,
) -> Result<crate::types::AdminPermissionId, crate::Error> {
    let now = connection.now();
    diesel::insert_into(crate::schema::admin_user_permissions::table)
        .values((
            crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id),
            crate::schema::admin_user_permissions::method.eq(method),
            crate::schema::admin_user_permissions::granted_at.eq(now),
            crate::schema::admin_user_permissions::granted_by_admin_user_id.eq(granted_by),
            crate::schema::admin_user_permissions::expires_at.eq(expires_at),
        ))
        .returning(crate::schema::admin_user_permissions::id)
        .get_one(connection)
        .await
}

pub async fn live(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    method: crate::queries::admin_logs::Method,
) -> Result<Option<crate::types::AdminPermissionId>, crate::Error> {
    let now = connection.now();
    let unexpired = crate::schema::admin_user_permissions::expires_at
        .is_null()
        .or(crate::schema::admin_user_permissions::expires_at.gt(now));
    crate::schema::admin_user_permissions::table
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .filter(crate::schema::admin_user_permissions::method.eq(method))
        .filter(crate::schema::admin_user_permissions::revoked_at.is_null())
        .filter(unexpired)
        .select(crate::schema::admin_user_permissions::id)
        .load_at_most_one(connection)
        .await
}

pub async fn revoke(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminPermissionId,
    revoker: crate::types::AdminUserId,
) -> Result<(), crate::Error> {
    let now = connection.now();
    let unrevoked = crate::schema::admin_user_permissions::revoked_at.is_null();
    let unexpired = crate::schema::admin_user_permissions::expires_at
        .is_null()
        .or(crate::schema::admin_user_permissions::expires_at.gt(now));
    let live = crate::schema::admin_user_permissions::table.find(id).filter(unrevoked);
    diesel::update(live.filter(unexpired))
        .set((
            crate::schema::admin_user_permissions::revoked_at.eq(now),
            crate::schema::admin_user_permissions::revoked_by_admin_user_id.eq(revoker),
        ))
        .execute_one(connection)
        .await
}

pub async fn held_by_an_active_admin(
    connection: &mut crate::ReadConnection<'_>,
    method: crate::queries::admin_logs::Method,
) -> Result<bool, crate::Error> {
    let now = connection.now();
    let unexpired = crate::schema::admin_user_permissions::expires_at
        .is_null()
        .or(crate::schema::admin_user_permissions::expires_at.gt(now));
    let held = crate::schema::admin_user_permissions::table
        .inner_join(crate::schema::admin_users::table)
        .filter(crate::schema::admin_user_permissions::method.eq(method))
        .filter(crate::schema::admin_user_permissions::revoked_at.is_null())
        .filter(unexpired)
        .filter(crate::schema::admin_users::deactivated_at.is_null());
    diesel::select(diesel::dsl::exists(held)).load_one(connection).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granter<Admin> {
    AtCreation,
    Admin(Admin),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Revocation<Admin> {
    pub at: time::OffsetDateTime,
    pub by: Admin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub id: crate::types::AdminPermissionId,
    pub method: crate::queries::admin_logs::MethodPath,
    pub granted_at: time::OffsetDateTime,
    pub granter: Granter<crate::types::AdminUserId>,
    pub expires_at: Option<time::OffsetDateTime>,
    pub revocation: Option<Revocation<crate::types::AdminUserId>>,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_user_permissions, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::AdminPermissionId,
    method: crate::queries::admin_logs::MethodPath,
    granted_at: time::OffsetDateTime,
    granted_by_admin_user_id: Option<crate::types::AdminUserId>,
    expires_at: Option<time::OffsetDateTime>,
    revoked_at: Option<time::OffsetDateTime>,
    revoked_by_admin_user_id: Option<crate::types::AdminUserId>,
}

fn grant_of(row: Row) -> Grant {
    let Row {
        id,
        method,
        granted_at,
        granted_by_admin_user_id,
        expires_at,
        revoked_at,
        revoked_by_admin_user_id,
    } = row;
    let granter = granted_by_admin_user_id.map_or(Granter::AtCreation, Granter::Admin);
    let revocation = match (revoked_at, revoked_by_admin_user_id) {
        (None, None) => None,
        (Some(at), Some(by)) => Some(Revocation { at, by }),
        (at, by) => unreachable!("{}: revoked at {at:?} by {by:?}, one without the other", *id),
    };
    Grant { id, method, granted_at, granter, expires_at, revocation }
}

pub async fn list_granted_to(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    after: Option<i64>,
) -> Result<crate::Page<Grant>, crate::Error> {
    let mut list = crate::schema::admin_user_permissions::table
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .select(Row::as_select())
        .order(crate::schema::admin_user_permissions::id)
        .into_boxed();
    if let Some(after) = after {
        list = list.filter(crate::schema::admin_user_permissions::id.gt(after));
    }
    let page: crate::Page<Row> = list.load_page(connection, PAGE_ROWS).await?;
    let page = page.map(grant_of);
    for pair in page.rows().windows(2) {
        assert!(*pair[0].id < *pair[1].id, "{} {}", *pair[0].id, *pair[1].id);
    }
    if let Some(after) = after {
        for grant in page.rows() {
            assert!(*grant.id > after, "{} after {after}", *grant.id);
        }
    }
    Ok(page)
}
