//! The crons that the process runs, each declared by the feature that it belongs to, beside the
//! scheduler's own, which `cron::Schedule` adds. A cron is an entry here, and nothing else: no
//! macro, and no registry that a feature adds itself to.

use crate::{cron::Cron, features::samples};

/// Each cron, under a key of its own, which the boot holds them to.
pub static CRONS: &[Cron] = &[samples::PURGE_ARCHIVED];
