use database::Run as _;
use diesel::expression_methods::ExpressionMethods as _;

async fn regular(
    connection: &mut database::WriteConnection<'_>,
    sealed: database::types::SealedBytea<seal::Sensitive>,
) {
    let set = database::schema::key_checks::regular.eq(sealed);
    let _ =
        diesel::update(database::schema::key_checks::table).set(set).execute_one(connection).await;
}
