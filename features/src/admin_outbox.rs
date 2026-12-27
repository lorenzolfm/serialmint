#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadMessagesPage {
    pub messages: Vec<database::queries::outbox::Dead>,
    pub next_after: Option<database::queries::outbox::MessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadMessagesMetadataPage {
    pub messages: Vec<database::queries::outbox::DeadMetadata>,
    pub next_after: Option<database::queries::outbox::MessageId>,
}

pub async fn list_dead_messages(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    address: Option<database::queries::outbox::Address>,
    after: Option<database::queries::outbox::MessageId>,
) -> Result<DeadMessagesPage, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_DEAD_MESSAGES);
    let page = database::queries::outbox::list_dead(connection, address, after).await?;
    let next_after = if page.more { page.messages.last().map(|dead| dead.id) } else { None };
    Ok(DeadMessagesPage { messages: page.messages, next_after })
}

pub async fn list_dead_messages_metadata(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    address: Option<database::queries::outbox::Address>,
    after: Option<database::queries::outbox::MessageId>,
) -> Result<DeadMessagesMetadataPage, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::LIST_DEAD_MESSAGES);
    let page = database::queries::outbox::list_dead_metadata(connection, address, after).await?;
    let next_after = if page.more { page.messages.last().map(|dead| dead.id) } else { None };
    Ok(DeadMessagesMetadataPage { messages: page.messages, next_after })
}

pub async fn revive_message(
    connection: &mut database::WriteConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    id: database::queries::outbox::MessageId,
    addresses: &[database::queries::outbox::Address],
) -> Result<database::queries::outbox::Revival, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::REVIVE_MESSAGE);
    database::queries::outbox::revive(connection, id, addresses).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum DismissMessageOutcome {
    Dismissed,
    NotDead,
    PendingMelt,
}

pub async fn dismiss_message(
    connection: &mut database::WriteConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
    id: database::queries::outbox::MessageId,
) -> Result<DismissMessageOutcome, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::DISMISS_MESSAGE);
    let state = database::queries::outbox::message_state_for_update(connection, id).await?;
    match state {
        database::queries::outbox::MessageState::Dead { .. } => {},
        database::queries::outbox::MessageState::Live
        | database::queries::outbox::MessageState::Expired
        | database::queries::outbox::MessageState::Finished => {
            return Ok(DismissMessageOutcome::NotDead);
        },
    }
    if database::queries::melt_quotes::has_pending_by_pay_message_id(connection, id).await? {
        return Ok(DismissMessageOutcome::PendingMelt);
    }
    let deleted = database::queries::outbox::delete_dead(connection, id).await?;
    assert!(deleted, "{id:?}: locked dead outbox row was deleted");
    Ok(DismissMessageOutcome::Dismissed)
}

#[cfg(test)]
mod tests {
    async fn dismiss_message(
        database: &database::Pool,
        token: &crate::admin_sessions::Token,
        id: database::queries::outbox::MessageId,
    ) -> Result<
        Result<
            crate::admin_outbox::DismissMessageOutcome,
            crate::admin_permissions::PermissionRefused,
        >,
        database::Error,
    > {
        let permission = crate::admin_permissions::Permission::DISMISS_MESSAGE;
        crate::admin_permissions::tests::run(
            database,
            token,
            permission,
            async |connection, permitted| {
                crate::admin_outbox::dismiss_message(connection, permitted, id).await
            },
        )
        .await
    }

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
            dismiss_message(&setup.database, &unknown, missing_id).await.unwrap(),
            Err(crate::admin_permissions::PermissionRefused::NoSession)
        );
        assert_eq!(
            dismiss_message(&setup.database, &fresh_issued.signed_in.token, missing_id,)
                .await
                .unwrap(),
            Err(crate::admin_permissions::PermissionRefused::MustChangePassword)
        );
        assert_eq!(
            dismiss_message(&setup.database, &other.token, missing_id).await.unwrap(),
            Err(crate::admin_permissions::PermissionRefused::Forbidden(
                crate::admin_permissions::Permission::DISMISS_MESSAGE
            ))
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
            dismiss_message(&setup.database, &other.token, missing_id).await.unwrap(),
            Ok(crate::admin_outbox::DismissMessageOutcome::NotDead)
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
            dismiss_message(&setup.database, &other.token, live_id).await.unwrap(),
            Ok(crate::admin_outbox::DismissMessageOutcome::NotDead)
        );
        assert_eq!(
            dismiss_message(&setup.database, &other.token, expired_id).await.unwrap(),
            Ok(crate::admin_outbox::DismissMessageOutcome::NotDead)
        );
        assert_eq!(
            dismiss_message(&setup.database, &other.token, dead_melt_id).await.unwrap(),
            Ok(crate::admin_outbox::DismissMessageOutcome::PendingMelt)
        );
        assert_eq!(
            dismiss_message(&setup.database, &other.token, dead_free_id).await.unwrap(),
            Ok(crate::admin_outbox::DismissMessageOutcome::Dismissed)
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

    async fn list_dead_messages(
        database: &database::Pool,
        token: &crate::admin_sessions::Token,
        address: Option<database::queries::outbox::Address>,
        after: Option<database::queries::outbox::MessageId>,
    ) -> Result<
        Result<crate::admin_outbox::DeadMessagesPage, crate::admin_permissions::PermissionRefused>,
        database::Error,
    > {
        let permission = crate::admin_permissions::Permission::LIST_DEAD_MESSAGES;
        crate::admin_permissions::tests::run(
            database,
            token,
            permission,
            async |connection, permitted| {
                crate::admin_outbox::list_dead_messages(connection, permitted, address, after).await
            },
        )
        .await
    }

    async fn list_dead_messages_metadata(
        database: &database::Pool,
        token: &crate::admin_sessions::Token,
        address: Option<database::queries::outbox::Address>,
        after: Option<database::queries::outbox::MessageId>,
    ) -> Result<
        Result<
            crate::admin_outbox::DeadMessagesMetadataPage,
            crate::admin_permissions::PermissionRefused,
        >,
        database::Error,
    > {
        let permission = crate::admin_permissions::Permission::LIST_DEAD_MESSAGES;
        crate::admin_permissions::tests::run(
            database,
            token,
            permission,
            async |connection, permitted| {
                crate::admin_outbox::list_dead_messages_metadata(
                    connection, permitted, address, after,
                )
                .await
            },
        )
        .await
    }

    #[tokio::test]
    async fn list_dead_messages_metadata_checks_permissions_and_matches_list_dead_messages() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "list-dead@example.com").await;
        let fresh_issued =
            crate::admin_permissions::tests::issued(&setup, "must-change-dead@example.com").await;

        let unknown = crate::admin_sessions::Token::generate().unwrap();
        assert_eq!(
            list_dead_messages_metadata(&setup.database, &unknown, None, None).await.unwrap(),
            Err(crate::admin_permissions::PermissionRefused::NoSession)
        );
        assert_eq!(
            list_dead_messages_metadata(
                &setup.database,
                &fresh_issued.signed_in.token,
                None,
                None,
            )
            .await
            .unwrap(),
            Err(crate::admin_permissions::PermissionRefused::MustChangePassword)
        );
        assert_eq!(
            list_dead_messages_metadata(&setup.database, &other.token, None, None).await.unwrap(),
            Err(crate::admin_permissions::PermissionRefused::Forbidden(
                crate::admin_permissions::Permission::LIST_DEAD_MESSAGES
            ))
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
            permission: crate::admin_permissions::Permission::LIST_DEAD_MESSAGES,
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

        let empty = list_dead_messages_metadata(&setup.database, &other.token, None, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(empty.messages, []);
        assert_eq!(empty.next_after, None);

        let alpha = database::queries::outbox::Address::new("test-alpha");
        let beta = database::queries::outbox::Address::new("test-beta");
        let payload =
            database::queries::outbox::Payload::new(serde_json::json!({"secret": "value"}))
                .unwrap();
        let (lasting_id, expiring_id) = setup
            .database
            .write(async move |connection| {
                let lasting_id = database::queries::outbox::send(
                    connection,
                    alpha,
                    &payload,
                    database::queries::outbox::Kind::Lasting,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let expiring_id = database::queries::outbox::send(
                    connection,
                    beta,
                    &payload,
                    database::queries::outbox::Kind::Expiring(
                        database::queries::outbox::TimeToLive::new(std::time::Duration::from_secs(
                            3600,
                        )),
                    ),
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                Ok((lasting_id, expiring_id))
            })
            .await
            .unwrap();

        let (pg, connection) =
            tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls)
                .await
                .unwrap();
        let pg_task = tokio::spawn(connection);
        pg.execute(
            "UPDATE outbox SET dead_at = created_at, attempts = tries_max, last_error = 'boom' \
             WHERE id = ANY($1)",
            &[&vec![*lasting_id, *expiring_id]],
        )
        .await
        .unwrap();

        let to_metadata =
            |dead: database::queries::outbox::Dead| database::queries::outbox::DeadMetadata {
                id: dead.id,
                address: dead.address,
                created_at: dead.created_at,
                dead_at: dead.dead_at,
                attempts: dead.attempts,
                revivals: dead.revivals,
                expiry: dead.expiry,
            };

        for (address, after) in [
            (None, None),
            (Some(alpha), None),
            (Some(beta), None),
            (None, Some(lasting_id)),
            (Some(alpha), Some(lasting_id)),
        ] {
            let full = list_dead_messages(&setup.database, &other.token, address, after)
                .await
                .unwrap()
                .unwrap();
            let meta = list_dead_messages_metadata(&setup.database, &other.token, address, after)
                .await
                .unwrap()
                .unwrap();
            let expected: Vec<_> = full.messages.into_iter().map(to_metadata).collect();
            assert_eq!(meta.messages, expected);
            assert_eq!(meta.next_after, full.next_after);
        }

        let all = list_dead_messages_metadata(&setup.database, &other.token, None, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(all.messages.len(), 2);
        assert_eq!(all.messages[0].id, lasting_id);
        assert_eq!(all.messages[0].expiry, database::queries::outbox::Expiry::Lasting);
        assert_eq!(all.messages[1].id, expiring_id);
        assert!(matches!(all.messages[1].expiry, database::queries::outbox::Expiry::Expiring(_)));
        assert_eq!(all.next_after, None);

        pg.batch_execute(
            "INSERT INTO outbox ( \
               address, payload, created_at, attempts, available_at, last_error, dead_at, \
               tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency \
             ) SELECT 'test-alpha', '{}', now(), 12, now(), 'refused', now(), 12, 1000, 600000, \
                 0, 'lasting', 'concurrent' \
             FROM generate_series(1, 99)",
        )
        .await
        .unwrap();

        let full_first =
            list_dead_messages(&setup.database, &other.token, None, None).await.unwrap().unwrap();
        let meta_first = list_dead_messages_metadata(&setup.database, &other.token, None, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(meta_first.messages.len(), 100);
        assert_eq!(meta_first.next_after, full_first.next_after);
        assert!(meta_first.next_after.is_some());
        let expected_first: Vec<_> = full_first.messages.into_iter().map(to_metadata).collect();
        assert_eq!(meta_first.messages, expected_first);

        let meta_second =
            list_dead_messages_metadata(&setup.database, &other.token, None, meta_first.next_after)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(meta_second.messages.len(), 1);
        assert_eq!(meta_second.next_after, None);

        drop(pg);
        pg_task.await.unwrap().unwrap();
    }
}
