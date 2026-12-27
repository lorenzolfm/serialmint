pub const SERVICE_NAME: &str = "serialmint";

pub mod activity;
pub mod admin_logs;
pub mod admin_outbox;
pub mod admin_passkey_sign_in;
pub mod admin_passkeys;
pub mod admin_permissions;
pub mod admin_sessions;
pub mod admin_step_up;
pub mod admin_totp;
pub mod admins;
mod bearer_token;
pub mod cron;
pub mod crons;
pub mod forwarded;
pub mod info;
pub mod keysets;
pub mod mcp_calls;
pub mod mcp_tokens;
pub mod mcp_tools;
pub mod melt;
pub mod mint;
pub mod operational_controls;
pub mod outbox;
pub mod ping;
mod quote_limits;
pub mod solvency;
pub mod swap;
pub mod watch;

#[cfg(doctest)]
mod doctests;
