use scaffold::outbox::{self, Outgoing};

async fn send(
    connection: &mut database::WriteConnection<'_>,
    outgoing: &Outgoing,
) -> Result<(), database::Error> {
    outbox::send(connection, outgoing).await.map(drop)
}
