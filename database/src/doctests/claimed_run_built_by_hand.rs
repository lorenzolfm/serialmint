use database::queries::cron_runs::{Claimed, Key};

let _ = Claimed { key: Key::new("a-cron"), slot: time::OffsetDateTime::UNIX_EPOCH };
