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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LndBalances {
    pub channel_local_satoshis: u64,
    pub channel_pending_open_satoshis: Option<u64>,
    pub channel_unsettled_satoshis: Option<u64>,
    pub channel_limbo_satoshis: u64,
    pub onchain_confirmed_satoshis: u64,
    pub onchain_unconfirmed_satoshis: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReserveBalanceError {
    Unavailable(String),
    WalletUnavailable { channel_local_satoshis: u64, message: String },
}

impl std::fmt::Display for ReserveBalanceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) | Self::WalletUnavailable { message, .. } => {
                formatter.write_str(message)
            },
        }
    }
}

impl std::error::Error for ReserveBalanceError {}

pub type ReserveBalanceFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<LndBalances, ReserveBalanceError>> + Send + 'a>,
>;

pub trait ReserveBalance: Send + Sync + 'static {
    fn reserve_balances(&self) -> ReserveBalanceFuture<'_>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolvencyStatus {
    Solvent,
    LimboCovered { deficit_satoshis: std::num::NonZeroU64 },
    Insolvent { deficit_satoshis: u64, uncovered_deficit_satoshis: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct SolvencyEvaluation {
    reserves: LndBalances,
    total_reserves_satoshis: u64,
    status: SolvencyStatus,
}

impl SolvencyEvaluation {
    #[must_use]
    pub const fn reserves(&self) -> LndBalances {
        self.reserves
    }

    #[must_use]
    pub const fn total_reserves_satoshis(&self) -> u64 {
        self.total_reserves_satoshis
    }

    #[must_use]
    pub const fn status(&self) -> SolvencyStatus {
        self.status
    }

    #[must_use]
    pub const fn is_solvent(&self) -> bool {
        matches!(self.status, SolvencyStatus::Solvent | SolvencyStatus::LimboCovered { .. })
    }

    #[must_use]
    pub const fn deficit_satoshis(&self) -> u64 {
        match self.status {
            SolvencyStatus::Solvent => 0,
            SolvencyStatus::LimboCovered { deficit_satoshis } => deficit_satoshis.get(),
            SolvencyStatus::Insolvent { deficit_satoshis, .. } => deficit_satoshis,
        }
    }

    #[must_use]
    pub const fn uncovered_deficit_satoshis(&self) -> u64 {
        match self.status {
            SolvencyStatus::Solvent | SolvencyStatus::LimboCovered { .. } => 0,
            SolvencyStatus::Insolvent { uncovered_deficit_satoshis, .. } => {
                uncovered_deficit_satoshis
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
#[non_exhaustive]
pub struct SolvencyReport {
    pub keysets: Vec<KeysetSolvency>,
    pub total_outstanding_satoshis: u64,
    pub paid_unminted_satoshis: u64,
    pub pending_melt_amount_satoshis: u64,
    pub pending_melt_fee_reserve_satoshis: u64,
    pub total_liabilities_satoshis: u64,
    pub ledger_anomalies: Vec<KeysetLedgerAnomaly>,
}

impl SolvencyReport {
    pub fn evaluate(
        &self,
        reserves: LndBalances,
    ) -> Result<SolvencyEvaluation, ReserveBalanceError> {
        reserves.evaluate(self.total_liabilities_satoshis, self.ledger_anomalies.len())
    }
}

impl LndBalances {
    pub fn evaluate(
        self,
        liabilities_satoshis: u64,
        ledger_anomalies: usize,
    ) -> Result<SolvencyEvaluation, ReserveBalanceError> {
        let total_reserves_satoshis =
            self.channel_local_satoshis.checked_add(self.onchain_confirmed_satoshis).ok_or_else(
                || ReserveBalanceError::Unavailable("LND reserve total exceeds u64".to_owned()),
            )?;
        let total_backing_satoshis =
            total_reserves_satoshis.checked_add(self.channel_limbo_satoshis).ok_or_else(|| {
                ReserveBalanceError::Unavailable("LND reserve total exceeds u64".to_owned())
            })?;
        let deficit_satoshis = liabilities_satoshis.saturating_sub(total_reserves_satoshis);
        let uncovered_deficit_satoshis =
            liabilities_satoshis.saturating_sub(total_backing_satoshis);
        assert!(uncovered_deficit_satoshis <= deficit_satoshis);
        assert_eq!(
            uncovered_deficit_satoshis,
            deficit_satoshis.saturating_sub(self.channel_limbo_satoshis),
        );
        let status = if ledger_anomalies > 0 || uncovered_deficit_satoshis > 0 {
            SolvencyStatus::Insolvent { deficit_satoshis, uncovered_deficit_satoshis }
        } else if let Some(deficit_satoshis) = std::num::NonZeroU64::new(deficit_satoshis) {
            assert_eq!(ledger_anomalies, 0);
            assert_eq!(uncovered_deficit_satoshis, 0);
            assert!(self.channel_limbo_satoshis >= deficit_satoshis.get());
            SolvencyStatus::LimboCovered { deficit_satoshis }
        } else {
            assert_eq!(ledger_anomalies, 0);
            assert_eq!(deficit_satoshis, 0);
            SolvencyStatus::Solvent
        };
        Ok(SolvencyEvaluation { reserves: self, total_reserves_satoshis, status })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveBalanceStatus {
    Available(SolvencyEvaluation),
    ChannelOnly(u64),
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct AdminSolvencyReport {
    pub report: SolvencyReport,
    pub reserves: ReserveBalanceStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum GetSolvencyOutcome {
    Reported(AdminSolvencyReport),
    NoSession,
    MustChangePassword,
    Forbidden,
}

impl From<crate::admin_permissions::PermissionRefused> for GetSolvencyOutcome {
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

async fn report_in(
    connection: &mut database::ReadConnection<'_>,
) -> Result<SolvencyReport, database::Error> {
    let snapshot = database::queries::solvency::snapshot(connection).await?;
    let balances = snapshot.balances;
    let mut keysets = Vec::with_capacity(balances.len());
    let mut ledger_anomalies = Vec::new();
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
        keysets.push(KeysetSolvency {
            keyset_id: balance.keyset_id(),
            unit: balance.unit(),
            issued_satoshis: balance.issued_satoshis(),
            spent_satoshis: balance.spent_satoshis(),
            outstanding_satoshis,
        });
    }
    assert!(ledger_anomalies.len() <= keysets.len());
    Ok(SolvencyReport {
        keysets,
        total_outstanding_satoshis: snapshot.outstanding_satoshis,
        paid_unminted_satoshis: snapshot.paid_unminted_satoshis,
        pending_melt_amount_satoshis: snapshot.pending_melt_amount_satoshis,
        pending_melt_fee_reserve_satoshis: snapshot.pending_melt_fee_reserve_satoshis,
        total_liabilities_satoshis: snapshot.liabilities_satoshis,
        ledger_anomalies,
    })
}

pub async fn report(database: &database::Pool) -> Result<SolvencyReport, database::Error> {
    let (compacted_keysets, report) = database
        .write(async |connection| {
            let compacted_keysets = database::queries::blind_signatures::compact_balance_deltas(
                connection,
                database::queries::blind_signatures::COMPACT_BATCH_ROWS_MAX,
            )
            .await?;
            let report = report_in(connection).await?;
            Ok((compacted_keysets, report))
        })
        .await?;
    tracing::debug!(compacted_keysets, "compacted keyset balance deltas");
    Ok(report)
}

pub async fn get_solvency(
    database: &database::Pool,
    reserves: &dyn ReserveBalance,
    token: &crate::admin_sessions::Token,
) -> Result<GetSolvencyOutcome, database::Error> {
    let digest = token.digest();
    let queried = database
        .write(async move |connection| {
            let permission = crate::admin_permissions::Permission::GET_SOLVENCY;
            if let std::ops::ControlFlow::Break(refused) =
                crate::admin_permissions::permitted(connection, &digest, permission).await?
            {
                return Ok(std::ops::ControlFlow::Break(refused));
            }
            let report = report_in(connection).await?;
            Ok(std::ops::ControlFlow::Continue(report))
        })
        .await?;
    let report = match queried {
        std::ops::ControlFlow::Continue(report) => report,
        std::ops::ControlFlow::Break(refused) => return Ok(refused.into()),
    };
    let balances = reserves.reserve_balances().await;
    let reserves = match balances.and_then(|balances| report.evaluate(balances)) {
        Ok(evaluation) => ReserveBalanceStatus::Available(evaluation),
        Err(error) => {
            tracing::warn!(%error, "LND reserve balances unavailable for admin solvency check");
            match error {
                ReserveBalanceError::WalletUnavailable { channel_local_satoshis, .. } => {
                    ReserveBalanceStatus::ChannelOnly(channel_local_satoshis)
                },
                ReserveBalanceError::Unavailable(_) => ReserveBalanceStatus::Unavailable,
            }
        },
    };
    Ok(GetSolvencyOutcome::Reported(AdminSolvencyReport { report, reserves }))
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
        assert_eq!(report.paid_unminted_satoshis, 0);
        assert_eq!(report.pending_melt_amount_satoshis, 0);
        assert_eq!(report.pending_melt_fee_reserve_satoshis, 0);
        assert_eq!(report.total_liabilities_satoshis, 16);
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

    async fn setup_with_outstanding_ecash() -> crate::admin_sessions::tests::Setup {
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
        let blinded = cashu::blind(b"solvency-quote-secret", &blinding).unwrap();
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
        setup
    }

    #[tokio::test]
    async fn report_includes_paid_unminted_mint_quotes_and_pending_melt_reserves() {
        let setup = setup_with_outstanding_ecash().await;
        let insert_mint_quotes = "
            INSERT INTO mint_quotes (
                quote_sha256, unit, amount, created_at, expires_at, updated_at,
                request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
            ) VALUES
                (decode(repeat('01', 32), 'hex'), 'sat', 100, now(), now() + interval '1 hour',
                 now(), 'lnbcrt100n1p000000q', decode(repeat('11', 32), 'hex'),
                 100, 30, now(), NULL),
                (decode(repeat('02', 32), 'hex'), 'sat', 50, now(), now() + interval '1 hour',
                 now(), 'lnbcrt50n1p0000002', decode(repeat('12', 32), 'hex'),
                 50, 50, now(), now()),
                (decode(repeat('03', 32), 'hex'), 'sat', 25, now(), now() + interval '1 hour',
                 now(), 'lnbcrt25n1p0000003', decode(repeat('13', 32), 'hex'),
                 0, 0, NULL, NULL)
        ";
        setup.client.execute(insert_mint_quotes, &[]).await.unwrap();

        let insert_melt_quotes = "
            INSERT INTO melt_quotes (
                quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                created_at, expires_at, pending_at, pay_message_id, paid_at, fee_paid,
                preimage, state_version
            ) VALUES
                (decode(repeat('21', 32), 'hex'), 'sat', 10, 2, 'lnbcrt100n1p000000q',
                 decode(repeat('31', 32), 'hex'), now(), now() + interval '1 hour',
                 now(), 1, NULL, NULL, NULL, 1),
                (decode(repeat('22', 32), 'hex'), 'sat', 80, 5, 'lnbcrt80n1p0000002',
                 decode(repeat('32', 32), 'hex'), now(), now() + interval '1 hour',
                 NULL, NULL, NULL, NULL, NULL, 0),
                (decode(repeat('23', 32), 'hex'), 'sat', 60, 4, 'lnbcrt60n1p0000003',
                 decode(repeat('33', 32), 'hex'), now(), now() + interval '1 hour',
                 now(), NULL, now(), 2, decode(repeat('43', 32), 'hex'), 2)
        ";
        setup.client.execute(insert_melt_quotes, &[]).await.unwrap();

        let report = crate::solvency::report(&setup.database).await.unwrap();
        assert_eq!(report.total_outstanding_satoshis, 16);
        assert_eq!(report.paid_unminted_satoshis, 70);
        assert_eq!(report.pending_melt_amount_satoshis, 10);
        assert_eq!(report.pending_melt_fee_reserve_satoshis, 2);
        assert_eq!(report.total_liabilities_satoshis, 16 + 70);
        assert_eq!(report.ledger_anomalies, Vec::new());
    }

    #[test]
    fn evaluate_detects_solvent_insolvent_and_ledger_anomalies() {
        let base_report = crate::solvency::SolvencyReport {
            keysets: Vec::new(),
            total_outstanding_satoshis: 150,
            paid_unminted_satoshis: 50,
            pending_melt_amount_satoshis: 40,
            pending_melt_fee_reserve_satoshis: 10,
            total_liabilities_satoshis: 200,
            ledger_anomalies: Vec::new(),
        };
        let balances = crate::solvency::LndBalances {
            channel_local_satoshis: 165,
            channel_pending_open_satoshis: Some(30),
            channel_unsettled_satoshis: Some(20),
            channel_limbo_satoshis: 0,
            onchain_confirmed_satoshis: 40,
            onchain_unconfirmed_satoshis: 15,
        };
        let provisional = crate::solvency::LndBalances { channel_local_satoshis: 159, ..balances };
        let provisional_check = base_report.evaluate(provisional).unwrap();
        assert!(!provisional_check.is_solvent());
        assert_eq!(
            provisional_check.status(),
            crate::solvency::SolvencyStatus::Insolvent {
                deficit_satoshis: 1,
                uncovered_deficit_satoshis: 1,
            },
        );
        assert_eq!(provisional_check.total_reserves_satoshis(), 199);
        assert_eq!(provisional_check.deficit_satoshis(), 1);
        assert_eq!(provisional_check.uncovered_deficit_satoshis(), 1);
        let overflow =
            crate::solvency::LndBalances { channel_local_satoshis: u64::MAX, ..balances };
        assert!(base_report.evaluate(overflow).is_err());
        let limbo_overflow =
            crate::solvency::LndBalances { channel_limbo_satoshis: u64::MAX, ..balances };
        assert!(base_report.evaluate(limbo_overflow).is_err());

        let solvent = base_report.evaluate(balances).unwrap();
        assert!(solvent.is_solvent());
        assert_eq!(solvent.status(), crate::solvency::SolvencyStatus::Solvent);
        assert_eq!(solvent.total_reserves_satoshis(), 205);
        assert_eq!(solvent.deficit_satoshis(), 0);
        assert_eq!(solvent.uncovered_deficit_satoshis(), 0);

        let exact = crate::solvency::LndBalances {
            channel_local_satoshis: 200,
            ..crate::solvency::LndBalances::default()
        };
        let exact_eval = base_report.evaluate(exact).unwrap();
        assert!(exact_eval.is_solvent());
        assert_eq!(exact_eval.status(), crate::solvency::SolvencyStatus::Solvent);
        assert_eq!(exact_eval.total_reserves_satoshis(), 200);
        assert_eq!(exact_eval.deficit_satoshis(), 0);
        assert_eq!(exact_eval.uncovered_deficit_satoshis(), 0);

        let limbo_covered = crate::solvency::LndBalances {
            channel_local_satoshis: 150,
            channel_limbo_satoshis: 50,
            ..crate::solvency::LndBalances::default()
        };
        let limbo_eval = base_report.evaluate(limbo_covered).unwrap();
        assert!(limbo_eval.is_solvent());
        assert_eq!(
            limbo_eval.status(),
            crate::solvency::SolvencyStatus::LimboCovered {
                deficit_satoshis: std::num::NonZeroU64::new(50).unwrap(),
            },
        );
        assert_eq!(limbo_eval.total_reserves_satoshis(), 150);
        assert_eq!(limbo_eval.deficit_satoshis(), 50);
        assert_eq!(limbo_eval.uncovered_deficit_satoshis(), 0);

        let partially_covered = crate::solvency::LndBalances {
            channel_local_satoshis: 150,
            channel_limbo_satoshis: 20,
            ..crate::solvency::LndBalances::default()
        };
        let partial_eval = base_report.evaluate(partially_covered).unwrap();
        assert!(!partial_eval.is_solvent());
        assert_eq!(
            partial_eval.status(),
            crate::solvency::SolvencyStatus::Insolvent {
                deficit_satoshis: 50,
                uncovered_deficit_satoshis: 30,
            },
        );
        assert_eq!(partial_eval.total_reserves_satoshis(), 150);
        assert_eq!(partial_eval.deficit_satoshis(), 50);
        assert_eq!(partial_eval.uncovered_deficit_satoshis(), 30);

        let short = crate::solvency::LndBalances {
            channel_local_satoshis: 150,
            ..crate::solvency::LndBalances::default()
        };
        let insolvent = base_report.evaluate(short).unwrap();
        assert!(!insolvent.is_solvent());
        assert_eq!(
            insolvent.status(),
            crate::solvency::SolvencyStatus::Insolvent {
                deficit_satoshis: 50,
                uncovered_deficit_satoshis: 50,
            },
        );
        assert_eq!(insolvent.total_reserves_satoshis(), 150);
        assert_eq!(insolvent.deficit_satoshis(), 50);
        assert_eq!(insolvent.uncovered_deficit_satoshis(), 50);

        let keyset_id = database::queries::keysets::KeysetIdV2::try_from(
            cashu::KeysetId::from_hex(
                "010000000000000000000000000000000000000000000000000000000000000000",
            )
            .unwrap(),
        )
        .unwrap();
        let anomalous_report = crate::solvency::SolvencyReport {
            ledger_anomalies: vec![crate::solvency::KeysetLedgerAnomaly {
                keyset_id,
                unit: database::queries::keysets::MintUnit::Sat,
                issued_satoshis: 10,
                spent_satoshis: 15,
                excess_spent_satoshis: 5,
            }],
            ..base_report
        };
        let anomalous = anomalous_report.evaluate(balances).unwrap();
        assert!(!anomalous.is_solvent());
        assert_eq!(
            anomalous.status(),
            crate::solvency::SolvencyStatus::Insolvent {
                deficit_satoshis: 0,
                uncovered_deficit_satoshis: 0,
            },
        );
        assert_eq!(anomalous.deficit_satoshis(), 0);
        assert_eq!(anomalous.uncovered_deficit_satoshis(), 0);
        let anomalous_limbo = anomalous_report.evaluate(limbo_covered).unwrap();
        assert!(!anomalous_limbo.is_solvent());
        assert_eq!(
            anomalous_limbo.status(),
            crate::solvency::SolvencyStatus::Insolvent {
                deficit_satoshis: 50,
                uncovered_deficit_satoshis: 0,
            },
        );
        assert_eq!(anomalous_limbo.deficit_satoshis(), 50);
        assert_eq!(anomalous_limbo.uncovered_deficit_satoshis(), 0);
    }

    struct ForbiddenBalance;

    impl crate::solvency::ReserveBalance for ForbiddenBalance {
        fn reserve_balances(&self) -> crate::solvency::ReserveBalanceFuture<'_> {
            panic!("an unauthorized request reached LND")
        }
    }

    struct StubBalance(Result<crate::solvency::LndBalances, crate::solvency::ReserveBalanceError>);

    impl crate::solvency::ReserveBalance for StubBalance {
        fn reserve_balances(&self) -> crate::solvency::ReserveBalanceFuture<'_> {
            let result = self.0.clone();
            Box::pin(async move { result })
        }
    }

    #[tokio::test]
    async fn get_solvency_checks_session_permission_and_handles_reserve_balance_availability() {
        let setup = setup_with_outstanding_ecash().await;
        let balances = crate::solvency::LndBalances {
            channel_local_satoshis: 1_000,
            ..crate::solvency::LndBalances::default()
        };
        let available = StubBalance(Ok(balances));
        let unavailable = StubBalance(Err(crate::solvency::ReserveBalanceError::Unavailable(
            "lnd down".to_owned(),
        )));

        let unknown_token = crate::admin_sessions::Token::generate().unwrap();
        let no_session =
            crate::solvency::get_solvency(&setup.database, &ForbiddenBalance, &unknown_token)
                .await
                .unwrap();
        assert_eq!(no_session, crate::solvency::GetSolvencyOutcome::NoSession);

        let initial_signed = setup.signed_in(setup.password.expose()).await;
        let must_change = crate::solvency::get_solvency(
            &setup.database,
            &ForbiddenBalance,
            &initial_signed.token,
        )
        .await
        .unwrap();
        assert_eq!(must_change, crate::solvency::GetSolvencyOutcome::MustChangePassword);

        let first = crate::admin_permissions::tests::first(&setup).await;
        let other = crate::admin_permissions::tests::other(&setup, "solv-other@example.com").await;

        let forbidden =
            crate::solvency::get_solvency(&setup.database, &ForbiddenBalance, &other.token)
                .await
                .unwrap();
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
            admin_report.reserves,
            crate::solvency::ReserveBalanceStatus::Available(
                admin_report.report.evaluate(balances).unwrap()
            )
        );

        let channel_only =
            StubBalance(Err(crate::solvency::ReserveBalanceError::WalletUnavailable {
                channel_local_satoshis: 123,
                message: "wallet denied".to_owned(),
            }));
        let partial = crate::solvency::get_solvency(&setup.database, &channel_only, &other.token)
            .await
            .unwrap();
        let crate::solvency::GetSolvencyOutcome::Reported(partial) = partial else {
            panic!("expected reported channel");
        };
        assert_eq!(partial.reserves, crate::solvency::ReserveBalanceStatus::ChannelOnly(123));

        let degraded = crate::solvency::get_solvency(&setup.database, &unavailable, &other.token)
            .await
            .unwrap();
        let crate::solvency::GetSolvencyOutcome::Reported(degraded_report) = degraded else {
            panic!("expected Reported on unavailable balance, got {degraded:?}");
        };
        assert_eq!(degraded_report.report.total_outstanding_satoshis, 16);
        assert_eq!(degraded_report.reserves, crate::solvency::ReserveBalanceStatus::Unavailable);
    }
}
