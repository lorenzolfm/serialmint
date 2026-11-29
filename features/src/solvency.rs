#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeysetSolvency {
    pub keyset_id: cashu::KeysetId,
    pub unit: database::queries::keysets::MintUnit,
    pub issued_satoshis: u64,
    pub spent_satoshis: u64,
    pub outstanding_satoshis: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeysetLedgerAnomaly {
    pub keyset_id: cashu::KeysetId,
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
    let balances = database
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await?;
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
