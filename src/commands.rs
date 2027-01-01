use std::io::BufRead as _;
use std::io::IsTerminal as _;
use std::io::Write as _;

const ROOT_HELP: &str = "\
serialmint - Bolt11 Cashu mint

Usage:
  serialmint
  serialmint [OPTIONS]
  serialmint doctor [--json]
  serialmint admin [GLOBAL OPTIONS] <SUBCOMMAND> [ARGS]

Commands:
  doctor                  Run read-only preflight checks without binding ports

Local Admin Commands:
  admin create [--solo]          Create an admin user (reads email from stdin)
  admin deactivate [--yes]       Deactivate an admin user (reads email from stdin)
  admin remove-passkeys [--yes]  Remove live passkeys for an admin (reads email from stdin)
  admin sync-permissions [--yes] Grant all missing permissions (reads email from stdin)

Remote Admin gRPC Commands:
  admin sign-in           Sign in and save a session token
  admin sign-out          End the active session and remove the token file
  admin change-password   Change the signed-in admin's password
  admin whoami            Show the signed-in admin's public ID, TOTP status and permissions
  admin list              List admins and their email addresses (requires ListAdmins)
  admin totp              Manage TOTP second-factor authentication
  admin permissions       List, grant, or revoke admin permissions
  admin mcp-tokens        List, create, or revoke the tokens agents read the mint with over MCP
  admin mcp-calls         List MCP tool calls and their decrypted arguments
  admin crons             List, enable, or disable scheduled crons
  admin keysets           List or rotate Cashu keysets
  admin logs              List admin audit logs
  admin melts             List pending melts or reconcile a stuck one
  admin messages          List, revive, or dismiss dead outbox messages
  admin solvency          Show liabilities, reserves and ledger anomalies (requires GetSolvency)
  admin activity          Show mints and melts per day and recent errors (requires GetActivity)
  admin controls          Get or update runtime mint/melt circuit breakers and MOTD

Global Admin Options (for remote gRPC commands):
  --endpoint <URI|HOST:PORT>  Admin gRPC endpoint (http://, https://, or host:port)
  --session-file <PATH>       Session token file path
  --ca-cert <PATH>            PEM CA bundle for https:// (defaults to system roots)

Use https:// for remote servers. Bare host:port and http:// send credentials in plaintext.
Use plaintext only on trusted loopback or through an encrypted tunnel.

Options:
  -h, --help                Print help
  -V, --version             Print version
";

const DOCTOR_HELP: &str = "\
Run read-only deployment preflight checks without binding ports or mutating state

Usage:
  serialmint doctor [--json]

Options:
  --json      Emit a structured JSON report
  -h, --help  Print help
";

const ADMIN_HELP: &str = "\
Manage serialmint admin users and operate the mint over admin gRPC

Usage:
  serialmint admin [GLOBAL OPTIONS] <SUBCOMMAND> [ARGS]
  serialmint admin <SUBCOMMAND> [ARGS] [GLOBAL OPTIONS]

Direct-Database Commands:
  create [--solo]           Create an admin user (DATABASE_URL, BLIND_INDEX_KEY, CIPHER_KEY_*)
  deactivate [--yes]        Deactivate an admin user (DATABASE_URL, BLIND_INDEX_KEY)
  remove-passkeys [--yes]   Remove live passkeys (DATABASE_URL, BLIND_INDEX_KEY)
  sync-permissions [--yes]  Grant missing permissions (DATABASE_URL, BLIND_INDEX_KEY)

Remote gRPC Commands:
  sign-in           Sign in with email and password and save a session token
  sign-out          End the active session and remove the saved token
  change-password   Change the signed-in admin's password
  whoami            Show the signed-in admin's public ID, TOTP status and live permissions
  list              List admins and their email addresses (requires ListAdmins)
  totp              Enrol, confirm, or remove TOTP second-factor authentication
  permissions       List, grant, or revoke admin permissions
  mcp-tokens        List, create, or revoke the tokens agents read the mint with over MCP
  mcp-calls         List MCP tool calls and their decrypted arguments
  crons             List, enable, or disable scheduled crons
  keysets           List or rotate Cashu keysets
  logs              List admin audit logs
  melts             List pending melts or reconcile a stuck one
  messages          List, revive, or dismiss dead outbox messages
  solvency          Show liabilities, reserves and ledger anomalies (requires GetSolvency)
  activity          Show 30 days of mints and melts and recent errors (requires GetActivity)
  controls          Get or update runtime mint/melt circuit breakers and MOTD

Global Options (anywhere after admin for remote gRPC commands):
  --endpoint <URI|HOST:PORT>  Admin gRPC endpoint
  --session-file <PATH>       Session token file path
  --ca-cert <PATH>            PEM CA bundle for https:// (defaults to system roots)

Use https:// through a trusted TLS proxy with gRPC support for remote servers.
Bare host:port and http:// send credentials in plaintext.
Use plaintext only on trusted loopback or through an encrypted tunnel.

Options:
  -h, --help                  Print help

Environment defaults (process environment only, unless noted):
  SERIALMINT_ADMIN_ENDPOINT   Fallback for --endpoint (before ADMIN_GRPC_SOCKET)
  SERIALMINT_ADMIN_CA_CERT    Fallback for --ca-cert (requires https://)
  SERIALMINT_ADMIN_SESSION    Fallback for --session-file, before:
                                $XDG_RUNTIME_DIR/serialmint-admin.token
                                $HOME/.config/serialmint/admin.token
";

const ADMIN_CREATE_HELP: &str = "\
Create an admin user and print its generated password once

Usage:
  serialmint admin create [--solo]

Reads the admin email from the first line of stdin. Prompts for it when
stdin and stderr are terminals.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY, CIPHER_KEY_SENSITIVE,
CIPHER_KEY_REGULAR, CIPHER_KEY_TOTP, CIPHER_KEY_ADMIN_LOG.

Options:
  --solo      Grant all admin permissions at creation (only when no active granter exists)
  -h, --help  Print help
";

const ADMIN_DEACTIVATE_HELP: &str = "\
Deactivate an admin user and end all active sessions

Deactivation permanently reserves the email address and cannot be undone.

Usage:
  serialmint admin deactivate [--yes]

Reads the admin email from the first line of stdin. Prompts for it, then for yes,
when stdin and stderr are terminals. Otherwise --yes is required.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY.

Options:
  --yes       Skip interactive confirmation
  -h, --help  Print help
";

const ADMIN_REMOVE_PASSKEYS_HELP: &str = "\
Remove all live passkeys for an admin user and end active sessions

Usage:
  serialmint admin remove-passkeys [--yes]

Reads the admin email from the first line of stdin. Prompts for it, then for yes,
when stdin and stderr are terminals. Otherwise --yes is required.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY.

Options:
  --yes       Skip interactive confirmation
  -h, --help  Print help
";

const ADMIN_SYNC_PERMISSIONS_HELP: &str = "\
Grant every missing admin permission to an active admin user

New grants never expire. This restores revoked and expired permissions.
Existing grants keep their expiry. Run only for an admin who should have full access.

Usage:
  serialmint admin sync-permissions [--yes]

Reads the admin email from the first line of stdin. Prompts for it, then for yes,
when stdin and stderr are terminals. Otherwise --yes is required.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY.

Options:
  --yes       Skip interactive confirmation
  -h, --help  Print help
";

macro_rules! remote_help {
    ($usage:literal) => {
        concat!(
            $usage,
            "
Global Options:
  --endpoint <URI|HOST:PORT>  Endpoint (env: SERIALMINT_ADMIN_ENDPOINT, then ADMIN_GRPC_SOCKET)
  --session-file <PATH>       Session token file path (env: SERIALMINT_ADMIN_SESSION)
  --ca-cert <PATH>            PEM CA bundle for https:// (env: SERIALMINT_ADMIN_CA_CERT)

Use https:// for remote servers. Bare host:port and http:// send credentials in plaintext.
Use plaintext only on trusted loopback or through an encrypted tunnel.
"
        )
    };
}

const ADMIN_SIGN_IN_HELP: &str = remote_help!(
    "\
Sign in to the admin gRPC service and save the session token

Usage:
  serialmint admin sign-in <email> [GLOBAL OPTIONS]

Prompts for password and optional TOTP or recovery code.

Options:
  -h, --help                Print help
"
);

const ADMIN_SIGN_OUT_HELP: &str = remote_help!(
    "\
End the active admin session and remove the local session token file

Usage:
  serialmint admin sign-out [GLOBAL OPTIONS]

Options:
  -h, --help                Print help
"
);

const ADMIN_CHANGE_PASSWORD_HELP: &str = remote_help!(
    "\
Change the password for the signed-in admin user

Usage:
  serialmint admin change-password [GLOBAL OPTIONS]

Prompts for current password, new password, confirmation, and optional second factor.

Options:
  -h, --help                Print help
"
);

const ADMIN_WHOAMI_HELP: &str = remote_help!(
    "\
Show the signed-in admin's public ID, TOTP status, live permissions and any required
password change

Usage:
  serialmint admin whoami [--json] [GLOBAL OPTIONS]

Options:
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_TOTP_HELP: &str = remote_help!(
    "\
Manage TOTP second-factor authentication for the signed-in admin

Usage:
  serialmint admin totp <enrol|confirm|remove> [GLOBAL OPTIONS]

Subcommands:
  enrol    Start TOTP enrolment and print the otpauth URI
  confirm  Confirm TOTP enrolment and print recovery codes
  remove   Remove TOTP from the signed-in admin (requires step-up proof)

Options:
  -h, --help                Print help
"
);

const ADMIN_PERMISSIONS_HELP: &str = remote_help!(
    "\
List, grant, or revoke admin gRPC permissions

Usage:
  serialmint admin permissions <list|grant|revoke|methods> [ARGS] [GLOBAL OPTIONS]

Subcommands:
  list     List permissions for an admin user
  grant    Grant a permission method to an admin user (requires step-up proof)
  revoke   Revoke a permission method from an admin user (requires step-up proof)
  methods  List all grantable permission method names (offline)

Options:
  -h, --help                Print help
"
);

const ADMIN_PERMISSIONS_LIST_HELP: &str = remote_help!(
    "\
List permissions for an admin user

Usage:
  serialmint admin permissions list <public_id> [--after <id>] \\
    [--status <all|live|past>] [--json] [GLOBAL OPTIONS]

Options:
  --after <id>              Pagination cursor from a previous response
  --status <all|live|past>  Filter grants by status (defaults to all)
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_PERMISSIONS_GRANT_HELP: &str = remote_help!(
    "\
Grant an admin gRPC permission to an admin user

Usage:
  serialmint admin permissions grant <public_id> <method> [OPTIONS] [GLOBAL OPTIONS]

Pass a short RPC name (ListKeysets) or full path (/serialmint.admin.v1.AdminService/ListKeysets).
An expiry must be in the future and at most 8760 hours after the grant.

Grantable methods (run `serialmint admin permissions methods` to list):
  GrantPermission, RevokePermission, ListPermissions, SetCronEnabled, ListCrons,
  RotateKeyset, ListPendingMelts, ReconcileStuckMelt, ListDeadMessages, ReviveMessage,
  DismissMessage, ListKeysets, ListAdminLogs, ListAdmins, GetSolvency, GetControls,
  SetControls, GetActivity, CreateMcpToken, ListMcpTokens, RevokeMcpToken, ListMcpCalls

Options:
  --expires-at <TIMESTAMP>  Expiry as RFC3339 UTC (YYYY-MM-DDTHH:MM:SSZ) or unix seconds
  --never                   Grant without expiry (default)
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_PERMISSIONS_REVOKE_HELP: &str = remote_help!(
    "\
Revoke an admin gRPC permission from an admin user

Usage:
  serialmint admin permissions revoke <public_id> <method> [--json] [GLOBAL OPTIONS]

Pass a short RPC name (ListKeysets) or full path (/serialmint.admin.v1.AdminService/ListKeysets).

Grantable methods (run `serialmint admin permissions methods` to list):
  GrantPermission, RevokePermission, ListPermissions, SetCronEnabled, ListCrons,
  RotateKeyset, ListPendingMelts, ReconcileStuckMelt, ListDeadMessages, ReviveMessage,
  DismissMessage, ListKeysets, ListAdminLogs, ListAdmins, GetSolvency, GetControls,
  SetControls, GetActivity, CreateMcpToken, ListMcpTokens, RevokeMcpToken, ListMcpCalls

Options:
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_PERMISSIONS_METHODS_HELP: &str = "\
List all grantable admin gRPC permission method names without connecting to a server

Usage:
  serialmint admin permissions methods

Options:
  -h, --help                Print help
";

const ADMIN_MCP_TOKENS_HELP: &str = remote_help!(
    "\
List, create, or revoke the tokens agents read the mint with over MCP

A token reads what the admin who made it may read, and changes nothing.

Usage:
  serialmint admin mcp-tokens <list|create|revoke> [ARGS] [GLOBAL OPTIONS]

Subcommands:
  list     List the tokens of every admin (requires ListMcpTokens)
  create   Create a token and print it once (requires CreateMcpToken and step-up proof)
  revoke   Revoke a token of any admin (requires RevokeMcpToken)

Options:
  -h, --help                Print help
"
);

const ADMIN_MCP_TOKENS_LIST_HELP: &str = remote_help!(
    "\
List the MCP tokens of every admin, and whether each is active, expired or revoked

Usage:
  serialmint admin mcp-tokens list [--after <public_id>] [--json] [GLOBAL OPTIONS]

Options:
  --after <public_id>       Pagination cursor from a previous response
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_MCP_TOKENS_CREATE_HELP: &str = remote_help!(
    "\
Create an MCP token and print it once

Usage:
  serialmint admin mcp-tokens create <name> --expires-at <TIMESTAMP> [--json] [GLOBAL OPTIONS]

The token reads what you may read, as long as you may, and nobody can see it again.
<name> is 1 to 64 letters, digits, spaces, '.', '_' or '-', starts with a letter or a digit,
and is no other token's that isn't revoked. The expiry must be in the future and at most
720 hours after the creation. Prompts for the password and any second factor.

Options:
  --expires-at <TIMESTAMP>  Expiry as RFC3339 UTC (YYYY-MM-DDTHH:MM:SSZ) or unix seconds
  --json                    Emit a structured JSON response, with the token
  -h, --help                Print help
"
);

const ADMIN_MCP_TOKENS_REVOKE_HELP: &str = remote_help!(
    "\
Revoke an MCP token of any admin

Usage:
  serialmint admin mcp-tokens revoke <public_id> [--yes] [--json] [GLOBAL OPTIONS]

Whatever uses the token is refused from its next request on. This can't be undone. Prompts
for yes when stdin and stderr are terminals. Otherwise --yes is required.

Options:
  --yes                     Skip interactive confirmation
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_MCP_CALLS_HELP: &str = remote_help!(
    "\
List MCP tool calls with their decrypted arguments and outcomes

Usage:
  serialmint admin mcp-calls list [--before <id> | --after <id>] [--order <asc|desc>] \\
    [--page-size <n>] [--token-id <public_id>] [--tool <name>] [--outcome <outcome>] \\
    [--since <ts>] [--until <ts>] [--json] [GLOBAL OPTIONS]

Subcommands:
  list  List MCP tool call audit entries (requires ListMcpCalls)

Options:
  -h, --help                  Print help
"
);

const ADMIN_MCP_CALLS_LIST_HELP: &str = remote_help!(
    "\
List MCP tool call audit entries with their decrypted arguments and outcomes

Usage:
  serialmint admin mcp-calls list [OPTIONS] [GLOBAL OPTIONS]

Options:
  --before <id>             Positive call ID cursor for descending pages
  --after <id>              Positive call ID cursor for ascending pages
  --order <asc|desc>        Sort order (defaults to desc, or asc with --after)
  --page-size <n>           Number of entries to return (1..=100)
  --token-id <public_id>    Filter by MCP token UUIDv7
  --tool <name>             Filter by MCP tool name (repeatable)
  --outcome <outcome>       Filter by outcome: answered, invalid_arguments, refused,
                            forbidden, or failed (repeatable)
  --since <ts>              Lower bound UTC timestamp or Unix seconds
  --until <ts>              Upper bound UTC timestamp or Unix seconds
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_CRONS_HELP: &str = remote_help!(
    "\
List, enable, or disable scheduled crons

Usage:
  serialmint admin crons list [--json] [GLOBAL OPTIONS]
  serialmint admin crons enable <key> [--json] [GLOBAL OPTIONS]
  serialmint admin crons disable <key> [--yes] [--json] [GLOBAL OPTIONS]

Subcommands:
  list           List scheduled crons and their enabled state
  enable <key>   Enable a scheduled cron by key
  disable <key>  Disable a scheduled cron by key (requires confirmation)

Keys:
  prune-cron-runs            Abandon overdue cron runs and prune old finished ones
  expire-totp-enrolments     End expired admin TOTP enrolments
  expire-passkey-challenges  Delete expired admin passkey challenges
  settle-mint-invoices       Reconcile settled LND mint invoices
  settle-pending-melts       Reconcile pending Lightning melt payments with LND
  expire-quotes              Delete expired unpaid mint and melt quotes
  prune-expired-outbox       Prune old expired outbox messages
  check-solvency             Check mint liabilities against LND reserves

Run `serialmint admin crons list` for the keys and state on the server.

Before it disables a cron, prompts for yes when stdin and stderr are terminals.
Otherwise --yes is required.

Options:
  --yes                     Skip interactive confirmation (disable only)
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_KEYSETS_HELP: &str = remote_help!(
    "\
List or rotate Cashu mint keysets

Usage:
  serialmint admin keysets <list|rotate> [ARGS] [GLOBAL OPTIONS]

Subcommands:
  list    List all keysets and their status
  rotate  Rotate the active keyset (requires confirmation and step-up proof)

Options:
  -h, --help                Print help
"
);

const ADMIN_KEYSETS_LIST_HELP: &str = remote_help!(
    "\
List all Cashu mint keysets

Usage:
  serialmint admin keysets list [--json] [GLOBAL OPTIONS]

Options:
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_KEYSETS_ROTATE_HELP: &str = remote_help!(
    "\
Rotate the active Cashu mint keyset

Usage:
  serialmint admin keysets rotate --input-fee <ppk> [OPTIONS] [GLOBAL OPTIONS]

Prompts for yes when stdin and stderr are terminals. Otherwise --yes is required.
Prompts for the password and any second factor even with --yes.

Options:
  --input-fee <ppk>                  Required input fee in parts per thousand (0..=100000)
  --unit <sat>                       Keyset unit (default: sat)
  --expected-active-keyset-id <id>   Active v2 ID (66 hex digits, skips ListKeysets)
  --yes                              Skip interactive confirmation
  --json                             Emit a structured JSON response
  -h, --help                         Print help
"
);

const ADMIN_LOGS_HELP: &str = remote_help!(
    "\
List admin audit logs with decoded request summaries or the body size in bytes

Usage:
  serialmint admin logs list [--before <id> | --after <id>] [--order <asc|desc>] \\
    [--page-size <n>] [--method <name>] [--admin <public_id>] [--code <status>] \\
    [--since <ts>] [--until <ts>] [--mutations-only] [--json] [GLOBAL OPTIONS]

Subcommands:
  list  List admin audit log entries

Options:
  -h, --help                  Print help
"
);

const ADMIN_LOGS_LIST_HELP: &str = remote_help!(
    "\
List admin audit log entries with decoded request summaries or the body size in bytes

Usage:
  serialmint admin logs list [OPTIONS] [GLOBAL OPTIONS]

Options:
  --before <id>             Positive log ID cursor for descending pages
  --after <id>              Positive log ID cursor for ascending pages
  --order <asc|desc>        Sort order (defaults to desc, or asc with --after)
  --page-size <n>           Number of entries to return (1..=100)
  --method <name>           Filter by RPC name or path (repeatable)
  --admin <public_id>       Filter by acting admin UUIDv7
  --code <status>           Filter by gRPC status name or 0..=16 (repeatable)
  --since <ts>              Lower bound UTC timestamp or Unix seconds
  --until <ts>              Upper bound UTC timestamp or Unix seconds
  --mutations-only          Only include state-mutating RPCs
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_MELTS_HELP: &str = remote_help!(
    "\
List pending Lightning melts or reconcile a stuck one

Usage:
  serialmint admin melts <list-pending|reconcile> [OPTIONS] [GLOBAL OPTIONS]

Subcommands:
  list-pending  List pending Lightning melt quotes
  reconcile     Settle or fail a verified stuck melt by ID (requires step-up proof)

Options:
  -h, --help                Print help
"
);

const ADMIN_MELTS_LIST_PENDING_HELP: &str = remote_help!(
    "\
List pending Lightning melts

Usage:
  serialmint admin melts list-pending [--after <seconds>:<nanos>:<id>] [--json] [GLOBAL OPTIONS]

Options:
  --after <sec>:<ns>:<id>   Pagination cursor from a previous next_after token
  --after-seconds <n>       Legacy cursor Unix seconds (requires --after-id)
  --after-nanos <n>         Legacy cursor nanoseconds (0..=999999999)
  --after-id <id>           Legacy cursor melt ID (requires --after-seconds)
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_MELTS_RECONCILE_HELP: &str = remote_help!(
    "\
Reconcile a verified stuck Lightning melt attempt

Usage:
  serialmint admin melts reconcile --id <id> --pay-message-id <id>
    --payment-hash <hex> --reason <text>
    (--settle --fee-paid <sat> | --fail <dead:<n>|expired|finished>)
    [--yes] [--json] [GLOBAL OPTIONS]

Prompts for yes when stdin and stderr are terminals. Otherwise --yes is required.
Prompts for the password and any second factor, and for the payment preimage with
--settle, even with --yes.

Options:
  --id <id>                    Positive melt quote ID
  --pay-message-id <id>        Positive outbox payment message ID
  --payment-hash <hex>         64-character hex payment hash
  --reason <text>              Non-empty audit explanation (at most 1024 bytes)
  --settle                     Mark the melt settled (prompts for payment preimage)
  --fee-paid <sat>             Non-negative fee paid in satoshis (required with --settle)
  --fail <state>               Release proofs (dead:<revivals>, expired, or finished)
  --yes                        Skip interactive confirmation
  --json                       Emit a structured JSON response
  -h, --help                   Print help
"
);

const ADMIN_MESSAGES_HELP: &str = remote_help!(
    "\
Inspect dead outbox messages, revive them, or dismiss them

Usage:
  serialmint admin messages <list-dead|revive <id>|dismiss <id>> [ARGS] [GLOBAL OPTIONS]

Subcommands:
  list-dead     List dead outbox messages
  revive <id>   Revive a dead outbox message by ID (requires confirmation)
  dismiss <id>  Dismiss a dead outbox message by ID (requires confirmation)

Options:
  -h, --help                Print help
"
);

const ADMIN_MESSAGES_LIST_DEAD_HELP: &str = remote_help!(
    "\
List dead outbox messages

Usage:
  serialmint admin messages list-dead [--address <addr>] [--after <id>] [--json] [GLOBAL OPTIONS]

Options:
  --address <addr>          Filter by outbox queue address
  --after <id>              Positive message ID cursor from a previous response
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_MESSAGES_REVIVE_HELP: &str = remote_help!(
    "\
Revive a dead outbox message by ID

Prompts for yes when stdin and stderr are terminals. Otherwise --yes is required.
Revival can dispatch another Lightning payment attempt.

Usage:
  serialmint admin messages revive <id> [--yes] [--json] [GLOBAL OPTIONS]

Options:
  --yes                     Skip interactive confirmation
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_MESSAGES_DISMISS_HELP: &str = remote_help!(
    "\
Dismiss a dead outbox message by ID

Prompts for yes when stdin and stderr are terminals. Otherwise --yes is required.
Permanently deletes a dead outbox message that is not referenced by a pending
melt quote.

Usage:
  serialmint admin messages dismiss <id> --reason <text> [--yes] [--json] [GLOBAL OPTIONS]

Options:
  --reason <text>           Non-empty audit explanation (at most 1024 bytes)
  --yes                     Skip interactive confirmation
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_LIST_HELP: &str = remote_help!(
    "\
List admin public ids, email addresses, creation times and deactivation status

Usage:
  serialmint admin list [--after <id>] [--active-only] [--json] [GLOBAL OPTIONS]

Requires a signed-in session with a changed password and the ListAdmins permission.

Options:
  --after <id>              Continue from the previous page's next_after value
  --active-only             Exclude deactivated admins
  --json                    Emit a structured JSON response
  -h, --help                Print help
"
);

const ADMIN_SOLVENCY_HELP: &str = remote_help!(
    "\
Show liabilities, reserves and ledger anomalies

Usage:
  serialmint admin solvency [--json] [GLOBAL OPTIONS]

Requires a signed-in session with a changed password and the GetSolvency permission.
Exits 0 only when solvent with zero ledger anomalies; exits 1 when insolvent, unknown,
or when ledger anomalies are present.

Options:
  --json                      Emit a structured JSON response
  -h, --help                  Print help
"
);

const ADMIN_ACTIVITY_HELP: &str = remote_help!(
    "\
Show mints and melts per UTC day over the last 30 days, and recent errors

Usage:
  serialmint admin activity [--json] [GLOBAL OPTIONS]

Requires a signed-in session with a changed password and the GetActivity permission.
Days are listed oldest first; the last one is today, so far.

Options:
  --json                      Emit a structured JSON response
  -h, --help                  Print help
"
);

const ADMIN_CONTROLS_HELP: &str = remote_help!(
    "\
Inspect or update runtime mint/melt circuit breakers and MOTD

Usage:
  serialmint admin controls <get|set> [ARGS] [GLOBAL OPTIONS]

Subcommands:
  get   Show circuit breakers, MOTD override, effective MOTD, last change, and limits
  set   Update mint/melt circuit breakers or runtime MOTD override

Options:
  -h, --help                  Print help
"
);

const ADMIN_CONTROLS_GET_HELP: &str = remote_help!(
    "\
Show circuit breakers, MOTD override, effective MOTD, last change, and limits

Usage:
  serialmint admin controls get [--json] [GLOBAL OPTIONS]

Requires a signed-in session with a changed password and the GetControls permission.
The effective MOTD is what wallets see: the runtime override, or else MINT_MOTD.
With no override, an older server shows <none> here even when MINT_MOTD is set.

Options:
  --json                      Emit a structured JSON response
  -h, --help                  Print help
"
);

const ADMIN_CONTROLS_SET_HELP: &str = remote_help!(
    "\
Update runtime mint/melt circuit breakers or MOTD override

Usage:
  serialmint admin controls set [--mint-disabled <true|false>] [--melt-disabled <true|false>] \
[--motd <TEXT> | --clear-motd] [--yes] [--json] [GLOBAL OPTIONS]

Requires a signed-in session with a changed password and the SetControls permission.
At least one change flag must be supplied. Prompts for the password and any second
factor before it sends the change, even with --yes. Then it shows the circuit breakers,
the MOTD override, and the effective MOTD, which is the override or else MINT_MOTD.

Prompts for yes before it disables minting or melting that is enabled now, when stdin
and stderr are terminals. Otherwise --yes is required. The prompt shows the endpoint and
the requested changes. Reading what is enabled now needs the GetControls permission;
without it, any --mint-disabled true or --melt-disabled true needs confirmation.

Options:
  --mint-disabled <true|false>  Disable or re-enable new mint quotes
  --melt-disabled <true|false>  Disable or re-enable new melt quotes and new melts
  --motd <TEXT>                 Set a runtime MOTD override (replaces startup MINT_MOTD)
  --clear-motd                  Clear the runtime MOTD override (falls back to MINT_MOTD)
  --yes                         Skip interactive confirmation
  --json                        Emit a structured JSON response
  -h, --help                    Print help
"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HelpTopic {
    Root,
    Doctor,
    Admin,
    AdminCreate,
    AdminDeactivate,
    AdminRemovePasskeys,
    AdminSyncPermissions,
    AdminSignIn,
    AdminSignOut,
    AdminChangePassword,
    AdminWhoAmI,
    AdminList,
    AdminTotp,
    AdminPermissions,
    AdminPermissionsList,
    AdminPermissionsGrant,
    AdminPermissionsRevoke,
    AdminPermissionsMethods,
    AdminMcpTokens,
    AdminMcpTokensList,
    AdminMcpTokensCreate,
    AdminMcpTokensRevoke,
    AdminMcpCalls,
    AdminMcpCallsList,
    AdminCrons,
    AdminKeysets,
    AdminKeysetsList,
    AdminKeysetsRotate,
    AdminLogs,
    AdminLogsList,
    AdminMelts,
    AdminMeltsListPending,
    AdminMeltsReconcile,
    AdminMessages,
    AdminMessagesListDead,
    AdminMessagesRevive,
    AdminMessagesDismiss,
    AdminSolvency,
    AdminActivity,
    AdminControls,
    AdminControlsGet,
    AdminControlsSet,
}

impl HelpTopic {
    pub(crate) const ALL: [Self; 42] = [
        Self::Root,
        Self::Doctor,
        Self::Admin,
        Self::AdminCreate,
        Self::AdminDeactivate,
        Self::AdminRemovePasskeys,
        Self::AdminSyncPermissions,
        Self::AdminSignIn,
        Self::AdminSignOut,
        Self::AdminChangePassword,
        Self::AdminWhoAmI,
        Self::AdminList,
        Self::AdminTotp,
        Self::AdminPermissions,
        Self::AdminPermissionsList,
        Self::AdminPermissionsGrant,
        Self::AdminPermissionsRevoke,
        Self::AdminPermissionsMethods,
        Self::AdminMcpTokens,
        Self::AdminMcpTokensList,
        Self::AdminMcpTokensCreate,
        Self::AdminMcpTokensRevoke,
        Self::AdminMcpCalls,
        Self::AdminMcpCallsList,
        Self::AdminCrons,
        Self::AdminKeysets,
        Self::AdminKeysetsList,
        Self::AdminKeysetsRotate,
        Self::AdminLogs,
        Self::AdminLogsList,
        Self::AdminMelts,
        Self::AdminMeltsListPending,
        Self::AdminMeltsReconcile,
        Self::AdminMessages,
        Self::AdminMessagesListDead,
        Self::AdminMessagesRevive,
        Self::AdminMessagesDismiss,
        Self::AdminSolvency,
        Self::AdminActivity,
        Self::AdminControls,
        Self::AdminControlsGet,
        Self::AdminControlsSet,
    ];

    pub(crate) fn command(self) -> &'static str {
        let command = self.help_command().trim_end_matches(" --help");
        command.strip_prefix("serialmint ").unwrap_or(command)
    }

    pub(crate) const fn help_command(self) -> &'static str {
        match self {
            Self::Root => "serialmint --help",
            Self::Doctor => "serialmint doctor --help",
            Self::Admin => "serialmint admin --help",
            Self::AdminCreate => "serialmint admin create --help",
            Self::AdminDeactivate => "serialmint admin deactivate --help",
            Self::AdminRemovePasskeys => "serialmint admin remove-passkeys --help",
            Self::AdminSyncPermissions => "serialmint admin sync-permissions --help",
            Self::AdminSignIn => "serialmint admin sign-in --help",
            Self::AdminSignOut => "serialmint admin sign-out --help",
            Self::AdminChangePassword => "serialmint admin change-password --help",
            Self::AdminWhoAmI => "serialmint admin whoami --help",
            Self::AdminList => "serialmint admin list --help",
            Self::AdminTotp => "serialmint admin totp --help",
            Self::AdminPermissions => "serialmint admin permissions --help",
            Self::AdminPermissionsList => "serialmint admin permissions list --help",
            Self::AdminPermissionsGrant => "serialmint admin permissions grant --help",
            Self::AdminPermissionsRevoke => "serialmint admin permissions revoke --help",
            Self::AdminPermissionsMethods => "serialmint admin permissions methods --help",
            Self::AdminMcpTokens => "serialmint admin mcp-tokens --help",
            Self::AdminMcpTokensList => "serialmint admin mcp-tokens list --help",
            Self::AdminMcpTokensCreate => "serialmint admin mcp-tokens create --help",
            Self::AdminMcpTokensRevoke => "serialmint admin mcp-tokens revoke --help",
            Self::AdminMcpCalls => "serialmint admin mcp-calls --help",
            Self::AdminMcpCallsList => "serialmint admin mcp-calls list --help",
            Self::AdminCrons => "serialmint admin crons --help",
            Self::AdminKeysets => "serialmint admin keysets --help",
            Self::AdminKeysetsList => "serialmint admin keysets list --help",
            Self::AdminKeysetsRotate => "serialmint admin keysets rotate --help",
            Self::AdminLogs => "serialmint admin logs --help",
            Self::AdminLogsList => "serialmint admin logs list --help",
            Self::AdminMelts => "serialmint admin melts --help",
            Self::AdminMeltsListPending => "serialmint admin melts list-pending --help",
            Self::AdminMeltsReconcile => "serialmint admin melts reconcile --help",
            Self::AdminMessages => "serialmint admin messages --help",
            Self::AdminMessagesListDead => "serialmint admin messages list-dead --help",
            Self::AdminMessagesRevive => "serialmint admin messages revive --help",
            Self::AdminMessagesDismiss => "serialmint admin messages dismiss --help",
            Self::AdminSolvency => "serialmint admin solvency --help",
            Self::AdminActivity => "serialmint admin activity --help",
            Self::AdminControls => "serialmint admin controls --help",
            Self::AdminControlsGet => "serialmint admin controls get --help",
            Self::AdminControlsSet => "serialmint admin controls set --help",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalAdminCommand {
    Create,
    Deactivate,
    RemovePasskeys,
    SyncPermissions,
}

impl LocalAdminCommand {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "create" => Some(Self::Create),
            "deactivate" => Some(Self::Deactivate),
            "remove-passkeys" => Some(Self::RemovePasskeys),
            "sync-permissions" => Some(Self::SyncPermissions),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Deactivate => "deactivate",
            Self::RemovePasskeys => "remove-passkeys",
            Self::SyncPermissions => "sync-permissions",
        }
    }

    const fn allowed_flag(self) -> &'static str {
        match self {
            Self::Create => "--solo",
            Self::Deactivate | Self::RemovePasskeys | Self::SyncPermissions => "--yes",
        }
    }

    pub(crate) const fn help_topic(self) -> HelpTopic {
        match self {
            Self::Create => HelpTopic::AdminCreate,
            Self::Deactivate => HelpTopic::AdminDeactivate,
            Self::RemovePasskeys => HelpTopic::AdminRemovePasskeys,
            Self::SyncPermissions => HelpTopic::AdminSyncPermissions,
        }
    }

    const fn into_command(self, flag_set: bool) -> Command {
        match self {
            Self::Create => Command::AdminCreate { solo: flag_set },
            Self::Deactivate => Command::AdminDeactivate { yes: flag_set },
            Self::RemovePasskeys => Command::AdminRemovePasskeys { yes: flag_set },
            Self::SyncPermissions => Command::AdminSyncPermissions { yes: flag_set },
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Serve,
    Doctor { json: bool },
    Help(HelpTopic),
    Version,
    AdminCreate { solo: bool },
    AdminDeactivate { yes: bool },
    AdminRemovePasskeys { yes: bool },
    AdminSyncPermissions { yes: bool },
    AdminPermissionsMethods,
    AdminClient(Box<crate::admin_cli::Request>),
}

pub(crate) fn is_help(flag: &str) -> bool {
    matches!(flag, "-h" | "--help")
}

fn is_version(flag: &str) -> bool {
    matches!(flag, "-V" | "--version")
}

pub(crate) fn escape_argument(argument: &str) -> String {
    let mut escaped = String::with_capacity(argument.len());
    for character in argument.chars() {
        match character {
            '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
                escaped.extend(character.escape_debug());
            },
            character if character.is_control() => {
                escaped.extend(character.escape_debug());
            },
            character => escaped.push(character),
        }
    }
    escaped
}

pub(crate) fn parse_error(message: impl std::fmt::Display, help: HelpTopic) -> String {
    let message = message.to_string();
    assert_ne!(message, "");
    assert!(!message.contains('\n'));
    let help_command = help.help_command();
    format!("{message}\nrun '{help_command}' for usage")
}

fn parse_doctor(rest: &[String]) -> Result<Command, String> {
    if rest.iter().any(|arg| is_help(arg)) {
        return Ok(Command::Help(HelpTopic::Doctor));
    }
    let mut json = false;
    for arg in rest {
        match arg.as_str() {
            "--json" => {
                if json {
                    return Err(parse_error(
                        "doctor: --json specified more than once",
                        HelpTopic::Doctor,
                    ));
                }
                json = true;
            },
            other if other.starts_with('-') => {
                let shown = escape_argument(other);
                return Err(parse_error(
                    format!("doctor: unrecognized option '{shown}'"),
                    HelpTopic::Doctor,
                ));
            },
            other => {
                let shown = escape_argument(other);
                return Err(parse_error(
                    format!("doctor: unexpected argument '{shown}'"),
                    HelpTopic::Doctor,
                ));
            },
        }
    }
    Ok(Command::Doctor { json })
}

fn parse_local_admin(command: LocalAdminCommand, rest: &[String]) -> Result<Command, String> {
    let help = command.help_topic();
    if rest.iter().any(|arg| is_help(arg)) {
        return Ok(Command::Help(help));
    }
    let subcommand = command.name();
    let allowed_flag = command.allowed_flag();
    let mut flag_set = false;
    for arg in rest {
        if arg == allowed_flag {
            if flag_set {
                return Err(parse_error(
                    format!("admin {subcommand}: {allowed_flag} specified more than once"),
                    help,
                ));
            }
            flag_set = true;
        } else if crate::admin_cli::GlobalFlag::parse(arg).is_some() {
            return Err(parse_error(
                format!(
                    "admin {subcommand}: direct-database commands do not accept remote gRPC flags"
                ),
                help,
            ));
        } else if arg.starts_with('-') {
            let shown = escape_argument(arg);
            return Err(parse_error(
                format!("admin {subcommand}: unrecognized option '{shown}'"),
                help,
            ));
        } else {
            return Err(parse_error(
                format!(
                    "admin {subcommand}: unexpected positional argument \
                     (reads admin email from stdin)"
                ),
                help,
            ));
        }
    }
    Ok(command.into_command(flag_set))
}

impl Command {
    pub(crate) fn parse(
        arguments: impl IntoIterator<Item = std::ffi::OsString>,
    ) -> Result<Self, String> {
        let arguments: Vec<std::ffi::OsString> = arguments.into_iter().collect();
        let mut words = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let word = argument
                .into_string()
                .map_err(|_| parse_error("argument is not valid UTF-8", HelpTopic::Root))?;
            words.push(word);
        }
        match words.as_slice() {
            [] => Ok(Self::Serve),
            [flag] if is_help(flag) => Ok(Self::Help(HelpTopic::Root)),
            [flag] if is_version(flag) => Ok(Self::Version),
            [doctor, rest @ ..] if doctor == "doctor" => parse_doctor(rest),
            [admin, rest @ ..] if admin == "admin" => {
                if let Some((sub, tail)) = rest.split_first()
                    && let Some(local) = LocalAdminCommand::parse(sub)
                {
                    return parse_local_admin(local, tail);
                }
                match crate::admin_cli::parse(rest)? {
                    crate::admin_cli::Parsed::Request(request) => Ok(Self::AdminClient(request)),
                    crate::admin_cli::Parsed::Help(topic) => Ok(Self::Help(topic)),
                    crate::admin_cli::Parsed::PermissionsMethods => {
                        Ok(Self::AdminPermissionsMethods)
                    },
                }
            },
            [first, ..] if is_help(first) || is_version(first) => {
                Err(parse_error(format!("{first}: takes no extra arguments"), HelpTopic::Root))
            },
            [first, ..] if first.starts_with('-') => {
                let shown = escape_argument(first);
                Err(parse_error(format!("unrecognized option '{shown}'"), HelpTopic::Root))
            },
            [first, ..] => {
                let shown = escape_argument(first);
                Err(parse_error(format!("unknown command '{shown}'"), HelpTopic::Root))
            },
        }
    }
}

pub(crate) fn help_text(topic: HelpTopic) -> &'static str {
    match topic {
        HelpTopic::Root => ROOT_HELP,
        HelpTopic::Doctor => DOCTOR_HELP,
        HelpTopic::Admin => ADMIN_HELP,
        HelpTopic::AdminCreate => ADMIN_CREATE_HELP,
        HelpTopic::AdminDeactivate => ADMIN_DEACTIVATE_HELP,
        HelpTopic::AdminRemovePasskeys => ADMIN_REMOVE_PASSKEYS_HELP,
        HelpTopic::AdminSyncPermissions => ADMIN_SYNC_PERMISSIONS_HELP,
        HelpTopic::AdminSignIn => ADMIN_SIGN_IN_HELP,
        HelpTopic::AdminSignOut => ADMIN_SIGN_OUT_HELP,
        HelpTopic::AdminChangePassword => ADMIN_CHANGE_PASSWORD_HELP,
        HelpTopic::AdminWhoAmI => ADMIN_WHOAMI_HELP,
        HelpTopic::AdminList => ADMIN_LIST_HELP,
        HelpTopic::AdminTotp => ADMIN_TOTP_HELP,
        HelpTopic::AdminPermissions => ADMIN_PERMISSIONS_HELP,
        HelpTopic::AdminPermissionsList => ADMIN_PERMISSIONS_LIST_HELP,
        HelpTopic::AdminPermissionsGrant => ADMIN_PERMISSIONS_GRANT_HELP,
        HelpTopic::AdminPermissionsRevoke => ADMIN_PERMISSIONS_REVOKE_HELP,
        HelpTopic::AdminPermissionsMethods => ADMIN_PERMISSIONS_METHODS_HELP,
        HelpTopic::AdminMcpTokens => ADMIN_MCP_TOKENS_HELP,
        HelpTopic::AdminMcpTokensList => ADMIN_MCP_TOKENS_LIST_HELP,
        HelpTopic::AdminMcpTokensCreate => ADMIN_MCP_TOKENS_CREATE_HELP,
        HelpTopic::AdminMcpTokensRevoke => ADMIN_MCP_TOKENS_REVOKE_HELP,
        HelpTopic::AdminMcpCalls => ADMIN_MCP_CALLS_HELP,
        HelpTopic::AdminMcpCallsList => ADMIN_MCP_CALLS_LIST_HELP,
        HelpTopic::AdminCrons => ADMIN_CRONS_HELP,
        HelpTopic::AdminKeysets => ADMIN_KEYSETS_HELP,
        HelpTopic::AdminKeysetsList => ADMIN_KEYSETS_LIST_HELP,
        HelpTopic::AdminKeysetsRotate => ADMIN_KEYSETS_ROTATE_HELP,
        HelpTopic::AdminLogs => ADMIN_LOGS_HELP,
        HelpTopic::AdminLogsList => ADMIN_LOGS_LIST_HELP,
        HelpTopic::AdminMelts => ADMIN_MELTS_HELP,
        HelpTopic::AdminMeltsListPending => ADMIN_MELTS_LIST_PENDING_HELP,
        HelpTopic::AdminMeltsReconcile => ADMIN_MELTS_RECONCILE_HELP,
        HelpTopic::AdminMessages => ADMIN_MESSAGES_HELP,
        HelpTopic::AdminMessagesListDead => ADMIN_MESSAGES_LIST_DEAD_HELP,
        HelpTopic::AdminMessagesRevive => ADMIN_MESSAGES_REVIVE_HELP,
        HelpTopic::AdminMessagesDismiss => ADMIN_MESSAGES_DISMISS_HELP,
        HelpTopic::AdminSolvency => ADMIN_SOLVENCY_HELP,
        HelpTopic::AdminActivity => ADMIN_ACTIVITY_HELP,
        HelpTopic::AdminControls => ADMIN_CONTROLS_HELP,
        HelpTopic::AdminControlsGet => ADMIN_CONTROLS_GET_HELP,
        HelpTopic::AdminControlsSet => ADMIN_CONTROLS_SET_HELP,
    }
}

pub(crate) const fn version_text() -> &'static str {
    concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"), "\n")
}

fn write_stdout(text: &str) -> Result<(), String> {
    assert_ne!(text, "");
    assert!(text.ends_with('\n'));
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| format!("stdout: {error}"))
}

pub(crate) fn print_help(topic: HelpTopic) -> Result<(), String> {
    write_stdout(help_text(topic))
}

pub(crate) fn print_version() -> Result<(), String> {
    write_stdout(version_text())
}

pub(crate) fn permission_methods_text() -> String {
    let mut text = String::new();
    for method in database::queries::admin_user_permissions::PermissionMethod::ALL {
        text.push_str(method.name());
        text.push('\n');
    }
    text
}

pub(crate) fn print_permission_methods() -> Result<(), String> {
    write_stdout(&permission_methods_text())
}

#[derive(Clone, Copy)]
enum CreateMode {
    Standard,
    Solo,
}

impl CreateMode {
    const fn command(self) -> &'static str {
        match self {
            Self::Standard => "admin create",
            Self::Solo => "admin create --solo",
        }
    }
}

pub(crate) async fn admin_create(
    settings: crate::environment::AdminCreateSettings,
    solo: bool,
) -> Result<(), String> {
    let mode = if solo { CreateMode::Solo } else { CreateMode::Standard };
    let command = mode.command();
    let email = read_stdin_email(command)?;
    let crate::environment::AdminCreateSettings { database_url, cipher, indexes } = settings;
    let host = current_host(command)?;
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    with_database(database_url, async |database, sessions, out| {
        create(database, sessions, &hasher, &cipher, &indexes, &email, &host, mode, out).await
    })
    .await
}

const DEACTIVATE_BLAST_RADIUS: &str =
    "This ends all active sessions and permanently reserves the email address.";

const REMOVE_PASSKEYS_BLAST_RADIUS: &str =
    "This removes all live passkeys and ends all active sessions.";

const SYNC_PERMISSIONS_BLAST_RADIUS: &str = concat!(
    "This permanently grants every missing admin RPC permission, ",
    "including previously revoked or expired ones.",
);

pub(crate) async fn admin_deactivate(
    settings: crate::environment::AdminSettings,
    yes: bool,
) -> Result<(), String> {
    with_admin_email(
        "admin deactivate",
        yes,
        DEACTIVATE_BLAST_RADIUS,
        settings,
        |_| Ok(()),
        async |database, sessions, indexes, email, (), out| {
            deactivate(database, sessions, indexes, email, out).await
        },
    )
    .await
}

async fn deactivate(
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    indexes: &blind_index::Indexes,
    email: &features::admins::Email,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    let command = "admin deactivate";
    let outcome = run_admin_query(command, database, sessions, indexes, async |pool| {
        features::admin_sessions::deactivate(pool, indexes, email).await
    })
    .await?;
    match outcome {
        features::admin_sessions::DeactivateOutcome::Deactivated => {
            write_admin_output(out, "the admin was deactivated", |out| {
                writeln!(out, "deactivated, and every session of the admin ended")
            })
        },
        features::admin_sessions::DeactivateOutcome::NotFound => Err(admin_not_found(command)),
        features::admin_sessions::DeactivateOutcome::AlreadyDeactivated => {
            Err("admin deactivate: the admin of that email is deactivated already".to_owned())
        },
    }
}

pub(crate) async fn admin_remove_passkeys(
    settings: crate::environment::AdminSettings,
    yes: bool,
) -> Result<(), String> {
    with_admin_email(
        "admin remove-passkeys",
        yes,
        REMOVE_PASSKEYS_BLAST_RADIUS,
        settings,
        current_host,
        async |database, sessions, indexes, email, host, out| {
            remove_passkeys(database, sessions, indexes, email, host, out).await
        },
    )
    .await
}

async fn remove_passkeys(
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    indexes: &blind_index::Indexes,
    email: &features::admins::Email,
    host: &database::queries::admin_users::Host,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    let command = "admin remove-passkeys";
    let outcome = run_admin_query(command, database, sessions, indexes, async |pool| {
        features::admin_passkeys::remove_all(pool, indexes, email, host).await
    })
    .await?;
    match outcome {
        features::admin_passkeys::RemoveAllOutcome::Removed(removed) => {
            write_admin_output(out, "the passkeys were removed", |out| {
                writeln!(out, "removed {removed} passkeys, and the admin's session ended")
            })
        },
        features::admin_passkeys::RemoveAllOutcome::NotFound => Err(admin_not_found(command)),
        features::admin_passkeys::RemoveAllOutcome::Deactivated => Err(admin_deactivated(command)),
        features::admin_passkeys::RemoveAllOutcome::NoPasskey => {
            Err("admin remove-passkeys: the admin of that email has no live passkey".to_owned())
        },
    }
}

pub(crate) async fn admin_sync_permissions(
    settings: crate::environment::AdminSettings,
    yes: bool,
) -> Result<(), String> {
    with_admin_email(
        "admin sync-permissions",
        yes,
        SYNC_PERMISSIONS_BLAST_RADIUS,
        settings,
        |_| Ok(()),
        async |database, sessions, indexes, email, (), out| {
            sync_permissions(database, sessions, indexes, email, out).await
        },
    )
    .await
}

async fn sync_permissions(
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    indexes: &blind_index::Indexes,
    email: &features::admins::Email,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    let command = "admin sync-permissions";
    let outcome = run_admin_query(command, database, sessions, indexes, async |pool| {
        features::admins::sync_permissions(pool, indexes, email).await
    })
    .await?;
    match outcome {
        features::admins::SyncPermissionsOutcome::Synced { public_id, granted } => {
            let granted = if granted.is_empty() {
                "nothing".to_owned()
            } else {
                granted
                    .into_iter()
                    .map(features::admin_permissions::Permission::path)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            write_admin_output(out, "the permissions were synced", |out| {
                writeln!(out, "public id: {}", *public_id)
                    .and_then(|()| writeln!(out, "granted: {granted}"))
            })
        },
        features::admins::SyncPermissionsOutcome::NotFound => Err(admin_not_found(command)),
        features::admins::SyncPermissionsOutcome::Deactivated => Err(admin_deactivated(command)),
    }
}

const CONFIRMATION_LINE_BYTES_MAX: u64 = 64;

async fn run_admin_email_command<T>(
    command: &str,
    read_email_input: impl FnOnce(&str) -> Result<features::admins::Email, String>,
    prepare: impl FnOnce(&str) -> Result<T, String>,
    run: impl AsyncFnOnce(&features::admins::Email, &T) -> Result<(), String>,
) -> Result<(), String> {
    let email = read_email_input(command)?;
    let prepared = prepare(command)?;
    run(&email, &prepared).await
}

async fn with_admin_email<T>(
    command: &str,
    yes: bool,
    blast_radius: &str,
    settings: crate::environment::AdminSettings,
    prepare: impl FnOnce(&str) -> Result<T, String>,
    run: impl AsyncFnOnce(
        &database_runtime::Database,
        &database_runtime::Sessions,
        &blind_index::Indexes,
        &features::admins::Email,
        &T,
        &mut std::io::StdoutLock<'static>,
    ) -> Result<(), String>,
) -> Result<(), String> {
    let crate::environment::AdminSettings { database_url, indexes } = settings;
    run_admin_email_command(
        command,
        |command| read_stdin_email_confirmed(command, yes, blast_radius),
        prepare,
        async |email, prepared| {
            with_database(database_url, async |database, sessions, out| {
                run(database, sessions, &indexes, email, prepared, out).await
            })
            .await
        },
    )
    .await
}

async fn run_admin_query<T, E: std::fmt::Display>(
    command: &str,
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    indexes: &blind_index::Indexes,
    query: impl AsyncFnOnce(&database_runtime::Pool) -> Result<T, E>,
) -> Result<T, String> {
    check_migrations(sessions).await?;
    crate::keys::check_blind_index(database, indexes).await.map_err(|error| error.to_string())?;
    let pool = database.pool();
    database::within(database::Budget::of(1), query(&pool))
        .await
        .map_err(|error| format!("{command}: {error}"))
}

fn admin_not_found(command: &str) -> String {
    format!("{command}: no admin has that email")
}

fn admin_deactivated(command: &str) -> String {
    format!("{command}: the admin of that email is deactivated")
}

fn write_admin_output<W: std::io::Write>(
    out: &mut W,
    done: &str,
    write: impl FnOnce(&mut W) -> std::io::Result<()>,
) -> Result<(), String> {
    write(out)
        .and_then(|()| out.flush())
        .map_err(|error| format!("{done}, and it wasn't shown: {error}"))
}

fn is_interactive(stdin: &std::io::Stdin, stderr: &std::io::Stderr) -> bool {
    stdin.is_terminal() && stderr.is_terminal()
}

fn read_stdin_email(command: &str) -> Result<features::admins::Email, String> {
    let stdin = std::io::stdin();
    let stderr = std::io::stderr();
    let interactive = is_interactive(&stdin, &stderr);
    prompt_and_read_email(command, interactive, &mut stdin.lock(), &mut stderr.lock())
}

fn prompt_and_read_email(
    command: &str,
    interactive: bool,
    input: &mut impl std::io::BufRead,
    prompt: &mut impl std::io::Write,
) -> Result<features::admins::Email, String> {
    if interactive {
        write!(prompt, "Admin email: ")
            .and_then(|()| prompt.flush())
            .map_err(|error| format!("{command}: prompt: {error}"))?;
    }
    read_email(input).map_err(|error| format!("{command}: {error}"))
}

fn read_stdin_email_confirmed(
    command: &str,
    yes: bool,
    blast_radius: &str,
) -> Result<features::admins::Email, String> {
    let stdin = std::io::stdin();
    let stderr = std::io::stderr();
    let interactive = is_interactive(&stdin, &stderr);
    let mut input = stdin.lock();
    let mut prompt = stderr.lock();
    read_and_confirm_email(command, yes, interactive, &mut input, &mut prompt, blast_radius)
}

fn read_and_confirm_email(
    command: &str,
    yes: bool,
    interactive: bool,
    input: &mut impl std::io::BufRead,
    prompt: &mut impl std::io::Write,
    blast_radius: &str,
) -> Result<features::admins::Email, String> {
    if !yes && !interactive {
        return Err(format!(
            "{command}: confirmation requires terminal stdin and stderr; \
             pass --yes for non-interactive use"
        ));
    }
    let email = prompt_and_read_email(command, interactive, input, prompt)?;
    if yes {
        return Ok(email);
    }
    write!(prompt, "{command} for {}: {blast_radius} Type yes to confirm: ", email.as_str())
        .and_then(|()| prompt.flush())
        .map_err(|error| format!("{command}: prompt: {error}"))?;
    let mut line = Vec::new();
    std::io::Read::take(input, CONFIRMATION_LINE_BYTES_MAX)
        .read_until(b'\n', &mut line)
        .map_err(|error| format!("{command}: stdin: {error}"))?;
    trim_line_ending(&mut line);
    if line != b"yes" {
        return Err(format!("{command}: aborted"));
    }
    Ok(email)
}

async fn with_database(
    database_url: crate::environment::Secret<database_runtime::Url>,
    run: impl AsyncFnOnce(
        &database_runtime::Database,
        &database_runtime::Sessions,
        &mut std::io::StdoutLock<'static>,
    ) -> Result<(), String>,
) -> Result<(), String> {
    let (database, close_pool) =
        database_runtime::Database::build(database_url.expose(), crate::databases::COMMAND);
    let (sessions, close_sessions) = database_runtime::Sessions::new(database_url.expose());
    drop(database_url);
    let mut out = std::io::stdout().lock();
    let outcome = run(&database, &sessions, &mut out).await;
    close_pool.close();
    close_sessions.close();
    outcome
}

async fn check_migrations(sessions: &database_runtime::Sessions) -> Result<(), String> {
    let pending = sessions.pending_migrations().await.map_err(|error| error.to_string())?;
    if !pending.is_empty() {
        return Err(format!(
            "the database has migrations to run, which the service's boot runs: {}",
            pending.join(", ")
        ));
    }
    Ok(())
}

fn trim_line_ending(line: &mut Vec<u8>) {
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
}

const NO_EMAIL: &str = "read no email from stdin";

fn read_email(input: impl std::io::BufRead) -> Result<features::admins::Email, String> {
    let line_bytes_max = features::admins::EMAIL_BYTES_MAX + "\r\n".len();
    let limit = u64::try_from(line_bytes_max)
        .unwrap_or_else(|error| unreachable!("an email's line is a few bytes: {error}"));
    let mut line = Vec::with_capacity(line_bytes_max);
    input.take(limit).read_until(b'\n', &mut line).map_err(|error| format!("stdin: {error}"))?;
    trim_line_ending(&mut line);
    if line.is_empty() {
        return Err(NO_EMAIL.to_owned());
    }
    let refused = |error: features::admins::EmailError| format!("the email on stdin: {error}");
    let text = String::from_utf8(line)
        .map_err(|_| refused(features::admins::EmailError::NotPrintableAscii))?;
    features::admins::Email::try_from(text).map_err(refused)
}

fn current_host(command: &str) -> Result<database::queries::admin_users::Host, String> {
    let refused = |error: &dyn std::fmt::Display| format!("{command}: hostname: {error}");
    let name = gethostname::gethostname().into_string().map_err(|_| refused(&"not UTF-8"))?;
    database::queries::admin_users::Host::try_from(name).map_err(|error| refused(&error))
}

async fn create(
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    hasher: &password::Hasher,
    cipher: &seal::Cipher,
    indexes: &blind_index::Indexes,
    email: &features::admins::Email,
    host: &database::queries::admin_users::Host,
    mode: CreateMode,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    let command = mode.command();
    check_migrations(sessions).await?;
    crate::keys::check(database, cipher, indexes).await.map_err(|error| error.to_string())?;
    let pool = database.pool();
    match mode {
        CreateMode::Solo => {
            let outcome = database::within(
                database::Budget::of(1),
                features::admins::prepare_solo(&pool, hasher, cipher, indexes, email),
            )
            .await;
            let prepared = match outcome.map_err(|error| format!("{command}: {error}"))? {
                features::admins::PrepareSoloOutcome::Prepared(prepared) => prepared,
                features::admins::PrepareSoloOutcome::EmailTaken => {
                    return Err(EMAIL_TAKEN.to_owned());
                },
                features::admins::PrepareSoloOutcome::GranterAlreadyExists => {
                    return Err(SOLO_GRANTER_EXISTS.to_owned());
                },
            };
            write_password(out, prepared.password(), command)?;
            let outcome = database::within(
                database::Budget::of(1),
                features::admins::create_solo(&pool, prepared, host),
            )
            .await;
            let created = match outcome
                .map_err(|error| format!("{command}: {error}, {PASSWORD_SHOWN}"))?
            {
                features::admins::CreateSoloOutcome::Created(created) => created,
                features::admins::CreateSoloOutcome::EmailTaken => {
                    return Err(format!("{EMAIL_TAKEN}, and the password shown is of no admin"));
                },
                features::admins::CreateSoloOutcome::GranterAlreadyExists => {
                    return Err(format!(
                        "{SOLO_GRANTER_EXISTS}, and the password shown is of no admin"
                    ));
                },
            };
            let features::admins::CreatedSolo { public_id, created_at, granted } = created;
            let granted = granted
                .iter()
                .map(|method| method.method().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            write_created(out, public_id, created_at, host, &granted)
        },
        CreateMode::Standard => {
            let outcome = database::within(
                database::Budget::of(1),
                features::admins::prepare(&pool, hasher, cipher, indexes, email),
            )
            .await;
            let prepared = match outcome.map_err(|error| format!("{command}: {error}"))? {
                features::admins::PrepareOutcome::Prepared(prepared) => prepared,
                features::admins::PrepareOutcome::EmailTaken => {
                    return Err(EMAIL_TAKEN.to_owned());
                },
            };
            write_password(out, prepared.password(), command)?;
            let outcome = database::within(
                database::Budget::of(1),
                features::admins::create(&pool, prepared, host),
            )
            .await;
            let created = match outcome
                .map_err(|error| format!("{command}: {error}, {PASSWORD_SHOWN}"))?
            {
                features::admins::CreateOutcome::Created(created) => created,
                features::admins::CreateOutcome::EmailTaken => {
                    return Err(format!("{EMAIL_TAKEN}, and the password shown is of no admin"));
                },
            };
            let features::admins::Created { public_id, created_at, may_grant } = created;
            let granted = if may_grant {
                features::admin_permissions::Permission::GRANT.method().to_string()
            } else {
                "nothing".to_owned()
            };
            write_created(out, public_id, created_at, host, &granted)
        },
    }
}

fn write_password(
    out: &mut impl std::io::Write,
    password: &password::Password,
    command: &str,
) -> Result<(), String> {
    let password = password.expose();
    assert_ne!(password.len(), 0);
    let length = PASSWORD_LABEL.len() + password.len() + 1;
    let mut line = zeroize::Zeroizing::new(String::with_capacity(length));
    line.push_str(PASSWORD_LABEL);
    line.push_str(password);
    line.push('\n');
    assert_eq!(line.len(), length);
    assert_eq!(line.capacity(), length);
    let written =
        out.flush().and_then(|()| out.write_all(line.as_bytes())).and_then(|()| out.flush());
    drop(line);
    written.map_err(|error| {
        format!("{command}: no admin was made, as its password wasn't shown: {error}")
    })
}

fn write_created(
    out: &mut impl std::io::Write,
    public_id: database::types::Uuidv7,
    created_at: time::OffsetDateTime,
    host: &database::queries::admin_users::Host,
    granted: &str,
) -> Result<(), String> {
    assert_ne!(granted, "");
    writeln!(out, "public id: {}", *public_id)
        .and_then(|()| writeln!(out, "created at: {created_at}"))
        .and_then(|()| writeln!(out, "created on: {host}"))
        .and_then(|()| writeln!(out, "granted: {granted}"))
        .and_then(|()| out.flush())
        .map_err(|error| format!("the admin was made, and its public id not shown: {error}"))
}

const EMAIL_TAKEN: &str = "admin create: an admin has that email already";

const SOLO_GRANTER_EXISTS: &str =
    "admin create --solo: an active admin already holds GrantPermission";

const PASSWORD_LABEL: &str = "password: ";

const PASSWORD_SHOWN: &str =
    "and the password shown is of no admin, unless a run again says the email is taken";

#[cfg(test)]
mod tests {

    struct Closed;

    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Writes(Vec<Vec<u8>>);

    impl std::io::Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    type Setup = (
        database::testing::TestDatabase,
        database_runtime::Database,
        database_runtime::Sessions,
        tokio_postgres::Client,
    );

    async fn setup() -> Setup {
        let test_database = database::testing::test_database().await;
        let (database, _close_pool) = database_runtime::Database::build(
            test_database.database_url(),
            crate::databases::COMMAND,
        );
        let (sessions, _close_sessions) =
            database_runtime::Sessions::new(test_database.database_url());
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        (test_database, database, sessions, client)
    }

    async fn create(
        database: &database_runtime::Database,
        sessions: &database_runtime::Sessions,
        out: &mut impl std::io::Write,
    ) -> Result<(), String> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let email = features::admins::Email::try_from("admin@example.com".to_owned()).unwrap();
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let host =
            database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())
                .unwrap();
        crate::commands::create(
            database,
            sessions,
            &hasher,
            &cipher,
            &indexes,
            &email,
            &host,
            crate::commands::CreateMode::Standard,
            out,
        )
        .await
    }

    async fn admins(client: &tokio_postgres::Client) -> i64 {
        client.query_one("SELECT count(*) FROM admin_users", &[]).await.unwrap().get(0)
    }

    #[tokio::test]
    async fn admin_create_makes_no_admin_where_its_password_isnt_shown() {
        let (_test_database, database, sessions, client) = setup().await;

        let refused = create(&database, &sessions, &mut Closed).await.unwrap_err();

        assert!(
            refused.starts_with("admin create: no admin was made, as its password wasn't shown:"),
            "{refused}"
        );
        assert_eq!(admins(&client).await, 0);
        let mut out = Writes(Vec::new());
        create(&database, &sessions, &mut out).await.unwrap();
        let first = String::from_utf8(out.0[0].clone()).unwrap();
        assert!(first.starts_with("password: ") && first.ends_with('\n'), "{first:?}");
        assert_eq!(first.lines().count(), 1, "{first:?}");
        let out = String::from_utf8(out.0.concat()).unwrap();
        let labels: Vec<_> = out.lines().filter_map(|line| line.split_once(": ")).collect();
        let labels: Vec<_> = labels.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            ["password", "public id", "created at", "created on", "granted"],
            "{out}"
        );
        assert!(out.contains("\ncreated on: serialmint-7d9f8b6c4-x2k8q\n"), "{out}");
        assert!(
            out.ends_with("\ngranted: /serialmint.admin.v1.AdminService/GrantPermission\n"),
            "{out}"
        );
        assert_eq!(admins(&client).await, 1);
    }

    #[tokio::test]
    async fn admin_create_solo_grants_all_permissions_and_rejects_when_granter_exists() {
        let (_test_database, database, sessions, client) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let host =
            database::queries::admin_users::Host::try_from("serialmint-solo-0".to_owned()).unwrap();
        let email = features::admins::Email::try_from("solo@example.com".to_owned()).unwrap();

        let mut out = Writes(Vec::new());
        let latest = "DELETE FROM __diesel_schema_migrations
                      WHERE version = (SELECT max(version) FROM __diesel_schema_migrations)
                      RETURNING version";
        let version: String = client.query_one(latest, &[]).await.unwrap().get(0);
        let pending_err = crate::commands::create(
            &database,
            &sessions,
            &hasher,
            &cipher,
            &indexes,
            &email,
            &host,
            crate::commands::CreateMode::Solo,
            &mut out,
        )
        .await
        .unwrap_err();
        assert!(pending_err.contains("the database has migrations to run"), "{pending_err}");
        assert!(pending_err.contains(&version), "{pending_err}");
        assert_eq!(admins(&client).await, 0);
        client
            .execute("INSERT INTO __diesel_schema_migrations (version) VALUES ($1)", &[&version])
            .await
            .unwrap();

        let closed_err = crate::commands::create(
            &database,
            &sessions,
            &hasher,
            &cipher,
            &indexes,
            &email,
            &host,
            crate::commands::CreateMode::Solo,
            &mut Closed,
        )
        .await
        .unwrap_err();
        assert!(
            closed_err.starts_with(
                "admin create --solo: no admin was made, as its password wasn't shown:"
            ),
            "{closed_err}"
        );
        assert_eq!(admins(&client).await, 0);

        crate::commands::create(
            &database,
            &sessions,
            &hasher,
            &cipher,
            &indexes,
            &email,
            &host,
            crate::commands::CreateMode::Solo,
            &mut out,
        )
        .await
        .unwrap();
        let text = String::from_utf8(out.0.concat()).unwrap();
        let labels: Vec<_> =
            text.lines().filter_map(|line| line.split_once(": ")).map(|(label, _)| label).collect();
        assert_eq!(
            labels,
            ["password", "public id", "created at", "created on", "granted"],
            "{text}"
        );
        assert!(text.contains("/serialmint.admin.v1.AdminService/ListKeysets"), "{text}");
        assert!(text.contains("/serialmint.admin.v1.AdminService/ListAdminLogs"), "{text}");
        assert!(text.contains("/serialmint.admin.v1.AdminService/RotateKeyset"), "{text}");
        let perm_count: i64 = client
            .query_one("SELECT count(*) FROM admin_user_permissions", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            usize::try_from(perm_count).unwrap(),
            database::queries::admin_user_permissions::PermissionMethod::ALL.len()
        );

        let second = features::admins::Email::try_from("second@example.com".to_owned()).unwrap();
        let err = crate::commands::create(
            &database,
            &sessions,
            &hasher,
            &cipher,
            &indexes,
            &second,
            &host,
            crate::commands::CreateMode::Solo,
            &mut Writes(Vec::new()),
        )
        .await
        .unwrap_err();
        assert_eq!(err, crate::commands::SOLO_GRANTER_EXISTS);
        assert_eq!(admins(&client).await, 1);
    }

    async fn deactivated(client: &tokio_postgres::Client) -> bool {
        let select = "SELECT deactivated_at IS NOT NULL FROM admin_users";
        client.query_one(select, &[]).await.unwrap().get(0)
    }

    #[tokio::test]
    async fn admin_deactivate_refuses_migrations_to_run_and_says_where_it_wasnt_shown() {
        let (_test_database, database, sessions, client) = setup().await;
        create(&database, &sessions, &mut Writes(Vec::new())).await.unwrap();
        let indexes = blind_index::testing::indexes();
        let email = features::admins::Email::try_from("admin@example.com".to_owned()).unwrap();
        let latest = "DELETE FROM __diesel_schema_migrations
                      WHERE version = (SELECT max(version) FROM __diesel_schema_migrations)
                      RETURNING version";
        let version: String = client.query_one(latest, &[]).await.unwrap().get(0);

        let refused =
            crate::commands::deactivate(&database, &sessions, &indexes, &email, &mut Closed).await;

        let refused = refused.unwrap_err();
        assert!(refused.contains("the database has migrations to run"), "{refused}");
        assert!(refused.contains(&version), "{refused}");
        assert!(!deactivated(&client).await);
        let restore = "INSERT INTO __diesel_schema_migrations (version) VALUES ($1)";
        client.execute(restore, &[&version]).await.unwrap();
        let unshown =
            crate::commands::deactivate(&database, &sessions, &indexes, &email, &mut Closed).await;
        let unshown = unshown.unwrap_err();
        assert!(unshown.starts_with("the admin was deactivated, and it wasn't shown"), "{unshown}");
        assert!(deactivated(&client).await);
    }

    #[tokio::test]
    async fn admin_remove_passkeys_refuses_migrations_to_run_and_says_where_it_wasnt_shown() {
        let (_test_database, database, sessions, client) = setup().await;
        create(&database, &sessions, &mut Writes(Vec::new())).await.unwrap();
        let added = "INSERT INTO admin_user_auth_attempts (
                       admin_user_id, kind, method, outcome, client_address, at
                     ) SELECT id, 'add_passkey', 'password', 'succeeded', '203.0.113.7', now()
                       FROM admin_users;
                     INSERT INTO admin_user_passkeys (
                       admin_user_id, name, credential_id, public_key, counter, added_at,
                       added_by_attempt_id
                     ) SELECT id, 'Laptop', decode('0a0a', 'hex'), decode('a5', 'hex'), 0, now(),
                         (SELECT max(id) FROM admin_user_auth_attempts)
                       FROM admin_users";
        client.batch_execute(added).await.unwrap();
        let indexes = blind_index::testing::indexes();
        let email = features::admins::Email::try_from("admin@example.com".to_owned()).unwrap();
        let host =
            database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())
                .unwrap();
        let live = "SELECT count(*) FROM admin_user_passkeys WHERE removed_at IS NULL";
        let latest = "DELETE FROM __diesel_schema_migrations
                      WHERE version = (SELECT max(version) FROM __diesel_schema_migrations)
                      RETURNING version";
        let version: String = client.query_one(latest, &[]).await.unwrap().get(0);

        let mut closed = Closed;
        let refused = crate::commands::remove_passkeys(
            &database,
            &sessions,
            &indexes,
            &email,
            &host,
            &mut closed,
        );

        let refused = refused.await.unwrap_err();
        assert!(refused.contains("the database has migrations to run"), "{refused}");
        assert!(refused.contains(&version), "{refused}");
        assert_eq!(client.query_one(live, &[]).await.unwrap().get::<_, i64>(0), 1);
        let restore = "INSERT INTO __diesel_schema_migrations (version) VALUES ($1)";
        client.execute(restore, &[&version]).await.unwrap();
        let unshown = crate::commands::remove_passkeys(
            &database,
            &sessions,
            &indexes,
            &email,
            &host,
            &mut closed,
        );
        let unshown = unshown.await.unwrap_err();
        assert!(unshown.starts_with("the passkeys were removed, and it wasn't shown"), "{unshown}");
        assert_eq!(client.query_one(live, &[]).await.unwrap().get::<_, i64>(0), 0);
        let select = "SELECT removed_on_host::text FROM admin_user_passkeys";
        let on: String = client.query_one(select, &[]).await.unwrap().get(0);
        assert_eq!(on, "serialmint-7d9f8b6c4-x2k8q");
    }

    #[tokio::test]
    async fn admin_email_lookups_fail_on_blind_index_key_mismatch() {
        let (_test_database, database, sessions, _client) = setup().await;
        create(&database, &sessions, &mut Writes(Vec::new())).await.unwrap();
        let wrong_indexes =
            blind_index::Indexes::new(&format!("{}==", "A".repeat(86)).parse().unwrap());
        let email = features::admins::Email::try_from("admin@example.com".to_owned()).unwrap();
        let host =
            database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())
                .unwrap();

        let deactivate_err = crate::commands::deactivate(
            &database,
            &sessions,
            &wrong_indexes,
            &email,
            &mut Writes(Vec::new()),
        )
        .await
        .unwrap_err();
        assert!(deactivate_err.starts_with("BLIND_INDEX_KEY:"), "{deactivate_err}");
        assert!(!deactivate_err.contains("no admin has that email"), "{deactivate_err}");

        let remove_err = crate::commands::remove_passkeys(
            &database,
            &sessions,
            &wrong_indexes,
            &email,
            &host,
            &mut Writes(Vec::new()),
        )
        .await
        .unwrap_err();
        assert!(remove_err.starts_with("BLIND_INDEX_KEY:"), "{remove_err}");
        assert!(!remove_err.contains("no admin has that email"), "{remove_err}");

        let sync_err = crate::commands::sync_permissions(
            &database,
            &sessions,
            &wrong_indexes,
            &email,
            &mut Writes(Vec::new()),
        )
        .await
        .unwrap_err();
        assert!(sync_err.starts_with("BLIND_INDEX_KEY:"), "{sync_err}");
        assert!(!sync_err.contains("no admin has that email"), "{sync_err}");
    }

    #[test]
    fn the_system_hostname_is_read_cross_platform() {
        let expected = gethostname::gethostname().into_string().unwrap();

        let host = crate::commands::current_host("admin create").unwrap();

        assert_eq!(host.to_string(), expected);
    }

    fn parse(arguments: &[&str]) -> Result<crate::commands::Command, String> {
        crate::commands::Command::parse(arguments.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn no_arguments_serve_and_each_admin_command_takes_none() {
        assert_eq!(parse(&[]), Ok(crate::commands::Command::Serve));
        assert_eq!(parse(&["doctor"]), Ok(crate::commands::Command::Doctor { json: false }));
        assert_eq!(
            parse(&["doctor", "--json"]),
            Ok(crate::commands::Command::Doctor { json: true })
        );
        assert_eq!(
            parse(&["doctor", "--help"]),
            Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Doctor))
        );
        assert_eq!(
            parse(&["doctor", "-h"]),
            Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Doctor))
        );
        assert!(parse(&["doctor", "--unknown"]).is_err());
        assert_eq!(
            parse(&["admin", "create"]),
            Ok(crate::commands::Command::AdminCreate { solo: false })
        );
        assert_eq!(
            parse(&["admin", "create", "--solo"]),
            Ok(crate::commands::Command::AdminCreate { solo: true })
        );
        assert_eq!(
            parse(&["admin", "deactivate"]),
            Ok(crate::commands::Command::AdminDeactivate { yes: false })
        );
        assert_eq!(
            parse(&["admin", "deactivate", "--yes"]),
            Ok(crate::commands::Command::AdminDeactivate { yes: true })
        );
        assert_eq!(
            parse(&["admin", "remove-passkeys"]),
            Ok(crate::commands::Command::AdminRemovePasskeys { yes: false })
        );
        assert_eq!(
            parse(&["admin", "remove-passkeys", "--yes"]),
            Ok(crate::commands::Command::AdminRemovePasskeys { yes: true })
        );
        assert_eq!(
            parse(&["admin", "sync-permissions"]),
            Ok(crate::commands::Command::AdminSyncPermissions { yes: false })
        );
        assert_eq!(
            parse(&["admin", "sync-permissions", "--yes"]),
            Ok(crate::commands::Command::AdminSyncPermissions { yes: true })
        );
        assert!(matches!(
            parse(&["admin", "whoami"]),
            Ok(crate::commands::Command::AdminClient(_))
        ));
    }

    #[test]
    fn help_and_version_flags_are_accepted_globally_and_per_subcommand() {
        for flag in ["-h", "--help"] {
            assert_eq!(
                parse(&[flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Root))
            );
            assert_eq!(
                parse(&["doctor", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Doctor))
            );
            assert_eq!(
                parse(&["doctor", "--json", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Doctor))
            );
            assert_eq!(
                parse(&["doctor", flag, "--json"]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Doctor))
            );
            assert_eq!(
                parse(&["admin", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Admin))
            );
            assert_eq!(
                parse(&["admin", "--endpoint", "https://mint.example.com:443", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Admin))
            );
            assert_eq!(
                parse(&["admin", "create", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminCreate))
            );
            assert_eq!(
                parse(&["admin", "create", "--solo", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminCreate))
            );
            assert_eq!(
                parse(&["admin", "create", flag, "--solo"]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminCreate))
            );
            assert_eq!(
                parse(&["admin", "create", "--extra", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminCreate))
            );
            assert_eq!(
                parse(&["admin", "create", flag, "--extra"]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminCreate))
            );
            assert_eq!(
                parse(&["admin", "deactivate", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminDeactivate))
            );
            assert_eq!(
                parse(&["admin", "deactivate", "--yes", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminDeactivate))
            );
            assert_eq!(
                parse(&["admin", "deactivate", flag, "--yes"]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminDeactivate))
            );
            assert_eq!(
                parse(&["admin", "deactivate", "--extra", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminDeactivate))
            );
            assert_eq!(
                parse(&["admin", "deactivate", flag, "--extra"]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminDeactivate))
            );
            assert_eq!(
                parse(&["admin", "remove-passkeys", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminRemovePasskeys))
            );
            assert_eq!(
                parse(&["admin", "remove-passkeys", "--yes", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminRemovePasskeys))
            );
            assert_eq!(
                parse(&["admin", "remove-passkeys", flag, "--yes"]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminRemovePasskeys))
            );
            assert_eq!(
                parse(&["admin", "sync-permissions", flag]),
                Ok(crate::commands::Command::Help(
                    crate::commands::HelpTopic::AdminSyncPermissions,
                ))
            );
            assert_eq!(
                parse(&["admin", "sync-permissions", "--yes", flag]),
                Ok(crate::commands::Command::Help(
                    crate::commands::HelpTopic::AdminSyncPermissions,
                ))
            );
            assert_eq!(
                parse(&["admin", "sync-permissions", flag, "--yes"]),
                Ok(crate::commands::Command::Help(
                    crate::commands::HelpTopic::AdminSyncPermissions,
                ))
            );
            for (args, expected) in [
                (&["admin", "sign-in", flag][..], crate::commands::HelpTopic::AdminSignIn),
                (&["admin", "sign-out", flag], crate::commands::HelpTopic::AdminSignOut),
                (
                    &["admin", "change-password", flag],
                    crate::commands::HelpTopic::AdminChangePassword,
                ),
                (&["admin", "whoami", flag], crate::commands::HelpTopic::AdminWhoAmI),
                (&["admin", "list", flag], crate::commands::HelpTopic::AdminList),
                (&["admin", "list", "--active-only", flag], crate::commands::HelpTopic::AdminList),
                (&["admin", "totp", flag], crate::commands::HelpTopic::AdminTotp),
                (&["admin", "totp", "enrol", flag], crate::commands::HelpTopic::AdminTotp),
                (&["admin", "permissions", flag], crate::commands::HelpTopic::AdminPermissions),
                (
                    &["admin", "permissions", "list", flag],
                    crate::commands::HelpTopic::AdminPermissionsList,
                ),
                (
                    &["admin", "permissions", "grant", flag],
                    crate::commands::HelpTopic::AdminPermissionsGrant,
                ),
                (
                    &["admin", "permissions", "revoke", flag],
                    crate::commands::HelpTopic::AdminPermissionsRevoke,
                ),
                (
                    &["admin", "permissions", "methods", flag],
                    crate::commands::HelpTopic::AdminPermissionsMethods,
                ),
                (&["admin", "mcp-tokens", flag], crate::commands::HelpTopic::AdminMcpTokens),
                (
                    &["admin", "mcp-tokens", "list", flag],
                    crate::commands::HelpTopic::AdminMcpTokensList,
                ),
                (
                    &["admin", "mcp-tokens", "create", flag],
                    crate::commands::HelpTopic::AdminMcpTokensCreate,
                ),
                (
                    &["admin", "mcp-tokens", "revoke", flag],
                    crate::commands::HelpTopic::AdminMcpTokensRevoke,
                ),
                (&["admin", "crons", flag], crate::commands::HelpTopic::AdminCrons),
                (&["admin", "crons", "list", flag], crate::commands::HelpTopic::AdminCrons),
                (&["admin", "keysets", flag], crate::commands::HelpTopic::AdminKeysets),
                (&["admin", "keysets", "list", flag], crate::commands::HelpTopic::AdminKeysetsList),
                (
                    &["admin", "keysets", "rotate", flag],
                    crate::commands::HelpTopic::AdminKeysetsRotate,
                ),
                (&["admin", "logs", flag], crate::commands::HelpTopic::AdminLogs),
                (&["admin", "logs", "list", flag], crate::commands::HelpTopic::AdminLogsList),
                (&["admin", "melts", flag], crate::commands::HelpTopic::AdminMelts),
                (
                    &["admin", "melts", "list-pending", flag],
                    crate::commands::HelpTopic::AdminMeltsListPending,
                ),
                (
                    &["admin", "melts", "reconcile", flag],
                    crate::commands::HelpTopic::AdminMeltsReconcile,
                ),
                (&["admin", "messages", flag], crate::commands::HelpTopic::AdminMessages),
                (
                    &["admin", "messages", "list-dead", flag],
                    crate::commands::HelpTopic::AdminMessagesListDead,
                ),
                (
                    &["admin", "messages", "revive", flag],
                    crate::commands::HelpTopic::AdminMessagesRevive,
                ),
                (
                    &["admin", "messages", "dismiss", flag],
                    crate::commands::HelpTopic::AdminMessagesDismiss,
                ),
                (&["admin", "solvency", flag], crate::commands::HelpTopic::AdminSolvency),
                (&["admin", "activity", flag], crate::commands::HelpTopic::AdminActivity),
                (&["admin", "controls", flag], crate::commands::HelpTopic::AdminControls),
                (&["admin", "controls", "get", flag], crate::commands::HelpTopic::AdminControlsGet),
                (&["admin", "controls", "set", flag], crate::commands::HelpTopic::AdminControlsSet),
                (
                    &["admin", "--endpoint", "mint.internal:50052", "logs", flag],
                    crate::commands::HelpTopic::AdminLogs,
                ),
                (
                    &["admin", "--endpoint", "mint.internal:50052", flag],
                    crate::commands::HelpTopic::Admin,
                ),
                (
                    &["admin", "--endpoint", "mint.internal:50052", "create", flag],
                    crate::commands::HelpTopic::AdminCreate,
                ),
                (
                    &["admin", "create", "--endpoint", "mint.internal:50052", flag],
                    crate::commands::HelpTopic::AdminCreate,
                ),
                (
                    &["admin", "--session-file", "/tmp/session.token", "deactivate", flag],
                    crate::commands::HelpTopic::AdminDeactivate,
                ),
                (
                    &["admin", "--ca-cert", "/tmp/ca.pem", "remove-passkeys", flag],
                    crate::commands::HelpTopic::AdminRemovePasskeys,
                ),
                (
                    &["admin", "--endpoint", "mint.internal:50052", "sync-permissions", flag],
                    crate::commands::HelpTopic::AdminSyncPermissions,
                ),
            ] {
                assert_eq!(parse(args), Ok(crate::commands::Command::Help(expected)), "{args:?}");
            }
        }
        for flag in ["-V", "--version"] {
            assert_eq!(parse(&[flag]), Ok(crate::commands::Command::Version));
        }
        assert_eq!(
            crate::commands::version_text(),
            format!("serialmint {}\n", env!("CARGO_PKG_VERSION"))
        );
        for topic in crate::commands::HelpTopic::ALL {
            assert!(crate::commands::help_text(topic).contains("Usage:"), "{topic:?}");
            let command = topic.help_command();
            let mut parts = command.split_whitespace();
            assert_eq!(parts.next(), Some("serialmint"), "{topic:?}: {command}");
            let args: Vec<&str> = parts.collect();
            assert_eq!(
                parse(&args),
                Ok(crate::commands::Command::Help(topic)),
                "{topic:?}: {command}"
            );
        }
        for topic in [crate::commands::HelpTopic::Root, crate::commands::HelpTopic::Admin] {
            let text = crate::commands::help_text(topic);
            for expected in [
                "--solo",
                "--endpoint",
                "--session-file",
                "--ca-cert",
                "sync-permissions",
                "sign-in",
                "sign-out",
                "change-password",
                "whoami",
                "list",
                "totp",
                "permissions",
                "crons",
                "keysets",
                "logs",
                "melts",
                "messages",
                "solvency",
                "activity",
                "controls",
            ] {
                assert!(text.contains(expected), "{topic:?} missing {expected}");
            }
            assert!(
                text.contains("  List, revive, or dismiss dead outbox messages\n"),
                "{topic:?}:\n{text}"
            );
        }
        for topic in [
            crate::commands::HelpTopic::AdminDeactivate,
            crate::commands::HelpTopic::AdminRemovePasskeys,
            crate::commands::HelpTopic::AdminSyncPermissions,
            crate::commands::HelpTopic::AdminControlsSet,
            crate::commands::HelpTopic::AdminCrons,
            crate::commands::HelpTopic::AdminKeysetsRotate,
            crate::commands::HelpTopic::AdminMeltsReconcile,
            crate::commands::HelpTopic::AdminMessagesRevive,
            crate::commands::HelpTopic::AdminMessagesDismiss,
        ] {
            let text = crate::commands::help_text(topic);
            assert!(text.contains("--yes"), "{topic:?} missing --yes");
        }
        assert!(
            crate::commands::help_text(crate::commands::HelpTopic::AdminDeactivate)
                .contains("permanently reserves")
        );
        assert!(
            crate::commands::help_text(crate::commands::HelpTopic::AdminCrons)
                .contains("requires confirmation")
        );
        assert!(
            crate::commands::help_text(crate::commands::HelpTopic::AdminMessages)
                .contains("requires confirmation")
        );
        assert!(
            crate::commands::help_text(crate::commands::HelpTopic::AdminMessagesRevive)
                .contains("payment attempt")
        );
        assert!(
            crate::commands::help_text(crate::commands::HelpTopic::AdminMessagesDismiss)
                .contains("--reason")
        );
        assert!(
            crate::commands::help_text(crate::commands::HelpTopic::AdminKeysetsRotate)
                .contains("--expected-active-keyset-id")
        );
        let crons_help = crate::commands::help_text(crate::commands::HelpTopic::AdminCrons);
        let (_, keys) = crons_help.split_once("\nKeys:\n").unwrap();
        let (keys, _) = keys.split_once("\n\n").unwrap();
        let mut keys: Vec<&str> =
            keys.lines().map(|line| line.split_whitespace().next().unwrap()).collect();
        let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS).unwrap();
        let mut scheduled: Vec<&str> =
            schedule.crons().iter().map(|cron| cron.key().get()).collect();
        keys.sort_unstable();
        scheduled.sort_unstable();
        assert_eq!(keys, scheduled);
        assert!(crons_help.contains("serialmint admin crons list` for the keys"));
        let logs_help = crate::commands::help_text(crate::commands::HelpTopic::AdminLogs);
        for token in ["--before", "--order", "--method", "--mutations-only", "--json"] {
            assert!(logs_help.contains(token), "missing {token} in:\n{logs_help}");
        }
        for topic in [
            crate::commands::HelpTopic::AdminWhoAmI,
            crate::commands::HelpTopic::AdminList,
            crate::commands::HelpTopic::AdminPermissionsList,
            crate::commands::HelpTopic::AdminMcpTokensList,
            crate::commands::HelpTopic::AdminMcpTokensCreate,
            crate::commands::HelpTopic::AdminMcpTokensRevoke,
            crate::commands::HelpTopic::AdminCrons,
            crate::commands::HelpTopic::AdminKeysetsList,
            crate::commands::HelpTopic::AdminLogs,
            crate::commands::HelpTopic::AdminLogsList,
            crate::commands::HelpTopic::AdminMeltsListPending,
            crate::commands::HelpTopic::AdminMessagesListDead,
            crate::commands::HelpTopic::AdminSolvency,
            crate::commands::HelpTopic::AdminActivity,
            crate::commands::HelpTopic::AdminPermissionsGrant,
            crate::commands::HelpTopic::AdminPermissionsRevoke,
            crate::commands::HelpTopic::AdminKeysetsRotate,
            crate::commands::HelpTopic::AdminMeltsReconcile,
            crate::commands::HelpTopic::AdminMessagesRevive,
            crate::commands::HelpTopic::AdminMessagesDismiss,
        ] {
            let text = crate::commands::help_text(topic);
            assert!(text.contains("--json"), "{topic:?} missing --json in:\n{text}");
        }
        let melts_help =
            crate::commands::help_text(crate::commands::HelpTopic::AdminMeltsListPending);
        assert!(
            melts_help.contains("--after <seconds>:<nanos>:<id>"),
            "missing single-token --after in:\n{melts_help}"
        );
        let solvency_help = crate::commands::help_text(crate::commands::HelpTopic::AdminSolvency);
        assert!(
            solvency_help.contains("Exits 0 only when solvent with zero ledger anomalies"),
            "missing exit code note in:\n{solvency_help}"
        );
        let permissions_help =
            crate::commands::help_text(crate::commands::HelpTopic::AdminPermissions);
        assert!(
            permissions_help.contains("methods"),
            "missing methods subcommand in:\n{permissions_help}"
        );
        let permissions_list_help =
            crate::commands::help_text(crate::commands::HelpTopic::AdminPermissionsList);
        assert!(
            permissions_list_help.contains("--status <all|live|past>"),
            "missing --status option in:\n{permissions_list_help}"
        );
        for topic in [
            crate::commands::HelpTopic::AdminPermissionsGrant,
            crate::commands::HelpTopic::AdminPermissionsRevoke,
        ] {
            let text = crate::commands::help_text(topic);
            assert!(text.contains("ListKeysets"), "{topic:?} missing short example:\n{text}");
            assert!(
                text.contains("/serialmint.admin.v1.AdminService/ListKeysets"),
                "{topic:?} missing full path example:\n{text}"
            );
            assert!(
                text.contains("serialmint admin permissions methods"),
                "{topic:?} missing methods command hint:\n{text}"
            );
            for method in database::queries::admin_user_permissions::PermissionMethod::ALL {
                assert!(
                    text.contains(method.name()),
                    "{topic:?} missing {}:\n{text}",
                    method.name()
                );
            }
        }
        let methods_text = crate::commands::permission_methods_text();
        let listed: Vec<&str> = methods_text.lines().collect();
        let expected: Vec<&str> = database::queries::admin_user_permissions::PermissionMethod::ALL
            .into_iter()
            .map(database::queries::admin_user_permissions::PermissionMethod::name)
            .collect();
        assert_eq!(listed, expected);
        assert_eq!(
            parse(&["admin", "permissions", "methods"]),
            Ok(crate::commands::Command::AdminPermissionsMethods)
        );
    }

    #[test]
    fn invalid_arguments_are_refused_with_targeted_errors_and_scoped_help_hints() {
        let cases: &[(&[&str], &[&str], &[&str])] = &[
            (&["serve"], &["unknown command 'serve'", "serialmint --help"], &[]),
            (&["Admin", "create"], &["unknown command 'Admin'", "serialmint --help"], &[]),
            (&["other", "whoami"], &["unknown command 'other'", "serialmint --help"], &[]),
            (&["other", "list", "--help"], &["unknown command 'other'", "serialmint --help"], &[]),
            (
                &["other", "create", "--solo", "--help"],
                &["unknown command 'other'", "serialmint --help"],
                &[],
            ),
            (&["--unknown"], &["unrecognized option '--unknown'", "serialmint --help"], &[]),
            (&["--help", "extra"], &["--help: takes no extra arguments", "serialmint --help"], &[]),
            (
                &["--version", "extra"],
                &["--version: takes no extra arguments", "serialmint --help"],
                &[],
            ),
            (
                &["doctor", "--verbose"],
                &["doctor: unrecognized option '--verbose'", "serialmint doctor --help"],
                &[],
            ),
            (
                &["doctor", "extra"],
                &["doctor: unexpected argument 'extra'", "serialmint doctor --help"],
                &[],
            ),
            (
                &["doctor", "--json", "--json"],
                &["doctor: --json specified more than once", "serialmint doctor --help"],
                &[],
            ),
            (&["admin"], &["admin: missing subcommand", "serialmint admin --help"], &[]),
            (
                &["admin", "--endpoint", "127.0.0.1:50052"],
                &["admin: missing subcommand", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "--help", "extra"],
                &["admin: --help takes no extra arguments", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "-h", "extra"],
                &["admin: -h takes no extra arguments", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "--version"],
                &["admin: unrecognized option '--version'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "delete"],
                &["admin: unknown subcommand 'delete'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "melt"],
                &["admin: unknown subcommand 'melt'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "Deactivate"],
                &["admin: unknown subcommand 'Deactivate'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "remove_passkeys"],
                &["admin: unknown subcommand 'remove_passkeys'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "other", "--help"],
                &["admin: unknown subcommand 'other'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "other", "--solo", "--help"],
                &["admin: unknown subcommand 'other'", "serialmint admin --help"],
                &[],
            ),
            (
                &["admin", "create", "admin@example.com"],
                &["admin create", "stdin", "serialmint admin create --help"],
                &["admin@example.com"],
            ),
            (
                &["admin", "create", "a@b", "c@d"],
                &["admin create", "stdin", "serialmint admin create --help"],
                &["a@b", "c@d"],
            ),
            (
                &["admin", "create", "--solo", "--solo"],
                &[
                    "admin create: --solo specified more than once",
                    "serialmint admin create --help",
                ],
                &[],
            ),
            (
                &["admin", "create", "--version"],
                &[
                    "admin create: unrecognized option '--version'",
                    "serialmint admin create --help",
                ],
                &[],
            ),
            (
                &["admin", "create", "--solo", "--extra"],
                &["admin create: unrecognized option '--extra'", "serialmint admin create --help"],
                &[],
            ),
            (
                &["admin", "create", "--extra", "--solo"],
                &["admin create: unrecognized option '--extra'", "serialmint admin create --help"],
                &[],
            ),
            (
                &["admin", "create", "--solo", "--version"],
                &[
                    "admin create: unrecognized option '--version'",
                    "serialmint admin create --help",
                ],
                &[],
            ),
            (
                &["admin", "deactivate", "admin@example.com"],
                &["admin deactivate", "stdin", "serialmint admin deactivate --help"],
                &["admin@example.com"],
            ),
            (
                &["admin", "deactivate", "--yes", "--yes"],
                &[
                    "admin deactivate: --yes specified more than once",
                    "serialmint admin deactivate --help",
                ],
                &[],
            ),
            (
                &["admin", "deactivate", "--yes", "--extra"],
                &[
                    "admin deactivate: unrecognized option '--extra'",
                    "serialmint admin deactivate --help",
                ],
                &[],
            ),
            (
                &["admin", "deactivate", "--extra", "--yes"],
                &[
                    "admin deactivate: unrecognized option '--extra'",
                    "serialmint admin deactivate --help",
                ],
                &[],
            ),
            (
                &["admin", "remove-passkeys", "admin@example.com"],
                &["admin remove-passkeys", "stdin", "serialmint admin remove-passkeys --help"],
                &["admin@example.com"],
            ),
            (
                &["admin", "remove-passkeys", "--yes", "--extra"],
                &[
                    "admin remove-passkeys: unrecognized option '--extra'",
                    "serialmint admin remove-passkeys --help",
                ],
                &[],
            ),
            (
                &["admin", "sync-permissions", "admin@example.com"],
                &["admin sync-permissions", "stdin", "serialmint admin sync-permissions --help"],
                &["admin@example.com"],
            ),
            (
                &["admin", "sync-permissions", "--yes", "--extra"],
                &[
                    "admin sync-permissions: unrecognized option '--extra'",
                    "serialmint admin sync-permissions --help",
                ],
                &[],
            ),
            (
                &["admin", "--endpoint", "127.0.0.1:50052", "create"],
                &[
                    "admin create: direct-database commands do not accept remote gRPC flags",
                    "serialmint admin create --help",
                ],
                &[],
            ),
            (
                &["admin", "--session-file", "/tmp/session.token", "deactivate"],
                &[
                    "admin deactivate: direct-database commands do not accept remote gRPC flags",
                    "serialmint admin deactivate --help",
                ],
                &[],
            ),
            (
                &["admin", "--ca-cert", "/tmp/ca.pem", "remove-passkeys"],
                &[
                    "admin remove-passkeys: direct-database commands do not accept \
                     remote gRPC flags",
                    "serialmint admin remove-passkeys --help",
                ],
                &[],
            ),
            (
                &["admin", "--endpoint", "127.0.0.1:50052", "sync-permissions"],
                &[
                    "admin sync-permissions: direct-database commands do not accept \
                     remote gRPC flags",
                    "serialmint admin sync-permissions --help",
                ],
                &[],
            ),
            (
                &["admin", "create", "--endpoint", "127.0.0.1:50052"],
                &[
                    "admin create: direct-database commands do not accept remote gRPC flags",
                    "serialmint admin create --help",
                ],
                &[],
            ),
            (
                &["admin", "deactivate", "--session-file", "/tmp/session.token"],
                &[
                    "admin deactivate: direct-database commands do not accept remote gRPC flags",
                    "serialmint admin deactivate --help",
                ],
                &[],
            ),
            (
                &["admin", "remove-passkeys", "--ca-cert", "/tmp/ca.pem"],
                &[
                    "admin remove-passkeys: direct-database commands do not accept \
                     remote gRPC flags",
                    "serialmint admin remove-passkeys --help",
                ],
                &[],
            ),
        ];
        for (arguments, expected_parts, forbidden_parts) in cases {
            let error = parse(arguments).unwrap_err();
            for part in *expected_parts {
                assert!(error.contains(part), "{arguments:?}: missing {part:?} in:\n{error}");
            }
            for part in *forbidden_parts {
                assert!(
                    !error.contains(part),
                    "{arguments:?}: unexpectedly contained {part:?} in:\n{error}"
                );
            }
        }
        let dirty = "bad\n\r\x1b[2J\u{2028}\u{202e}\u{2066}\u{2069}x";
        let dirty_flag = format!("--{dirty}");
        for arguments in [
            vec![dirty],
            vec![dirty_flag.as_str()],
            vec!["doctor", dirty],
            vec!["doctor", dirty_flag.as_str()],
            vec!["admin", dirty],
            vec!["admin", dirty_flag.as_str()],
            vec!["admin", "create", dirty_flag.as_str()],
        ] {
            let error = parse(&arguments).unwrap_err();
            assert_eq!(error.lines().count(), 2, "{arguments:?}: {error:?}");
            assert!(!error.contains('\r'), "{arguments:?}: {error:?}");
            assert!(!error.contains('\x1b'), "{arguments:?}: {error:?}");
            assert!(!error.contains('\u{2028}'), "{arguments:?}: {error:?}");
            assert!(!error.contains('\u{202e}'), "{arguments:?}: {error:?}");
            assert!(!error.contains('\u{2066}'), "{arguments:?}: {error:?}");
            assert!(!error.contains('\u{2069}'), "{arguments:?}: {error:?}");
            assert!(error.contains("\\n"), "{arguments:?}: {error:?}");
        }
        let quoted = parse(&[r#"a'b"c\d"#]).unwrap_err();
        assert!(quoted.starts_with(r#"unknown command 'a'b"c\d'"#), "{quoted:?}");
    }

    fn read_email(input: &[u8]) -> Result<String, String> {
        crate::commands::read_email(input).map(|email| email.as_str().to_owned())
    }

    #[test]
    fn the_email_is_the_first_line_of_stdin_without_its_line_ending() {
        let longest = format!("{}@b", "a".repeat(features::admins::EMAIL_BYTES_MAX - "@b".len()));
        for input in [
            "admin@example.com\n",
            "admin@example.com\r\n",
            "admin@example.com",
            "admin@example.com\nc@d\n",
            "admin@example.com\r\nc@d\r\n",
        ] {
            assert_eq!(read_email(input.as_bytes()), Ok("admin@example.com".to_owned()));
        }
        for ending in ["", "\n", "\r\n"] {
            let input = format!("{longest}{ending}");
            assert_eq!(read_email(input.as_bytes()), Ok(longest.clone()), "{ending:?}");
        }
    }

    #[test]
    fn stdin_with_no_email_or_one_that_isnt_one_is_refused_without_it() {
        let longer =
            format!("{}@b", "a".repeat(features::admins::EMAIL_BYTES_MAX + 1 - "@b".len()));
        let longer_crlf = format!("{longer}\r\n");
        let too_long = format!("an email is at most {} bytes", features::admins::EMAIL_BYTES_MAX);
        let refused = [
            (&b""[..], crate::commands::NO_EMAIL.to_owned()),
            (b"\n", crate::commands::NO_EMAIL.to_owned()),
            (b"\r\n", crate::commands::NO_EMAIL.to_owned()),
            (
                b"someone at example.com\n",
                "an email is of printable ASCII, with no space".to_owned(),
            ),
            (
                b"admin\r@example.com\r\n",
                "an email is of printable ASCII, with no space".to_owned(),
            ),
            (
                b"admin@example.com\r\r\n",
                "an email is of printable ASCII, with no space".to_owned(),
            ),
            (
                b"admin\xff@example.com\n",
                "an email is of printable ASCII, with no space".to_owned(),
            ),
            (longer.as_bytes(), too_long.clone()),
            (longer_crlf.as_bytes(), too_long),
        ];
        for (input, said) in refused {
            let refused = read_email(input).unwrap_err();
            assert!(refused.ends_with(&said), "{input:?}: {refused}");
            assert!(!refused.contains("example.com"), "{input:?}: {refused}");
        }
        let endless = "a".repeat(10 * features::admins::EMAIL_BYTES_MAX);
        let mut endless = std::io::Cursor::new(endless.as_bytes());
        let refused = crate::commands::read_email(&mut endless).unwrap_err();
        assert!(refused.ends_with("bytes"), "{refused}");
        let read = usize::try_from(endless.position()).unwrap();
        assert_eq!(read, features::admins::EMAIL_BYTES_MAX + 2);
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_that_isnt_utf_8_is_refused() {
        use std::os::unix::ffi::OsStringExt as _;

        let arguments =
            [std::ffi::OsString::from("admin"), std::ffi::OsString::from_vec(vec![0xff])];
        assert_eq!(
            crate::commands::Command::parse(arguments),
            Err(crate::commands::parse_error(
                "argument is not valid UTF-8",
                crate::commands::HelpTopic::Root,
            ))
        );
    }

    #[test]
    fn local_admin_confirmation_handles_interactive_piped_and_yes_modes() {
        for (command, blast_radius, expected_fragment) in [
            (
                "admin deactivate",
                crate::commands::DEACTIVATE_BLAST_RADIUS,
                "permanently reserves the email",
            ),
            (
                "admin remove-passkeys",
                crate::commands::REMOVE_PASSKEYS_BLAST_RADIUS,
                "removes all live passkeys",
            ),
            (
                "admin sync-permissions",
                crate::commands::SYNC_PERMISSIONS_BLAST_RADIUS,
                "permanently grants every missing",
            ),
        ] {
            let mut piped_input = std::io::Cursor::new(b"admin@example.com\n".as_slice());
            let mut piped_prompt = Vec::new();
            let refused = crate::commands::read_and_confirm_email(
                command,
                false,
                false,
                &mut piped_input,
                &mut piped_prompt,
                blast_radius,
            )
            .unwrap_err();
            assert!(refused.contains("--yes"), "{command}: {refused}");
            assert_eq!(piped_input.position(), 0);
            assert!(piped_prompt.is_empty(), "{command}: unexpected prompt on piped refusal");

            let mut yes_input = std::io::Cursor::new(b"admin@example.com\n".as_slice());
            let mut yes_prompt = Vec::new();
            let email = crate::commands::read_and_confirm_email(
                command,
                true,
                false,
                &mut yes_input,
                &mut yes_prompt,
                blast_radius,
            )
            .unwrap();
            assert_eq!(email.as_str(), "admin@example.com");
            assert!(yes_prompt.is_empty(), "{command}: unexpected prompt with --yes");

            let mut tty_yes_input = std::io::Cursor::new(b"admin@example.com\n".as_slice());
            let mut tty_yes_prompt = Vec::new();
            let email = crate::commands::read_and_confirm_email(
                command,
                true,
                true,
                &mut tty_yes_input,
                &mut tty_yes_prompt,
                blast_radius,
            )
            .unwrap();
            assert_eq!(email.as_str(), "admin@example.com");
            assert_eq!(String::from_utf8(tty_yes_prompt).unwrap(), "Admin email: ", "{command}");

            for reply in [b"admin@example.com\nyes\n".as_slice(), b"admin@example.com\r\nyes\r\n"] {
                let mut tty_input = std::io::Cursor::new(reply);
                let mut tty_prompt = Vec::new();
                let email = crate::commands::read_and_confirm_email(
                    command,
                    false,
                    true,
                    &mut tty_input,
                    &mut tty_prompt,
                    blast_radius,
                )
                .unwrap();
                assert_eq!(email.as_str(), "admin@example.com");
                let shown = String::from_utf8(tty_prompt).unwrap();
                let confirmation = format!("Admin email: {command} for admin@example.com: ");
                assert!(shown.starts_with(&confirmation), "{shown}");
                assert!(shown.contains(expected_fragment), "{shown}");
                assert!(shown.contains("Type yes to confirm"), "{shown}");
            }

            for bad_reply in [
                b"admin@example.com\nno\n".as_slice(),
                b"admin@example.com\nYES\n",
                b"admin@example.com\ny\n",
                b"admin@example.com\nyes \n",
                b"admin@example.com\n",
            ] {
                let mut tty_input = std::io::Cursor::new(bad_reply);
                let mut tty_prompt = Vec::new();
                let aborted = crate::commands::read_and_confirm_email(
                    command,
                    false,
                    true,
                    &mut tty_input,
                    &mut tty_prompt,
                    blast_radius,
                )
                .unwrap_err();
                assert_eq!(aborted, format!("{command}: aborted"), "{bad_reply:?}");
            }
        }
    }

    #[tokio::test]
    async fn sync_permissions_checks_migrations_grants_missing_idempotently_and_handles_states() {
        let (_test_database, database, sessions, client) = setup().await;
        create(&database, &sessions, &mut Writes(Vec::new())).await.unwrap();
        let indexes = blind_index::testing::indexes();
        let email = features::admins::Email::try_from("admin@example.com".to_owned()).unwrap();

        let latest = "DELETE FROM __diesel_schema_migrations
                      WHERE version = (SELECT max(version) FROM __diesel_schema_migrations)
                      RETURNING version";
        let version: String = client.query_one(latest, &[]).await.unwrap().get(0);
        let mut out = Vec::new();
        let pending =
            crate::commands::sync_permissions(&database, &sessions, &indexes, &email, &mut out)
                .await
                .unwrap_err();
        assert!(pending.contains("the database has migrations to run"), "{pending}");
        let restore = "INSERT INTO __diesel_schema_migrations (version) VALUES ($1)";
        client.execute(restore, &[&version]).await.unwrap();

        let missing = features::admins::Email::try_from("other@example.com".to_owned()).unwrap();
        let not_found =
            crate::commands::sync_permissions(&database, &sessions, &indexes, &missing, &mut out)
                .await
                .unwrap_err();
        assert_eq!(not_found, "admin sync-permissions: no admin has that email");

        crate::commands::sync_permissions(&database, &sessions, &indexes, &email, &mut out)
            .await
            .unwrap();
        let first_out = String::from_utf8(out).unwrap();
        assert!(first_out.contains("public id: "), "{first_out}");
        assert!(first_out.contains("granted: "), "{first_out}");
        assert!(first_out.contains("ListAdmins"), "{first_out}");

        let mut second_out = Vec::new();
        crate::commands::sync_permissions(&database, &sessions, &indexes, &email, &mut second_out)
            .await
            .unwrap();
        let second_out = String::from_utf8(second_out).unwrap();
        assert!(second_out.contains("granted: nothing"), "{second_out}");

        client.execute("UPDATE admin_users SET deactivated_at = now()", &[]).await.unwrap();
        let mut third_out = Vec::new();
        let deactivated = crate::commands::sync_permissions(
            &database,
            &sessions,
            &indexes,
            &email,
            &mut third_out,
        )
        .await
        .unwrap_err();
        assert_eq!(deactivated, "admin sync-permissions: the admin of that email is deactivated");
    }

    #[test]
    fn admin_output_reports_a_failed_flush_after_a_successful_write() {
        let mut out = std::io::BufWriter::with_capacity(64, Closed);
        let error =
            crate::commands::write_admin_output(&mut out, "the admin was deactivated", |out| {
                std::io::Write::write_all(out, b"deactivated\n")?;
                assert_eq!(out.buffer(), b"deactivated\n");
                Ok(())
            })
            .unwrap_err();
        assert!(error.starts_with("the admin was deactivated, and it wasn't shown: "), "{error}");
    }

    #[tokio::test]
    async fn admin_remove_passkeys_checks_stdin_and_hostname_before_opening_database() {
        let steps = std::cell::RefCell::new(Vec::new());
        let run = async |input: &[u8], hostname: &str| {
            crate::commands::run_admin_email_command(
                "admin remove-passkeys",
                |command| {
                    steps.borrow_mut().push("email");
                    crate::commands::read_email(input)
                        .map_err(|error| format!("{command}: {error}"))
                },
                |command| {
                    steps.borrow_mut().push("host");
                    database::queries::admin_users::Host::try_from(hostname.to_owned())
                        .map_err(|error| format!("{command}: hostname: {error}"))
                },
                async |email, host| {
                    steps.borrow_mut().push("database");
                    assert_eq!(email.as_str(), "admin@example.com");
                    assert_eq!(&**host, hostname);
                    Ok(())
                },
            )
            .await
        };

        let bad_stdin = run(b"", "serialmint-1").await.unwrap_err();
        assert_eq!(bad_stdin, "admin remove-passkeys: read no email from stdin");
        assert_eq!(steps.take(), ["email"]);

        let bad_host = run(b"admin@example.com\n", "").await.unwrap_err();
        assert_eq!(bad_host, "admin remove-passkeys: hostname: a hostname is empty");
        assert_eq!(steps.take(), ["email", "host"]);

        run(b"admin@example.com\n", "serialmint-1").await.unwrap();
        assert_eq!(steps.take(), ["email", "host", "database"]);
    }
}
