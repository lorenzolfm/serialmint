use database::{WriteConnection, prelude::*, schema::samples, types::SealedBytea};

async fn note(connection: &mut WriteConnection<'_>, sealed: SealedBytea<seal::Sensitive>) {
    let set = samples::note.eq(sealed);
    let _ = diesel::update(samples::table).set(set).execute_one(connection).await;
}
