pub const COUNT_INTERVAL: std::time::Duration = std::time::Duration::from_mins(1);

const _: () = assert!(COUNT_INTERVAL.as_nanos() >= telemetry::METRICS_INTERVAL.as_nanos());

pub async fn gauge(
    database: database_runtime::Database,
    draining: stop::Draining,
    stop: stop::Stop,
) {
    let gauge = opentelemetry::global::meter(env!("CARGO_PKG_NAME"))
        .u64_gauge("serialmint.quotes")
        .with_unit("{quote}")
        .with_description(
            "The quotes that have yet to finish, by kind and state, from the leader alone",
        )
        .build();
    let mut shown = None;
    loop {
        let count = database::within(
            database::Budget::of(1),
            database
                .read(async |connection| database::queries::quotes::count_open(connection).await),
        );
        let counted = tokio::select! {
            () = stop.closed() => break,
            counted = count => counted,
        };
        match counted {
            Ok(open) => {
                let points = points(open);
                for (kind, state, count) in points {
                    record(&gauge, kind, state, count);
                }
                shown = Some(points);
            },
            Err(error) => tracing::warn!(%error, "the open quotes weren't counted"),
        }
        tokio::select! {
            () = stop.closed() => break,
            () = tokio::time::sleep(COUNT_INTERVAL) => {},
        }
    }
    if !draining.has_begun() {
        for (kind, state, _) in shown.into_iter().flatten() {
            record(&gauge, kind, state, 0);
        }
    }
}

fn record(
    gauge: &opentelemetry::metrics::Gauge<u64>,
    kind: &'static str,
    state: &'static str,
    count: u64,
) {
    let attributes = [
        opentelemetry::KeyValue::new("quote.kind", kind),
        opentelemetry::KeyValue::new("quote.state", state),
    ];
    gauge.record(count, &attributes);
}

const fn points(
    open: database::queries::quotes::OpenQuotes,
) -> [(&'static str, &'static str, u64); 4] {
    [
        ("mint", "unpaid", open.mint_unpaid),
        ("mint", "paid", open.mint_paid),
        ("melt", "unpaid", open.melt_unpaid),
        ("melt", "pending", open.melt_pending),
    ]
}
