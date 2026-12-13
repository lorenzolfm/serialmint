#[derive(serde::Serialize, serde::Deserialize)]
struct Noted;

impl serialmint::outbox::Message for Noted {
    const ADDRESS: serialmint::outbox::Address = serialmint::outbox::Address::new("noted");
    const KIND: serialmint::outbox::Kind = serialmint::outbox::Kind::Lasting;
    const CONCURRENCY: serialmint::outbox::Concurrency =
        serialmint::outbox::Concurrency::concurrent(serialmint::outbox::SLOTS_MAX);
}

impl serialmint::outbox::Outside for Noted {
    const TRANSACTIONS: database::Budget = database::Budget::of(0);

    fn handle(
        _: serialmint::outbox::Context,
        _: serialmint::outbox::MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), serialmint::outbox::Error>> {
        std::future::ready(Ok(()))
    }
}

const _: serialmint::outbox::Handler = serialmint::outbox::Handler::outside::<Noted>();
