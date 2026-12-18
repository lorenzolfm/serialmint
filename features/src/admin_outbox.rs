#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadMessagesPage {
    pub messages: Vec<database::queries::outbox::Dead>,
    pub next_after: Option<database::queries::outbox::MessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListDeadMessagesOutcome {
    Listed(DeadMessagesPage),
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl From<crate::admin_permissions::PermissionRefused> for ListDeadMessagesOutcome {
    fn from(refused: crate::admin_permissions::PermissionRefused) -> Self {
        match refused {
            crate::admin_permissions::PermissionRefused::NoSession => Self::NoSession,
            crate::admin_permissions::PermissionRefused::MustChangePassword => {
                Self::MustChangePassword
            },
            crate::admin_permissions::PermissionRefused::Forbidden => Self::Forbidden,
        }
    }
}

pub async fn list_dead_messages(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    address: Option<database::queries::outbox::Address>,
    after: Option<database::queries::outbox::MessageId>,
) -> Result<ListDeadMessagesOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::LIST_DEAD_MESSAGES;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(refused.into());
            }
            let page = database::queries::outbox::list_dead(connection, address, after).await?;
            let next_after =
                if page.more { page.messages.last().map(|dead| dead.id) } else { None };
            Ok(ListDeadMessagesOutcome::Listed(DeadMessagesPage {
                messages: page.messages,
                next_after,
            }))
        })
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ReviveMessageOutcome {
    Revived,
    PastItsExpiry { expires_at: time::OffsetDateTime },
    NoneDead,
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl From<crate::admin_permissions::PermissionRefused> for ReviveMessageOutcome {
    fn from(refused: crate::admin_permissions::PermissionRefused) -> Self {
        match refused {
            crate::admin_permissions::PermissionRefused::NoSession => Self::NoSession,
            crate::admin_permissions::PermissionRefused::MustChangePassword => {
                Self::MustChangePassword
            },
            crate::admin_permissions::PermissionRefused::Forbidden => Self::Forbidden,
        }
    }
}

pub async fn revive_message(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    id: database::queries::outbox::MessageId,
    addresses: &[database::queries::outbox::Address],
) -> Result<ReviveMessageOutcome, database::Error> {
    let digest = token.digest();
    let addresses = addresses.to_vec();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::REVIVE_MESSAGE;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(refused.into());
            }
            let outcome =
                match database::queries::outbox::revive(connection, id, &addresses).await? {
                    database::queries::outbox::Revival::Revived => ReviveMessageOutcome::Revived,
                    database::queries::outbox::Revival::PastItsExpiry { expires_at } => {
                        ReviveMessageOutcome::PastItsExpiry { expires_at }
                    },
                    database::queries::outbox::Revival::NoneDead => ReviveMessageOutcome::NoneDead,
                };
            Ok(outcome)
        })
        .await
}
