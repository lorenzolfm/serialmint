const PAST: serialmint::outbox::Concurrency =
    serialmint::outbox::Concurrency::concurrent(serialmint::outbox::SLOTS_MAX + 1);
