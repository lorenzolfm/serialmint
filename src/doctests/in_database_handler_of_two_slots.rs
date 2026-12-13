#[derive(serde::Serialize, serde::Deserialize)]
struct Noted;

impl serialmint::outbox::Message for Noted {
    const ADDRESS: serialmint::outbox::Address = serialmint::outbox::Address::new("noted");
    const KIND: serialmint::outbox::Kind = serialmint::outbox::Kind::Lasting;
    const CONCURRENCY: serialmint::outbox::Concurrency =
        serialmint::outbox::Concurrency::concurrent(2);
}

impl serialmint::outbox::InDatabase for Noted {
    fn handle(
        _: &mut database::WriteConnection<'_>,
        _: serialmint::outbox::MessageId,
        _: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> {
        std::future::ready(Ok(()))
    }
}

const _: serialmint::outbox::Handler = serialmint::outbox::Handler::in_database::<Noted>();
