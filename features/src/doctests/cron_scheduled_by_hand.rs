drop(features::cron::Scheduled::<()> {
    key: database::queries::cron_runs::Key::new("a-removed-cron"),
    default_enabled: false,
    _schedule: std::marker::PhantomData,
});
