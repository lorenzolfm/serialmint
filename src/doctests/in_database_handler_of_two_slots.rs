#[derive(serde::Serialize, serde::Deserialize)]
struct Noted;

impl cashu_mint::outbox::Message for Noted {
    const ADDRESS: cashu_mint::outbox::Address = cashu_mint::outbox::Address::new("noted");
    const KIND: cashu_mint::outbox::Kind = cashu_mint::outbox::Kind::Lasting;
    const CONCURRENCY: cashu_mint::outbox::Concurrency =
        cashu_mint::outbox::Concurrency::concurrent(2);
}

impl cashu_mint::outbox::InDatabase for Noted {
    fn handle(
        _: &mut database::WriteConnection<'_>,
        _: cashu_mint::outbox::MessageId,
        _: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> {
        std::future::ready(Ok(()))
    }
}

const _: cashu_mint::outbox::Handler = cashu_mint::outbox::Handler::in_database::<Noted>();
