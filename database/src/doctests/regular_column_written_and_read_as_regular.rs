use database::{
    ReadConnection, WriteConnection, prelude::*, schema::samples, types::SealedBytea,
};

async fn write(connection: &mut WriteConnection<'_>, sealed: SealedBytea<seal::Regular>) {
    let set = samples::note.eq(sealed);
    let _ = diesel::update(samples::table).set(set).execute_one(connection).await;
}

async fn read(connection: &mut ReadConnection<'_>) {
    let note = samples::table.select(samples::note);
    let _ = note.load_one::<Option<SealedBytea<seal::Regular>>>(connection).await;
}
