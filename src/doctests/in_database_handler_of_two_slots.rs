#[derive(serde::Serialize, serde::Deserialize)]
struct Sample;

impl serialmint::outbox::Message for Sample {
    const ADDRESS: serialmint::outbox::Address = serialmint::outbox::Address::new("sample");
    const KIND: serialmint::outbox::Kind = serialmint::outbox::Kind::Lasting;
    const CONCURRENCY: serialmint::outbox::Concurrency =
        serialmint::outbox::Concurrency::concurrent(2);
}

impl serialmint::outbox::InDatabase for Sample {
    fn handle(
        _: &mut database::WriteConnection<'_>,
        _: serialmint::outbox::MessageId,
        _: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> {
        std::future::ready(Ok(()))
    }
}

const _: serialmint::outbox::Handler = serialmint::outbox::Handler::in_database::<Sample>();
