#[derive(serde::Serialize, serde::Deserialize)]
struct Noted;

impl cashu_mint::outbox::Message for Noted {
    const ADDRESS: cashu_mint::outbox::Address = cashu_mint::outbox::Address::new("noted");
    const KIND: cashu_mint::outbox::Kind = cashu_mint::outbox::Kind::Lasting;
    const CONCURRENCY: cashu_mint::outbox::Concurrency =
        cashu_mint::outbox::Concurrency::concurrent(cashu_mint::outbox::SLOTS_MAX);
}

impl cashu_mint::outbox::Outside for Noted {
    const TRANSACTIONS: database::Budget = database::Budget::of(0);

    fn handle(
        _: cashu_mint::outbox::Context,
        _: cashu_mint::outbox::MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), cashu_mint::outbox::Error>> {
        std::future::ready(Ok(()))
    }
}

const _: cashu_mint::outbox::Handler = cashu_mint::outbox::Handler::outside::<Noted>();
