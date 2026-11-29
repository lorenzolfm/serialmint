const PAST: cashu_mint::outbox::Concurrency =
    cashu_mint::outbox::Concurrency::concurrent(cashu_mint::outbox::SLOTS_MAX + 1);
