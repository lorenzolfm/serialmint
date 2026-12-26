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

fn sum_liabilities(outstanding: u64, paid_unminted: u64) -> Result<u64, crate::Error> {
    outstanding.checked_add(paid_unminted).ok_or_else(invalid_total)
}

pub async fn liabilities_satoshis(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<u64, crate::Error> {
    let totals = diesel::select(LiabilitiesTotals::as_select())
        .load_one::<LiabilitiesTotals>(connection)
        .await?;
    sum_liabilities(satoshis(totals.outstanding)?, satoshis(totals.paid_unminted)?)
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
    let liabilities_satoshis = sum_liabilities(outstanding_satoshis, paid_unminted_satoshis)?;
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
    fn satoshis_takes_zero_and_above_and_refuses_a_negative_total() {
        assert_eq!(super::satoshis(0).unwrap(), 0);
        assert_eq!(super::satoshis(i64::MAX).unwrap(), i64::MAX.cast_unsigned());
        for negative in [-1, i64::MIN] {
            assert!(matches!(
                super::satoshis(negative),
                Err(crate::Error::Query(diesel::result::Error::DeserializationError(_)))
            ));
        }
    }

    #[test]
    fn sum_liabilities_adds_up_to_the_largest_total_and_refuses_an_overflow() {
        assert_eq!(super::sum_liabilities(0, 0).unwrap(), 0);
        assert_eq!(super::sum_liabilities(120, 45).unwrap(), 165);
        assert_eq!(super::sum_liabilities(u64::MAX - 1, 1).unwrap(), u64::MAX);
        assert!(matches!(
            super::sum_liabilities(u64::MAX, 1),
            Err(crate::Error::Query(diesel::result::Error::DeserializationError(_)))
        ));
    }
}
