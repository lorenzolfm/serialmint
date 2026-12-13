use database::Run as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

async fn write(
    connection: &mut database::WriteConnection<'_>,
    sealed: database::types::SealedBytea<seal::Regular>,
) {
    let set = database::schema::key_checks::regular.eq(sealed);
    let _ =
        diesel::update(database::schema::key_checks::table).set(set).execute_one(connection).await;
}

async fn read(connection: &mut database::ReadConnection<'_>) {
    let regular = database::schema::key_checks::table.select(database::schema::key_checks::regular);
    let _ = regular.load_one::<database::types::SealedBytea<seal::Regular>>(connection).await;
}
