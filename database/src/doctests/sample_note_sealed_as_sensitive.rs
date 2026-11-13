use database::{WriteConnection, queries::samples::{self, NewSample}};

async fn store(
    connection: &mut WriteConnection<'_>,
    sample: &NewSample,
    secret: &seal::Ciphertext<seal::Sensitive>,
    note: Option<&seal::Ciphertext<seal::Sensitive>>,
    secret_blind_index: &blind_index::SampleSecretLowerBlindIndex,
) {
    let _ = samples::create(connection, sample, secret, note, secret_blind_index).await;
}
