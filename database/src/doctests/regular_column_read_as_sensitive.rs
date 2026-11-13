use database::{ReadConnection, prelude::*, schema::samples, types::SealedBytea};

async fn note(connection: &mut ReadConnection<'_>) {
    let note = samples::table.select(samples::note);
    let _ = note.load_one::<Option<SealedBytea<seal::Sensitive>>>(connection).await;
}
