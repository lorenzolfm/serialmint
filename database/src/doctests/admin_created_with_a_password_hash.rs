async fn store(
    connection: &mut database::WriteConnection<'_>,
    email: &seal::Ciphertext<database::queries::admin_users::EmailClass>,
    email_blind_index: &database::queries::admin_users::EmailBlindIndex,
    password_hash: &password::Hash,
    host: &database::queries::admin_users::Host,
) {
    let created = database::queries::admin_users::create(
        connection,
        email,
        email_blind_index,
        password_hash,
        host,
    );
    drop(created.await);
}
