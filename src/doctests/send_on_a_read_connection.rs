async fn send(
    connection: &mut database::ReadConnection<'_>,
    outgoing: &scaffold::outbox::Outgoing,
) -> Result<(), database::Error> {
    scaffold::outbox::send(connection, outgoing).await.map(drop)
}
