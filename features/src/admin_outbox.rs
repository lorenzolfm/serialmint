#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadMessagesPage {
    pub messages: Vec<database::queries::outbox::Dead>,
    pub next_after: Option<database::queries::outbox::MessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum ListDeadMessagesOutcome {
    Listed(DeadMessagesPage),
    Refused(crate::admin_permissions::PermissionRefused),
}

pub async fn list_dead_messages(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    address: Option<database::queries::outbox::Address>,
    after: Option<database::queries::outbox::MessageId>,
) -> Result<ListDeadMessagesOutcome, database::Error> {
    let permission = crate::admin_permissions::Permission::LIST_DEAD_MESSAGES;
    let listed = crate::admin_permissions::permitted_read(
        database,
        token,
        permission,
        async move |connection| {
            let page = database::queries::outbox::list_dead(connection, address, after).await?;
            let next_after =
                if page.more { page.messages.last().map(|dead| dead.id) } else { None };
            Ok(DeadMessagesPage { messages: page.messages, next_after })
        },
    )
    .await?;
    Ok(match listed {
        std::ops::ControlFlow::Continue(page) => ListDeadMessagesOutcome::Listed(page),
        std::ops::ControlFlow::Break(refused) => ListDeadMessagesOutcome::Refused(refused),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ReviveMessageOutcome {
    Revived,
    PastItsExpiry { expires_at: time::OffsetDateTime },
    NoneDead,
    Refused(crate::admin_permissions::PermissionRefused),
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
                return Ok(ReviveMessageOutcome::Refused(refused));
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum DismissMessageOutcome {
    Dismissed,
    NotDead,
    PendingMelt,
    NoSession,
    MustChangePassword,
    Forbidden(crate::admin_permissions::Permission),
}

impl From<crate::admin_permissions::PermissionRefused> for DismissMessageOutcome {
    fn from(refused: crate::admin_permissions::PermissionRefused) -> Self {
        match refused {
            crate::admin_permissions::PermissionRefused::NoSession => Self::NoSession,
            crate::admin_permissions::PermissionRefused::MustChangePassword => {
                Self::MustChangePassword
            },
            crate::admin_permissions::PermissionRefused::Forbidden(permission) => {
                Self::Forbidden(permission)
            },
        }
    }
}

pub async fn dismiss_message(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    id: database::queries::outbox::MessageId,
) -> Result<DismissMessageOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::DISMISS_MESSAGE;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(refused.into());
            }
            let state = database::queries::outbox::message_state_for_update(connection, id).await?;
            match state {
                database::queries::outbox::MessageState::Dead { .. } => {},
                database::queries::outbox::MessageState::Live
                | database::queries::outbox::MessageState::Expired
                | database::queries::outbox::MessageState::Finished => {
                    return Ok(DismissMessageOutcome::NotDead);
                },
            }
            if database::queries::melt_quotes::has_pending_by_pay_message_id(connection, id).await?
            {
                return Ok(DismissMessageOutcome::PendingMelt);
            }
            let deleted = database::queries::outbox::delete_dead(connection, id).await?;
            assert!(deleted, "{id:?}: locked dead outbox row was deleted");
            Ok(DismissMessageOutcome::Dismissed)
        })
        .await
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn dismiss_message_checks_permission_state_and_pending_melt_guard() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "dismiss@example.com").await;
        let fresh_issued =
            crate::admin_permissions::tests::issued(&setup, "must-change@example.com").await;

        let unknown = crate::admin_sessions::Token::generate().unwrap();
        let missing_id = database::queries::outbox::MessageId::new(
            database::types::PositiveBigint::try_from(999_999).unwrap(),
        );
        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &unknown, missing_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::NoSession
        );
        assert_eq!(
            crate::admin_outbox::dismiss_message(
                &setup.database,
                &fresh_issued.signed_in.token,
                missing_id,
            )
            .await
            .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::MustChangePassword
        );
        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &other.token, missing_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::Forbidden(
                crate::admin_permissions::Permission::DISMISS_MESSAGE
            )
        );

        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let relying_party = crate::admin_passkeys::tests::relying_party();
        let keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let grant = crate::admin_permissions::Grant {
            admin: other.public_id,
            permission: crate::admin_permissions::Permission::DISMISS_MESSAGE,
            expiry: database::queries::admin_user_permissions::Expiry::Never,
        };
        let proof = crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
            password: password::Password::try_from(crate::admin_sessions::tests::NEW.to_owned())
                .unwrap(),
            offered: crate::admin_totp::Offered::Nothing,
            client_address: crate::admin_sessions::tests::client_address(),
        });
        assert_eq!(
            crate::admin_permissions::grant(&setup.database, &keys, &first.token, proof, grant)
                .await
                .unwrap(),
            crate::admin_permissions::GrantOutcome::Granted
        );

        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &other.token, missing_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::NotDead
        );

        let address = database::queries::outbox::Address::new("test-dismiss");
        let payload =
            database::queries::outbox::Payload::new(serde_json::json!({"ok": true})).unwrap();
        let (live_id, expired_id, dead_free_id, dead_melt_id) = setup
            .database
            .write(async move |connection| {
                let live_id = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Lasting,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let expired_id = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Expiring(
                        database::queries::outbox::TimeToLive::new(std::time::Duration::from_secs(
                            1,
                        )),
                    ),
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let dead_free_id = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Lasting,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let dead_melt_id = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Lasting,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                Ok((live_id, expired_id, dead_free_id, dead_melt_id))
            })
            .await
            .unwrap();

        let (pg, connection) =
            tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls)
                .await
                .unwrap();
        let pg_task = tokio::spawn(connection);
        pg.execute(
            "UPDATE outbox SET expired_at = expires_at + interval '1 second' WHERE id = $1",
            &[&*expired_id],
        )
        .await
        .unwrap();
        pg.execute(
            "UPDATE outbox SET dead_at = now(), attempts = tries_max, last_error = 'boom' \
             WHERE id = ANY($1)",
            &[&vec![*dead_free_id, *dead_melt_id]],
        )
        .await
        .unwrap();
        pg.execute(
            "INSERT INTO melt_quotes \
             (quote_sha256, request, payment_hash, unit, amount, fee_reserve, created_at, \
              expires_at, pending_at, pay_message_id, state_version) \
             VALUES (decode(repeat('11', 32), 'hex'), 'lnbc100n1test', \
              decode(repeat('22', 32), 'hex'), 'sat', 100, 10, now(), \
              now() + interval '1 hour', now(), $1::bigint, 1)",
            &[&*dead_melt_id],
        )
        .await
        .unwrap();

        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &other.token, live_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::NotDead
        );
        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &other.token, expired_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::NotDead
        );
        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &other.token, dead_melt_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::PendingMelt
        );
        assert_eq!(
            crate::admin_outbox::dismiss_message(&setup.database, &other.token, dead_free_id)
                .await
                .unwrap(),
            crate::admin_outbox::DismissMessageOutcome::Dismissed
        );

        let states = setup
            .database
            .read(async move |connection| {
                database::queries::outbox::message_states(
                    connection,
                    &[live_id, expired_id, dead_melt_id, dead_free_id],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(states.get(&live_id), Some(&database::queries::outbox::MessageState::Live));
        assert_eq!(
            states.get(&expired_id),
            Some(&database::queries::outbox::MessageState::Expired)
        );
        assert_eq!(
            states.get(&dead_melt_id),
            Some(&database::queries::outbox::MessageState::Dead { revivals: 0 })
        );
        assert_eq!(
            states.get(&dead_free_id),
            Some(&database::queries::outbox::MessageState::Finished)
        );

        drop(pg);
        pg_task.await.unwrap().unwrap();
    }
}
