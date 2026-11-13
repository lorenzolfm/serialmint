async fn store(
    connection: &mut database::WriteConnection<'_>,
    sample: &database::queries::samples::NewSample,
    secret: &seal::Ciphertext<seal::Sensitive>,
    note: Option<&seal::Ciphertext<seal::Sensitive>>,
    secret_blind_index: &blind_index::SampleSecretLowerBlindIndex,
) {
    let _ =
        database::queries::samples::create(connection, sample, secret, note, secret_blind_index)
            .await;
}
