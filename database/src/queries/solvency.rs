use crate::Run as _;
use diesel::expression::SelectableHelper as _;

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn outstanding_satoshis() -> diesel::sql_types::BigInt;
    fn paid_unminted_satoshis() -> diesel::sql_types::BigInt;
    fn pending_melt_amount_satoshis() -> diesel::sql_types::BigInt;
    fn pending_melt_fee_reserve_satoshis() -> diesel::sql_types::BigInt;
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct LiabilitiesTotals {
    #[diesel(select_expression = outstanding_satoshis())]
    outstanding: i64,
    #[diesel(select_expression = paid_unminted_satoshis())]
    paid_unminted: i64,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct QuoteTotals {
    #[diesel(select_expression = paid_unminted_satoshis())]
    paid_unminted: i64,
    #[diesel(select_expression = pending_melt_amount_satoshis())]
    pending_amount: i64,
    #[diesel(select_expression = pending_melt_fee_reserve_satoshis())]
    pending_fee: i64,
}

#[non_exhaustive]
pub struct Snapshot {
    pub balances: Vec<crate::queries::blind_signatures::KeysetBalance>,
    pub outstanding_satoshis: u64,
    pub paid_unminted_satoshis: u64,
    pub pending_melt_amount_satoshis: u64,
    pub pending_melt_fee_reserve_satoshis: u64,
    pub liabilities_satoshis: u64,
}

fn invalid_total() -> crate::Error {
    crate::Error::Query(diesel::result::Error::DeserializationError(
        "solvency total outside the range of unsigned satoshis".into(),
    ))
}

fn satoshis(total: i64) -> Result<u64, crate::Error> {
    u64::try_from(total).map_err(|_| invalid_total())
}

fn sum_liabilities(outstanding: i64, paid_unminted: i64) -> Result<u64, crate::Error> {
    let outstanding = satoshis(outstanding)?;
    let paid_unminted = satoshis(paid_unminted)?;
    outstanding.checked_add(paid_unminted).ok_or_else(invalid_total)
}

pub async fn liabilities_satoshis(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<u64, crate::Error> {
    let totals = diesel::select(LiabilitiesTotals::as_select())
        .load_one::<LiabilitiesTotals>(connection)
        .await?;
    sum_liabilities(totals.outstanding, totals.paid_unminted)
}

pub async fn snapshot(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Snapshot, crate::Error> {
    let balances = crate::queries::blind_signatures::outstanding_by_keyset(connection).await?;
    let quotes =
        diesel::select(QuoteTotals::as_select()).load_one::<QuoteTotals>(connection).await?;
    let mut outstanding_satoshis = 0_u64;
    assert!(balances.len() <= crate::queries::keysets::KEYSET_COUNT_MAX_USIZE);
    for balance in &balances {
        let crate::queries::keysets::MintUnit::Sat = balance.unit();
        match balance.outstanding() {
            crate::queries::blind_signatures::OutstandingBalance::Solvent(amount) => {
                outstanding_satoshis =
                    outstanding_satoshis.checked_add(amount).ok_or_else(invalid_total)?;
            },
            crate::queries::blind_signatures::OutstandingBalance::SpentExceedsIssued { .. } => {},
        }
    }
    let paid_unminted_satoshis = satoshis(quotes.paid_unminted)?;
    let liabilities_satoshis =
        outstanding_satoshis.checked_add(paid_unminted_satoshis).ok_or_else(invalid_total)?;
    Ok(Snapshot {
        balances,
        outstanding_satoshis,
        paid_unminted_satoshis,
        pending_melt_amount_satoshis: satoshis(quotes.pending_amount)?,
        pending_melt_fee_reserve_satoshis: satoshis(quotes.pending_fee)?,
        liabilities_satoshis,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn sum_liabilities_adds_non_negative_totals_and_rejects_negative_values() {
        assert_eq!(super::sum_liabilities(0, 0).unwrap(), 0);
        assert_eq!(super::sum_liabilities(120, 45).unwrap(), 165);
        assert_eq!(super::sum_liabilities(i64::MAX, i64::MAX).unwrap(), u64::MAX - 1);
        assert!(matches!(
            super::sum_liabilities(-1, 10),
            Err(crate::Error::Query(diesel::result::Error::DeserializationError(_)))
        ));
        assert!(matches!(
            super::sum_liabilities(10, -1),
            Err(crate::Error::Query(diesel::result::Error::DeserializationError(_)))
        ));
    }
}
