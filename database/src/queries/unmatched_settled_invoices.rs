use crate::Run as _;
use diesel::expression_methods::ExpressionMethods as _;

pub const BATCH_MAX_USIZE: usize = 100;

const _: () = assert!(BATCH_MAX_USIZE == 100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewUnmatchedSettledInvoice {
    pub payment_hash: crate::queries::mint_quotes::PaymentHash,
    pub amount_paid: crate::types::PositiveBigint,
    pub settle_index: crate::types::PositiveBigint,
}

pub async fn record_many(
    connection: &mut crate::WriteConnection<'_>,
    invoices: &crate::queries::NonEmptyBatch<NewUnmatchedSettledInvoice, BATCH_MAX_USIZE>,
) -> Result<usize, crate::Error> {
    let expected = invoices.len();
    assert!(expected >= 1);
    assert!(expected <= BATCH_MAX_USIZE);
    let mut ordered: Vec<&NewUnmatchedSettledInvoice> = invoices.iter().collect();
    ordered.sort_unstable_by_key(|invoice| invoice.payment_hash.as_bytes());
    assert!(
        ordered
            .windows(2)
            .all(|pair| pair[0].payment_hash.as_bytes() < pair[1].payment_hash.as_bytes()),
        "duplicate payment_hash in unmatched_settled_invoices::record_many"
    );
    let now = connection.now();
    let rows: Vec<_> = ordered
        .into_iter()
        .map(|invoice| {
            (
                crate::schema::unmatched_settled_invoices::payment_hash.eq(invoice.payment_hash),
                crate::schema::unmatched_settled_invoices::amount_paid.eq(invoice.amount_paid),
                crate::schema::unmatched_settled_invoices::settle_index.eq(invoice.settle_index),
                crate::schema::unmatched_settled_invoices::recorded_at.eq(now),
            )
        })
        .collect();
    assert_eq!(rows.len(), expected);
    let recorded = diesel::insert_into(crate::schema::unmatched_settled_invoices::table)
        .values(rows)
        .on_conflict(crate::schema::unmatched_settled_invoices::payment_hash)
        .do_nothing()
        .execute_at_most(connection, expected)
        .await?;
    assert!(recorded <= expected);
    Ok(recorded)
}
