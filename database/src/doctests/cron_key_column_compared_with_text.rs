use database::{prelude::*, schema::cron_runs};

let _ = cron_runs::key.eq("prune-runs");
