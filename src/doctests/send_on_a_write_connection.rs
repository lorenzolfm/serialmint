async fn send(
    connection: &mut database::WriteConnection<'_>,
    outgoing: &scaffold::outbox::Outgoing,
) -> Result<(), database::Error> {
    scaffold::outbox::send(connection, outgoing).await.map(drop)
}
