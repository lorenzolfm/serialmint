use crate::Run as _;
use diesel::expression_methods::BoolExpressionMethods as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenQuotes {
    pub mint_unpaid: u64,
    pub mint_paid: u64,
    pub melt_unpaid: u64,
    pub melt_pending: u64,
}

const _: () = assert!(
    crate::queries::keysets::MintUnit::ALL.len() == 1,
    "the count of paid mint quotes names the one unit that its index holds"
);

pub async fn count_open(
    connection: &mut crate::ReadConnection<'_>,
) -> Result<OpenQuotes, crate::Error> {
    let mint_unpaid: i64 = crate::schema::mint_quotes::table
        .filter(crate::schema::mint_quotes::paid_at.is_null())
        .count()
        .load_one(connection)
        .await?;
    let unissued =
        crate::schema::mint_quotes::amount_paid.gt(crate::schema::mint_quotes::amount_issued);
    let mint_paid: i64 = crate::schema::mint_quotes::table
        .filter(
            crate::schema::mint_quotes::unit
                .eq(crate::queries::keysets::MintUnit::Sat)
                .and(unissued),
        )
        .count()
        .load_one(connection)
        .await?;
    let melt_unpaid: i64 = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::pending_at.is_null())
        .count()
        .load_one(connection)
        .await?;
    let melt_pending: i64 = crate::schema::melt_quotes::table
        .filter(crate::schema::melt_quotes::pending_at.is_not_null())
        .filter(crate::schema::melt_quotes::paid_at.is_null())
        .count()
        .load_one(connection)
        .await?;
    let counted = |count: i64| u64::try_from(count).unwrap_or_else(|_| unreachable!("{count}"));
    Ok(OpenQuotes {
        mint_unpaid: counted(mint_unpaid),
        mint_paid: counted(mint_paid),
        melt_unpaid: counted(melt_unpaid),
        melt_pending: counted(melt_pending),
    })
}
