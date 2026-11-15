pub static CRONS: &[crate::cron::Cron] =
    &[crate::features::samples::PURGE_ARCHIVED, crate::features::admin_totp::EXPIRE_ENROLMENTS];
