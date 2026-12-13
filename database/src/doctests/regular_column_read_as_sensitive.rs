use database::Run as _;
use diesel::query_dsl::QueryDsl as _;

async fn regular(connection: &mut database::ReadConnection<'_>) {
    let regular = database::schema::key_checks::table.select(database::schema::key_checks::regular);
    let _ = regular.load_one::<database::types::SealedBytea<seal::Sensitive>>(connection).await;
}
