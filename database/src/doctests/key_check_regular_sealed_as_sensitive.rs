async fn store(
    connection: &mut database::WriteConnection<'_>,
    sensitive: &seal::Ciphertext<seal::Sensitive>,
    regular: &seal::Ciphertext<seal::Sensitive>,
    totp: &seal::Ciphertext<seal::Totp>,
    admin_log: &seal::Ciphertext<seal::AdminLog>,
    blind_index: &blind_index::KeyCheckBlindIndex,
) {
    let _ = database::queries::key_checks::create(
        connection,
        sensitive,
        regular,
        totp,
        admin_log,
        blind_index,
    )
    .await;
}
