use crate::{cron::Cron, features::samples};

pub static CRONS: &[Cron] = &[samples::PURGE_ARCHIVED];
