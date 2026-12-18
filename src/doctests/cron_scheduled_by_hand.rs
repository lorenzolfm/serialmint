drop(serialmint::cron::Scheduled::<serialmint::cron::Schedule> {
    key: database::queries::cron_runs::Key::new("a-removed-cron"),
    default_enabled: false,
    _schedule: std::marker::PhantomData,
});
