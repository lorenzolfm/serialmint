pub use self::cashu_types::BatchTooLargeError;
pub use self::cashu_types::BoundedBatch;
pub use self::cashu_types::DENOMINATION_MAX;
pub use self::cashu_types::Denomination;
pub use self::cashu_types::DenominationError;
pub use self::cashu_types::NonEmptyBatch;
pub use self::cashu_types::NonEmptyBatchError;
pub use self::cashu_types::RequestDigest;

pub mod activity;
pub mod admin_logs;
pub mod admin_passkey_challenges;
pub mod admin_sessions;
pub mod admin_user_auth_attempts;
pub mod admin_user_passkeys;
pub mod admin_user_passwords;
pub mod admin_user_permissions;
pub mod admin_user_totps;
pub mod admin_users;
pub mod blind_signatures;
mod cashu_types;
pub mod cron_runs;
pub mod crons;
pub mod key_checks;
pub mod keysets;
pub mod lightning_cursor;
mod log_pagination;
pub mod mcp_calls;
pub mod mcp_tokens;
pub mod melt_quotes;
pub mod mint_quotes;
pub mod operational_controls;
pub mod outbox;
pub mod proofs;
pub mod quotes;
pub mod solvency;
pub mod unmatched_settled_invoices;

pub(crate) const fn is_words(text: &str, size_max: usize) -> bool {
    database_runtime::is_words(text, size_max)
}

fn cut(text: &str, size_max: usize) -> String {
    const NO_MESSAGE: &str = "an error with no message";
    assert!(size_max >= NO_MESSAGE.len(), "{size_max}: no room for what an empty error says");
    let text = text.replace('\0', "\u{FFFD}");
    let cut = text.len().min(size_max);
    let mut end = cut;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    assert!(cut - end < 4);
    let text = if end == 0 { NO_MESSAGE } else { &text[..end] };
    assert!(text.len() <= size_max);
    assert!(!text.contains('\0'));
    text.to_owned()
}
