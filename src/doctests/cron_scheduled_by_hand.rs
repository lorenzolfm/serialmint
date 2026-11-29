drop(cashu_mint::cron::Scheduled::<cashu_mint::cron::Schedule> {
    key: database::queries::cron_runs::Key::new("a-removed-cron"),
    _schedule: std::marker::PhantomData,
});
