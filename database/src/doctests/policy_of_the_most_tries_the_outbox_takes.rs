const RETRY: database::queries::outbox::Policy = database::queries::outbox::Policy::of(
    100,
    std::time::Duration::from_secs(1),
    std::time::Duration::from_mins(10),
);
assert_eq!(RETRY.tries_max(), 100);
