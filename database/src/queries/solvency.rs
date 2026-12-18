use crate::Run as _;
use diesel::expression::SelectableHelper as _;

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn paid_unminted_satoshis() -> diesel::sql_types::BigInt;
    fn pending_melt_amount_satoshis() -> diesel::sql_types::BigInt;
    fn pending_melt_fee_reserve_satoshis() -> diesel::sql_types::BigInt;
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

pub async fn snapshot(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<Snapshot, crate::Error> {
    let balances = crate::queries::blind_signatures::outstanding_by_keyset(connection).await?;
    let quotes =
        diesel::select(QuoteTotals::as_select()).load_one::<QuoteTotals>(connection).await?;
    let invalid_total = || {
        crate::Error::Query(diesel::result::Error::DeserializationError(
            "solvency total outside the range of unsigned satoshis".into(),
        ))
    };
    let satoshis = |total: i64| u64::try_from(total).map_err(|_| invalid_total());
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
