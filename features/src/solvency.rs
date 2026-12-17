#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeysetSolvency {
    pub keyset_id: database::queries::keysets::KeysetIdV2,
    pub unit: database::queries::keysets::MintUnit,
    pub issued_satoshis: u64,
    pub spent_satoshis: u64,
    pub outstanding_satoshis: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeysetLedgerAnomaly {
    pub keyset_id: database::queries::keysets::KeysetIdV2,
    pub unit: database::queries::keysets::MintUnit,
    pub issued_satoshis: u64,
    pub spent_satoshis: u64,
    pub excess_spent_satoshis: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct SolvencyReport {
    pub keysets: Vec<KeysetSolvency>,
    pub total_outstanding_satoshis: u64,
    pub ledger_anomalies: Vec<KeysetLedgerAnomaly>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelBalanceError(String);

impl ChannelBalanceError {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for ChannelBalanceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ChannelBalanceError {}

pub trait ChannelBalance: Send + Sync + 'static {
    fn channel_balance_satoshis<'client>(
        &'client self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<u64, ChannelBalanceError>> + Send + 'client>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelBalanceStatus {
    Available(u64),
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct AdminSolvencyReport {
    pub report: SolvencyReport,
    pub channel_balance: ChannelBalanceStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum GetSolvencyOutcome {
    Reported(AdminSolvencyReport),
    NoSession,
    MustChangePassword,
    Forbidden,
}

fn build_report(
    balances: Vec<database::queries::blind_signatures::KeysetBalance>,
) -> SolvencyReport {
    let mut keysets = Vec::with_capacity(balances.len());
    let mut ledger_anomalies = Vec::new();
    let mut total_outstanding_satoshis = 0_u64;
    for balance in balances {
        let outstanding_satoshis = match balance.outstanding() {
            database::queries::blind_signatures::OutstandingBalance::Solvent(amount) => amount,
            database::queries::blind_signatures::OutstandingBalance::SpentExceedsIssued {
                excess_satoshis,
            } => {
                ledger_anomalies.push(KeysetLedgerAnomaly {
                    keyset_id: balance.keyset_id(),
                    unit: balance.unit(),
                    issued_satoshis: balance.issued_satoshis(),
                    spent_satoshis: balance.spent_satoshis(),
                    excess_spent_satoshis: excess_satoshis,
                });
                0
            },
        };
        if balance.unit() == database::queries::keysets::MintUnit::Sat {
            total_outstanding_satoshis = total_outstanding_satoshis
                .checked_add(outstanding_satoshis)
                .unwrap_or_else(|| unreachable!("total satoshi supply fits in u64"));
        }
        keysets.push(KeysetSolvency {
            keyset_id: balance.keyset_id(),
            unit: balance.unit(),
            issued_satoshis: balance.issued_satoshis(),
            spent_satoshis: balance.spent_satoshis(),
            outstanding_satoshis,
        });
    }
    SolvencyReport { keysets, total_outstanding_satoshis, ledger_anomalies }
}

pub async fn report(database: &database::Pool) -> Result<SolvencyReport, database::Error> {
    let (compacted_keysets, balances) = database
        .write(async |connection| {
            let compacted_keysets = database::queries::blind_signatures::compact_balance_deltas(
                connection,
                database::queries::blind_signatures::COMPACT_BATCH_ROWS_MAX,
            )
            .await?;
            let balances =
                database::queries::blind_signatures::outstanding_by_keyset(connection).await?;
            Ok((compacted_keysets, balances))
        })
        .await?;
    tracing::debug!(compacted_keysets, "compacted keyset balance deltas");
    Ok(build_report(balances))
}

enum AdminReportQuery {
    Reported(SolvencyReport),
    NoSession,
    MustChangePassword,
    Forbidden,
}

pub async fn get_solvency(
    database: &database::Pool,
    channel_balance: &dyn ChannelBalance,
    token: &crate::admin_sessions::Token,
) -> Result<GetSolvencyOutcome, database::Error> {
    let digest = token.digest();
    let queried = database
        .write(async move |connection| {
            let Some(admin) = crate::admin_sessions::authenticated(connection, &digest).await?
            else {
                return Ok(AdminReportQuery::NoSession);
            };
            let permission = crate::admin_permissions::Permission::GET_SOLVENCY;
            match crate::admin_permissions::checked(connection, &admin, permission).await? {
                crate::admin_permissions::Checked::Permitted => {},
                crate::admin_permissions::Checked::Forbidden => {
                    return Ok(AdminReportQuery::Forbidden);
                },
                crate::admin_permissions::Checked::MustChangePassword => {
                    return Ok(AdminReportQuery::MustChangePassword);
                },
            }
            let balances =
                database::queries::blind_signatures::outstanding_by_keyset(connection).await?;
            Ok(AdminReportQuery::Reported(build_report(balances)))
        })
        .await?;
    let report = match queried {
        AdminReportQuery::Reported(report) => report,
        AdminReportQuery::NoSession => return Ok(GetSolvencyOutcome::NoSession),
        AdminReportQuery::MustChangePassword => return Ok(GetSolvencyOutcome::MustChangePassword),
        AdminReportQuery::Forbidden => return Ok(GetSolvencyOutcome::Forbidden),
    };
    let channel_balance = match channel_balance.channel_balance_satoshis().await {
        Ok(satoshis) => ChannelBalanceStatus::Available(satoshis),
        Err(error) => {
            tracing::warn!(%error, "channel balance unavailable for admin solvency check");
            ChannelBalanceStatus::Unavailable
        },
    };
    Ok(GetSolvencyOutcome::Reported(AdminSolvencyReport { report, channel_balance }))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn report_sums_outstanding_satoshis_for_sat_keysets() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let derived = keys.active_keyset_for(&initial).unwrap();
        let amount = database::queries::Denomination::new(8).unwrap();
        let blinding = cashu::Scalar::from_bytes(&[0x19; cashu::SCALAR_BYTES]).unwrap();
        let blinded = cashu::blind(b"solvency-unit-secret", &blinding).unwrap();
        let signed = cashu::sign_with_dleq(derived.secret_key(amount), &blinded).unwrap();
        let new_signature = database::queries::blind_signatures::NewBlindSignature::new(
            &initial, blinded, amount, signed,
        );
        let batch = database::queries::NonEmptyBatch::try_from_vec(vec![new_signature]).unwrap();
        setup
            .database
            .write(async |connection| {
                database::queries::blind_signatures::insert_batch(
                    connection,
                    &batch,
                    database::queries::blind_signatures::SignatureQuote::Swap,
                    None,
                )
                .await
            })
            .await
            .unwrap();

        let second_blinded = cashu::blind(b"solvency-unit-secret-2", &blinding).unwrap();
        let second_signed =
            cashu::sign_with_dleq(derived.secret_key(amount), &second_blinded).unwrap();
        let second_signature = database::queries::blind_signatures::NewBlindSignature::new(
            &initial,
            second_blinded,
            amount,
            second_signed,
        );
        let second_batch =
            database::queries::NonEmptyBatch::try_from_vec(vec![second_signature]).unwrap();
        setup
            .database
            .write(async |connection| {
                database::queries::blind_signatures::insert_batch(
                    connection,
                    &second_batch,
                    database::queries::blind_signatures::SignatureQuote::Swap,
                    None,
                )
                .await
            })
            .await
            .unwrap();

        let report = crate::solvency::report(&setup.database).await.unwrap();
        assert_eq!(report.total_outstanding_satoshis, 16);
        assert_eq!(report.keysets.len(), 1);
        assert_eq!(report.keysets[0].outstanding_satoshis, 16);
        assert_eq!(report.ledger_anomalies, Vec::new());

        let (client, connection) =
            tokio_postgres::connect(setup.test_database.url(), tokio_postgres::NoTls)
                .await
                .unwrap();
        tokio::spawn(connection);
        let delta_rows: i64 = client
            .query_one("SELECT COUNT(*) FROM keyset_balance_deltas", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(delta_rows, 1);
    }

    struct StubBalance(Result<u64, crate::solvency::ChannelBalanceError>);

    impl crate::solvency::ChannelBalance for StubBalance {
        fn channel_balance_satoshis<'client>(
            &'client self,
        ) -> std::pin::Pin<
            Box<
                dyn Future<Output = Result<u64, crate::solvency::ChannelBalanceError>>
                    + Send
                    + 'client,
            >,
        > {
            let result = self.0.clone();
            Box::pin(async move { result })
        }
    }

    #[tokio::test]
    async fn get_solvency_checks_session_permission_and_handles_channel_balance_availability() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let derived = keys.active_keyset_for(&initial).unwrap();
        let amount = database::queries::Denomination::new(16).unwrap();
        let blinding = cashu::Scalar::from_bytes(&[0x21; cashu::SCALAR_BYTES]).unwrap();
        let blinded = cashu::blind(b"solvency-admin-secret", &blinding).unwrap();
        let signed = cashu::sign_with_dleq(derived.secret_key(amount), &blinded).unwrap();
        let new_signature = database::queries::blind_signatures::NewBlindSignature::new(
            &initial, blinded, amount, signed,
        );
        let batch = database::queries::NonEmptyBatch::try_from_vec(vec![new_signature]).unwrap();
        setup
            .database
            .write(async |connection| {
                database::queries::blind_signatures::insert_batch(
                    connection,
                    &batch,
                    database::queries::blind_signatures::SignatureQuote::Swap,
                    None,
                )
                .await
            })
            .await
            .unwrap();

        let available = StubBalance(Ok(1_000));
        let unavailable = StubBalance(Err(crate::solvency::ChannelBalanceError::new("lnd down")));

        let unknown_token = crate::admin_sessions::Token::generate().unwrap();
        let no_session = crate::solvency::get_solvency(&setup.database, &available, &unknown_token)
            .await
            .unwrap();
        assert_eq!(no_session, crate::solvency::GetSolvencyOutcome::NoSession);

        let initial_signed = setup.signed_in(setup.password.expose()).await;
        let must_change =
            crate::solvency::get_solvency(&setup.database, &available, &initial_signed.token)
                .await
                .unwrap();
        assert_eq!(must_change, crate::solvency::GetSolvencyOutcome::MustChangePassword);

        let first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "solv-other@example.com").await;

        let forbidden =
            crate::solvency::get_solvency(&setup.database, &available, &other.token).await.unwrap();
        assert_eq!(forbidden, crate::solvency::GetSolvencyOutcome::Forbidden);

        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let proof = crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
            password: password::Password::try_from(crate::admin_sessions::tests::NEW.to_owned())
                .unwrap(),
            offered: crate::admin_totp::Offered::Nothing,
            client_address: crate::admin_sessions::tests::client_address(),
        });
        let granted = crate::admin_permissions::grant(
            &setup.database,
            &step_up_keys,
            &first.token,
            proof,
            crate::admin_permissions::Grant {
                admin: other.public_id,
                permission: crate::admin_permissions::Permission::GET_SOLVENCY,
                expiry: database::queries::admin_user_permissions::Expiry::Never,
            },
        )
        .await
        .unwrap();
        assert_eq!(granted, crate::admin_permissions::GrantOutcome::Granted);

        let reported =
            crate::solvency::get_solvency(&setup.database, &available, &other.token).await.unwrap();
        let crate::solvency::GetSolvencyOutcome::Reported(admin_report) = reported else {
            panic!("expected Reported, got {reported:?}");
        };
        assert_eq!(admin_report.report.total_outstanding_satoshis, 16);
        assert_eq!(admin_report.report.keysets.len(), 1);
        assert_eq!(admin_report.report.ledger_anomalies, Vec::new());
        assert_eq!(
            admin_report.channel_balance,
            crate::solvency::ChannelBalanceStatus::Available(1_000)
        );

        let degraded = crate::solvency::get_solvency(&setup.database, &unavailable, &other.token)
            .await
            .unwrap();
        let crate::solvency::GetSolvencyOutcome::Reported(degraded_report) = degraded else {
            panic!("expected Reported on unavailable balance, got {degraded:?}");
        };
        assert_eq!(degraded_report.report.total_outstanding_satoshis, 16);
        assert_eq!(
            degraded_report.channel_balance,
            crate::solvency::ChannelBalanceStatus::Unavailable
        );
    }
}
