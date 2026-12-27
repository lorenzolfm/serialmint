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

const PAGE_ROWS_USIZE: usize = 100;

pub const PAGE_ROWS: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

const _: () = assert!(PAGE_ROWS_USIZE == 100);
const _: () = assert!(PAGE_ROWS.get() == 100);
const _: () = assert!(PermissionMethod::ALL.len() <= PAGE_ROWS_USIZE);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminPermissionMethod)]
pub enum PermissionMethod {
    GrantPermission,
    RevokePermission,
    ListPermissions,
    SetCronEnabled,
    ListCrons,
    RotateKeyset,
    ListPendingMelts,
    ReconcileStuckMelt,
    ListDeadMessages,
    ReviveMessage,
    DismissMessage,
    ListKeysets,
    ListAdminLogs,
    ListAdmins,
    GetSolvency,
    GetControls,
    SetControls,
    GetActivity,
    CreateMcpToken,
    ListMcpTokens,
    RevokeMcpToken,
    ListMcpCalls,
}

impl PermissionMethod {
    pub const ALL: [Self; 22] = [
        Self::GrantPermission,
        Self::RevokePermission,
        Self::ListPermissions,
        Self::SetCronEnabled,
        Self::ListCrons,
        Self::RotateKeyset,
        Self::ListPendingMelts,
        Self::ReconcileStuckMelt,
        Self::ListDeadMessages,
        Self::ReviveMessage,
        Self::DismissMessage,
        Self::ListKeysets,
        Self::ListAdminLogs,
        Self::ListAdmins,
        Self::GetSolvency,
        Self::GetControls,
        Self::SetControls,
        Self::GetActivity,
        Self::CreateMcpToken,
        Self::ListMcpTokens,
        Self::RevokeMcpToken,
        Self::ListMcpCalls,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::GrantPermission => "GrantPermission",
            Self::RevokePermission => "RevokePermission",
            Self::ListPermissions => "ListPermissions",
            Self::SetCronEnabled => "SetCronEnabled",
            Self::ListCrons => "ListCrons",
            Self::RotateKeyset => "RotateKeyset",
            Self::ListPendingMelts => "ListPendingMelts",
            Self::ReconcileStuckMelt => "ReconcileStuckMelt",
            Self::ListDeadMessages => "ListDeadMessages",
            Self::ReviveMessage => "ReviveMessage",
            Self::DismissMessage => "DismissMessage",
            Self::ListKeysets => "ListKeysets",
            Self::ListAdminLogs => "ListAdminLogs",
            Self::ListAdmins => "ListAdmins",
            Self::GetSolvency => "GetSolvency",
            Self::GetControls => "GetControls",
            Self::SetControls => "SetControls",
            Self::GetActivity => "GetActivity",
            Self::CreateMcpToken => "CreateMcpToken",
            Self::ListMcpTokens => "ListMcpTokens",
            Self::RevokeMcpToken => "RevokeMcpToken",
            Self::ListMcpCalls => "ListMcpCalls",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.name() == name)
    }
}

impl std::fmt::Display for PermissionMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "/{}/{}", crate::queries::admin_logs::SERVICE, self.name())
    }
}

crate::types::sql::format_to_sql!(
    PermissionMethod as crate::schema::sql_types::AdminPermissionMethod
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminPermissionMethod)]
pub enum RetiredMethod {
    ResolvePendingMelt,
}

impl RetiredMethod {
    pub const ALL: [Self; 1] = [Self::ResolvePendingMelt];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ResolvePendingMelt => "ResolvePendingMelt",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.name() == name)
    }
}

impl std::fmt::Display for RetiredMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "/{}/{}", crate::queries::admin_logs::SERVICE, self.name())
    }
}

crate::types::sql::format_to_sql!(RetiredMethod as crate::schema::sql_types::AdminPermissionMethod);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminPermissionMethod)]
struct LegacyRetiredMethod(RetiredMethod);

crate::types::sql::format_to_sql!(
    LegacyRetiredMethod as crate::schema::sql_types::AdminPermissionMethod,
    |value| "/{}/{}",
    crate::queries::admin_logs::LEGACY_SERVICE,
    value.0.name(),
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::deserialize::FromSqlRow)]
pub enum StoredMethod {
    Current(PermissionMethod),
    Retired(RetiredMethod),
}

impl StoredMethod {
    const COUNT: usize = PermissionMethod::ALL.len() + RetiredMethod::ALL.len();

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Current(method) => method.name(),
            Self::Retired(method) => method.name(),
        }
    }

    #[must_use]
    pub const fn current(self) -> Option<PermissionMethod> {
        match self {
            Self::Current(method) => Some(method),
            Self::Retired(_) => None,
        }
    }

    fn named(name: &str) -> Option<Self> {
        let current = PermissionMethod::named(name).map(Self::Current);
        current.or_else(|| RetiredMethod::named(name).map(Self::Retired))
    }
}

impl std::fmt::Display for StoredMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "/{}/{}", crate::queries::admin_logs::SERVICE, self.name())
    }
}

crate::types::sql::delegate_from_sql!(
    StoredMethod as crate::schema::sql_types::AdminPermissionMethod => Text(String),
    |path| {
        let name = crate::queries::admin_logs::Method::name_of_stored_path(&path);
        let found = name.and_then(Self::named);
        found.ok_or_else(|| format!("{path}: the path of a permissioned RPC").into())
    },
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminPermissionMethod)]
pub(crate) struct LegacyMethod(PermissionMethod);

impl Clone for crate::schema::sql_types::AdminPermissionMethod {
    fn clone(&self) -> Self {
        Self
    }
}

crate::types::sql::format_to_sql!(
    LegacyMethod as crate::schema::sql_types::AdminPermissionMethod,
    |value| "/{}/{}",
    crate::queries::admin_logs::LEGACY_SERVICE,
    value.0.name(),
);

type MatchesMethod = diesel::dsl::Or<
    diesel::dsl::Eq<crate::schema::admin_user_permissions::method, PermissionMethod>,
    diesel::dsl::Eq<crate::schema::admin_user_permissions::method, LegacyMethod>,
>;

fn matches_method(method: PermissionMethod) -> MatchesMethod {
    crate::schema::admin_user_permissions::method
        .eq(method)
        .or(crate::schema::admin_user_permissions::method.eq(LegacyMethod(method)))
}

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
    method: PermissionMethod,
    granter: crate::types::AdminUserId,
    expires_at: Option<time::OffsetDateTime>,
) -> Result<crate::types::AdminPermissionId, crate::Error> {
    assert_ne!(granter, admin_user_id, "no admin grants to themselves");
    let now = connection.now();
    if let Some(at) = expires_at {
        assert!(at > now.get(), "{at}: an expiry after now");
        assert!(at <= now.get() + EXPIRY_MAX, "{at}: an expiry at most its max on");
    }
    diesel::insert_into(crate::schema::admin_user_permissions::table)
        .values((
            crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id),
            crate::schema::admin_user_permissions::method.eq(method),
            crate::schema::admin_user_permissions::granted_at.eq(now),
            crate::schema::admin_user_permissions::granted_by_admin_user_id.eq(Some(granter)),
            crate::schema::admin_user_permissions::expires_at.eq(expires_at),
        ))
        .returning(crate::schema::admin_user_permissions::id)
        .get_one(connection)
        .await
}

pub async fn grant_at_creation(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
) -> Result<crate::types::AdminPermissionId, crate::Error> {
    let now = connection.now();
    diesel::insert_into(crate::schema::admin_user_permissions::table)
        .values((
            crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id),
            crate::schema::admin_user_permissions::method.eq(PermissionMethod::GrantPermission),
            crate::schema::admin_user_permissions::granted_at.eq(now),
            crate::schema::admin_user_permissions::granted_by_admin_user_id
                .eq(None::<crate::types::AdminUserId>),
            crate::schema::admin_user_permissions::expires_at.eq(None::<time::OffsetDateTime>),
        ))
        .returning(crate::schema::admin_user_permissions::id)
        .get_one(connection)
        .await
}

pub async fn grant_all_at_creation(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
) -> Result<Vec<crate::types::AdminPermissionId>, crate::Error> {
    grant_from_host(connection, admin_user_id, &PermissionMethod::ALL).await
}

async fn grant_from_host(
    connection: &mut crate::WriteConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    methods: &[PermissionMethod],
) -> Result<Vec<crate::types::AdminPermissionId>, crate::Error> {
    assert_ne!(methods, []);
    assert!(methods.len() <= PermissionMethod::ALL.len());
    let now = connection.now();
    let rows: Vec<_> = methods
        .iter()
        .copied()
        .map(|method| {
            (
                crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id),
                crate::schema::admin_user_permissions::method.eq(method),
                crate::schema::admin_user_permissions::granted_at.eq(now),
                crate::schema::admin_user_permissions::granted_by_admin_user_id
                    .eq(None::<crate::types::AdminUserId>),
                crate::schema::admin_user_permissions::expires_at.eq(None::<time::OffsetDateTime>),
            )
        })
        .collect();
    let expected = u16::try_from(methods.len())
        .unwrap_or_else(|_| unreachable!("PermissionMethod::ALL fits in u16"));
    diesel::insert_into(crate::schema::admin_user_permissions::table)
        .values(rows)
        .returning(crate::schema::admin_user_permissions::id)
        .get_exact(connection, expected)
        .await
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_user_permissions, check_for_backend(diesel::pg::Pg))]
struct HeldMethod {
    method: StoredMethod,
}

fn stored_methods_count() -> u16 {
    u16::try_from(StoredMethod::COUNT)
        .unwrap_or_else(|_| unreachable!("StoredMethod::COUNT fits in u16"))
}

pub async fn grant_missing(
    connection: &mut crate::WriteConnection<'_>,
    admin: &crate::queries::admin_users::ActiveAdmin,
) -> Result<Vec<PermissionMethod>, crate::Error> {
    let admin_user_id = admin.id();
    let now = connection.now();
    let held_methods: Vec<HeldMethod> = crate::schema::admin_user_permissions::table
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .filter(held(now))
        .select(HeldMethod::as_select())
        .load_at_most(connection, stored_methods_count())
        .await?;
    let missing: Vec<PermissionMethod> = PermissionMethod::ALL
        .into_iter()
        .filter(|method| !held_methods.iter().any(|held| held.method.current() == Some(*method)))
        .collect();
    if !missing.is_empty() {
        let inserted = grant_from_host(connection, admin_user_id, &missing).await?;
        assert_eq!(inserted.len(), missing.len());
    }
    Ok(missing)
}

type Held = diesel::dsl::And<
    diesel::dsl::IsNull<crate::schema::admin_user_permissions::revoked_at>,
    diesel::dsl::Or<
        diesel::dsl::IsNull<crate::schema::admin_user_permissions::expires_at>,
        diesel::dsl::Gt<crate::schema::admin_user_permissions::expires_at, crate::TransactionAt>,
    >,
>;

fn held(now: crate::TransactionAt) -> Held {
    let unexpired = crate::schema::admin_user_permissions::expires_at
        .is_null()
        .or(crate::schema::admin_user_permissions::expires_at.gt(now));
    crate::schema::admin_user_permissions::revoked_at.is_null().and(unexpired)
}

type IsLive = diesel::dsl::And<
    diesel::dsl::And<MatchesMethod, Held>,
    diesel::dsl::LtEq<crate::schema::admin_user_permissions::granted_at, crate::TransactionAt>,
>;

pub(crate) fn is_live(method: PermissionMethod, now: crate::TransactionAt) -> IsLive {
    matches_method(method)
        .and(held(now))
        .and(crate::schema::admin_user_permissions::granted_at.le(now))
}

fn held_of(
    admin_user_id: crate::types::AdminUserId,
    method: PermissionMethod,
    now: crate::TransactionAt,
) -> crate::schema::admin_user_permissions::BoxedQuery<
    'static,
    diesel::pg::Pg,
    diesel::sql_types::BigInt,
> {
    crate::schema::admin_user_permissions::table
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .filter(matches_method(method))
        .filter(held(now))
        .select(crate::schema::admin_user_permissions::id)
        .into_boxed()
}

pub async fn live(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    method: PermissionMethod,
) -> Result<Option<crate::types::AdminPermissionId>, crate::Error> {
    let now = connection.now();
    crate::schema::admin_user_permissions::table
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .filter(is_live(method, now))
        .select(crate::schema::admin_user_permissions::id)
        .load_at_most_one(connection)
        .await
}

pub async fn live_methods(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
) -> Result<Vec<PermissionMethod>, crate::Error> {
    let now = connection.now();
    let live: Vec<HeldMethod> = crate::schema::admin_user_permissions::table
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .filter(held(now))
        .filter(crate::schema::admin_user_permissions::granted_at.le(now))
        .select(HeldMethod::as_select())
        .load_at_most(connection, stored_methods_count())
        .await?;
    let mut methods: Vec<PermissionMethod> =
        live.into_iter().filter_map(|held| held.method.current()).collect();
    methods.sort_unstable_by_key(|method| method.name());
    methods.dedup();
    Ok(methods)
}

pub async fn granted(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    method: PermissionMethod,
) -> Result<Option<crate::types::AdminPermissionId>, crate::Error> {
    let now = connection.now();
    held_of(admin_user_id, method, now).load_at_most_one(connection).await
}

pub async fn revoke(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminPermissionId,
    revoker: crate::types::AdminUserId,
) -> Result<(), crate::Error> {
    let now = connection.now();
    let permission = crate::schema::admin_user_permissions::table
        .find(id)
        .filter(crate::schema::admin_user_permissions::admin_user_id.ne(revoker))
        .filter(held(now));
    diesel::update(permission)
        .set((
            crate::schema::admin_user_permissions::revoked_at.eq(now),
            crate::schema::admin_user_permissions::revoked_by_admin_user_id.eq(revoker),
        ))
        .execute_one(connection)
        .await
}

pub async fn held_by_an_active_admin(
    connection: &mut crate::ReadConnection<'_>,
    method: PermissionMethod,
) -> Result<bool, crate::Error> {
    let now = connection.now();
    let held = crate::schema::admin_user_permissions::table
        .inner_join(crate::schema::admin_users::table)
        .filter(matches_method(method))
        .filter(held(now))
        .filter(crate::queries::admin_users::active());
    diesel::select(diesel::dsl::exists(held)).load_one(connection).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granter<Admin> {
    AtCreation,
    Host,
    Admin { by: Admin, expiry: Expiry },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Revocation<Admin> {
    pub at: time::OffsetDateTime,
    pub by: Admin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    pub id: crate::types::AdminPermissionId,
    pub method: StoredMethod,
    pub granted_at: time::OffsetDateTime,
    pub granter: Granter<crate::types::AdminUserId>,
    pub revocation: Option<Revocation<crate::types::AdminUserId>>,
}

#[derive(Clone, Copy, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_user_permissions, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::AdminPermissionId,
    method: StoredMethod,
    granted_at: time::OffsetDateTime,
    #[diesel(select_expression = crate::schema::admin_users::created_at)]
    admin_created_at: time::OffsetDateTime,
    granted_by_admin_user_id: Option<crate::types::AdminUserId>,
    expires_at: Option<time::OffsetDateTime>,
    revoked_at: Option<time::OffsetDateTime>,
    revoked_by_admin_user_id: Option<crate::types::AdminUserId>,
}

impl Grant {
    fn is_live_at(&self, now: crate::TransactionAt) -> bool {
        if self.revocation.is_some() || self.method.current().is_none() {
            return false;
        }
        !matches!(
            self.granter,
            Granter::Admin { expiry: Expiry::At(at), .. } if at <= now.get()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListStatus {
    All,
    Live,
    Past,
}

fn past<QS>(
    now: crate::TransactionAt,
) -> Box<
    dyn diesel::BoxableExpression<
            QS,
            diesel::pg::Pg,
            SqlType = diesel::sql_types::Nullable<diesel::sql_types::Bool>,
        >,
>
where
    crate::schema::admin_user_permissions::revoked_at: diesel::expression::SelectableExpression<QS>,
    crate::schema::admin_user_permissions::expires_at: diesel::expression::SelectableExpression<QS>,
    crate::schema::admin_user_permissions::method: diesel::expression::SelectableExpression<QS>,
    QS: 'static,
{
    let expired = crate::schema::admin_user_permissions::expires_at
        .is_not_null()
        .and(crate::schema::admin_user_permissions::expires_at.le(now));
    let mut is_past: Box<
        dyn diesel::BoxableExpression<
                QS,
                diesel::pg::Pg,
                SqlType = diesel::sql_types::Nullable<diesel::sql_types::Bool>,
            >,
    > = Box::new(crate::schema::admin_user_permissions::revoked_at.is_not_null().or(expired));
    for retired in RetiredMethod::ALL {
        is_past =
            Box::new(is_past.or(crate::schema::admin_user_permissions::method.eq(retired)).or(
                crate::schema::admin_user_permissions::method.eq(LegacyRetiredMethod(retired)),
            ));
    }
    is_past
}

pub async fn list_granted_to(
    connection: &mut crate::ReadConnection<'_>,
    admin_user_id: crate::types::AdminUserId,
    after: Option<i64>,
    status: ListStatus,
) -> Result<crate::Page<Grant>, crate::Error> {
    let now = connection.now();
    let mut list = crate::schema::admin_user_permissions::table
        .inner_join(crate::schema::admin_users::table)
        .filter(crate::schema::admin_user_permissions::admin_user_id.eq(admin_user_id))
        .select(Row::as_select())
        .order(crate::schema::admin_user_permissions::id)
        .into_boxed();
    if let Some(after) = after {
        list = list.filter(crate::schema::admin_user_permissions::id.gt(after));
    }
    match status {
        ListStatus::All => {},
        ListStatus::Live => {
            list = list.filter(held(now));
            for retired in RetiredMethod::ALL {
                list =
                    list.filter(crate::schema::admin_user_permissions::method.ne(retired)).filter(
                        crate::schema::admin_user_permissions::method
                            .ne(LegacyRetiredMethod(retired)),
                    );
            }
        },
        ListStatus::Past => {
            list = list.filter(past(now));
        },
    }
    let page: crate::Page<Row> = list.load_page(connection, PAGE_ROWS).await?;
    let page = page.map(|row| {
        let Row {
            id,
            method,
            granted_at,
            admin_created_at,
            granted_by_admin_user_id,
            expires_at,
            revoked_at,
            revoked_by_admin_user_id,
        } = row;
        let granter = match (granted_by_admin_user_id, expires_at) {
            (None, None) if granted_at == admin_created_at => Granter::AtCreation,
            (None, None) => Granter::Host,
            (Some(by), None) => Granter::Admin { by, expiry: Expiry::Never },
            (Some(by), Some(at)) => Granter::Admin { by, expiry: Expiry::At(at) },
            (None, Some(at)) => {
                unreachable!("{}: granted by the host, and expiring at {at}", *id)
            },
        };
        let revocation = match (revoked_at, revoked_by_admin_user_id) {
            (None, None) => None,
            (Some(at), Some(by)) => Some(Revocation { at, by }),
            (at, by) => {
                unreachable!("{}: revoked at {at:?} by {by:?}, one without the other", *id)
            },
        };
        Grant { id, method, granted_at, granter, revocation }
    });
    for pair in page.rows().windows(2) {
        assert!(*pair[0].id < *pair[1].id, "{} {}", *pair[0].id, *pair[1].id);
    }
    if let Some(after) = after {
        for grant in page.rows() {
            assert!(*grant.id > after, "{} after {after}", *grant.id);
        }
    }
    match status {
        ListStatus::All => {},
        ListStatus::Live => {
            for grant in page.rows() {
                assert!(grant.is_live_at(now), "{}: live filter returned past grant", *grant.id);
            }
        },
        ListStatus::Past => {
            for grant in page.rows() {
                assert!(!grant.is_live_at(now), "{}: past filter returned live grant", *grant.id);
            }
        },
    }
    Ok(page)
}
