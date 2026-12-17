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
    Ok(SolvencyReport { keysets, total_outstanding_satoshis, ledger_anomalies })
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
}
