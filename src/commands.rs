use std::io::BufRead as _;
use std::io::Write as _;

const USAGE: &str = "usage: serialmint, to serve, serialmint doctor [--json], \
                     serialmint admin create [--solo], serialmint admin deactivate, \
                     serialmint admin remove-passkeys, serialmint admin sync-permissions, or \
                     serialmint admin <sign-in|sign-out|change-password|whoami|list|totp|\
                     permissions|crons|keysets|logs|melts|messages|solvency>";

const ROOT_HELP: &str = "\
serialmint - Bolt11 Cashu mint

Usage:
  serialmint
  serialmint [OPTIONS]
  serialmint doctor [--json]
  serialmint admin [OPTIONS] <SUBCOMMAND>

Commands:
  doctor                  Run read-only preflight checks without binding ports
  admin create [--solo]   Create an admin user (reads email from stdin)
  admin deactivate        Deactivate an admin user (reads email from stdin)
  admin remove-passkeys   Remove live passkeys for an admin (reads email from stdin)
  admin sync-permissions  Grant all missing permissions to an admin (reads email from stdin)
  admin sign-in           Sign in via admin gRPC and save a session token
  admin sign-out          Sign out and remove the saved session token
  admin change-password   Change the signed-in admin password
  admin whoami            Print the signed-in admin public id
  admin list              List admins and their email addresses (requires ListAdmins)
  admin totp              Enrol, confirm, or remove TOTP
  admin permissions       List, grant, or revoke admin permissions
  admin crons             List, enable, or disable scheduled crons
  admin keysets           List or rotate Cashu keysets
  admin logs              List admin audit logs
  admin melts             List pending melts, reconcile by ID, or resolve by digest
  admin messages          List or revive dead outbox messages
  admin solvency          Show liabilities, reserves and ledger anomalies (requires GetSolvency)

Admin Client Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to admin session token file

Options:
  -h, --help              Print help
  -V, --version           Print version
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
Manage serialmint admin users and operate the mint via admin gRPC

Usage:
  serialmint admin [OPTIONS] <SUBCOMMAND>

Direct-Database Commands:
  create [--solo]   Create an admin user (DATABASE_URL, BLIND_INDEX_KEY, CIPHER_KEY_*)
  deactivate        Deactivate an admin user (DATABASE_URL, BLIND_INDEX_KEY)
  remove-passkeys   Remove live passkeys (DATABASE_URL, BLIND_INDEX_KEY)
  sync-permissions  Grant missing permissions (DATABASE_URL, BLIND_INDEX_KEY)

gRPC Operator Commands:
  sign-in           Sign in and save a session token
  sign-out          Sign out and remove the saved session token
  change-password   Change the signed-in admin password
  whoami            Show the signed-in admin's public id and any required password change
  list              List admins and their email addresses (requires ListAdmins)
  totp              Manage TOTP (enrol, confirm, remove)
  permissions       Manage admin permissions (list, grant, revoke)
  crons             Manage scheduled crons (list, enable, disable)
  keysets           Manage Cashu keysets (list, rotate)
  logs              List admin audit logs (list)
  melts             List pending melts or reconcile by ID or resolve by digest
  messages          Manage dead outbox messages (list-dead, revive)
  solvency          Show liabilities, reserves and ledger anomalies (requires GetSolvency)

Options (gRPC Operator Commands):
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help

Use a trusted loopback address or an encrypted tunnel. Admin gRPC uses plaintext HTTP.
Session file defaults, in order of preference:
  SERIALMINT_ADMIN_SESSION
  $XDG_RUNTIME_DIR/serialmint-admin.token
  $HOME/.config/serialmint/admin.token
";

const ADMIN_CREATE_HELP: &str = "\
Create an admin user and print its generated password once

Usage:
  serialmint admin create [--solo]

Reads the admin email from the first line of stdin.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY, CIPHER_KEY_SENSITIVE,
CIPHER_KEY_REGULAR, CIPHER_KEY_TOTP, CIPHER_KEY_ADMIN_LOG.

Options:
  --solo      Grant all admin permissions at creation (only when no active granter exists)
  -h, --help  Print help
";

const ADMIN_DEACTIVATE_HELP: &str = "\
Deactivate an admin user and end all active sessions

Usage:
  serialmint admin deactivate

Reads the admin email from the first line of stdin.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY.

Options:
  -h, --help  Print help
";

const ADMIN_REMOVE_PASSKEYS_HELP: &str = "\
Remove all live passkeys for an admin user and end active sessions

Usage:
  serialmint admin remove-passkeys

Reads the admin email from the first line of stdin.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY.

Options:
  -h, --help  Print help
";

const ADMIN_SYNC_PERMISSIONS_HELP: &str = "\
Grant every missing admin permission to an active admin user

New grants never expire. This restores revoked and expired permissions.
Existing grants keep their expiry. Run only for an admin who should have full access.

Usage:
  serialmint admin sync-permissions

Reads the admin email from the first line of stdin.
Required environment variables: DATABASE_URL, BLIND_INDEX_KEY.

Options:
  -h, --help  Print help
";

const ADMIN_SIGN_IN_HELP: &str = "\
Sign in to the admin gRPC service and save the session token

Usage:
  serialmint admin sign-in <email> [OPTIONS]

Prompts for password and optional TOTP or recovery code on stderr/stdin.

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to save the session token
  -h, --help              Print help
";

const ADMIN_SIGN_OUT_HELP: &str = "\
Sign out of the admin gRPC service and remove the local session token

Usage:
  serialmint admin sign-out [OPTIONS]

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_CHANGE_PASSWORD_HELP: &str = "\
Change the signed-in admin's password

Usage:
  serialmint admin change-password [OPTIONS]

Prompts for current password, new password, confirmation, and optional second factor.

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_WHOAMI_HELP: &str = "\
Print the signed-in admin's public id and any required password change

Usage:
  serialmint admin whoami [OPTIONS]

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_LIST_HELP: &str = "\
List admin public ids, email addresses, creation times and deactivation status

Usage:
  serialmint admin list [--after <id>] [--active-only] [OPTIONS]

Requires a signed-in session with a changed password and the ListAdmins permission.

Options:
  --after <id>            Continue from the previous page's next_after value
  --active-only           Exclude deactivated admins
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_TOTP_HELP: &str = "\
Manage TOTP two-factor authentication for the signed-in admin

Usage:
  serialmint admin totp <enrol|confirm|remove> [OPTIONS]

Subcommands:
  enrol     Begin TOTP enrolment and print the otpauth URI
  confirm   Confirm TOTP enrolment and print recovery codes
  remove    Remove TOTP from the signed-in admin (requires step-up)

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_PERMISSIONS_HELP: &str = "\
List, grant, or revoke admin permissions

Usage:
  serialmint admin permissions list <public_id> [--after <id>] [OPTIONS]
  serialmint admin permissions grant <public_id> <method> [--expires-at <ts> | --never] [OPTIONS]
  serialmint admin permissions revoke <public_id> <method> [OPTIONS]

Use the full RPC path for <method>, for example /serialmint.admin.v1.AdminService/ListKeysets.
An expiry must be in the future and at most 8760 hours from the grant.

Options:
  --after <id>            Pagination cursor for list
  --expires-at <ts>       Grant expiry as RFC3339 UTC (YYYY-MM-DDTHH:MM:SSZ) or unix seconds
  --never                 Grant permission without expiration (default)
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_CRONS_HELP: &str = "\
List, enable, or disable scheduled crons

Usage:
  serialmint admin crons list [OPTIONS]
  serialmint admin crons enable <key> [OPTIONS]
  serialmint admin crons disable <key> [OPTIONS]

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_KEYSETS_HELP: &str = "\
List or rotate Cashu keysets

Usage:
  serialmint admin keysets list [OPTIONS]
  serialmint admin keysets rotate --input-fee <ppk> [--unit sat] [OPTIONS]

Options:
  --input-fee <ppk>       Required input fee in parts per thousand (0..=100000)
  --unit <unit>           Keyset unit (only sat is supported)
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_LOGS_HELP: &str = "\
List admin audit logs with decoded request summaries or the body size in bytes

Usage:
  serialmint admin logs list [--before <id> | --after <id>] [--order <asc|desc>] \\
    [--page-size <n>] [--method <name>] [--admin <public_id>] [--code <status>] \\
    [--since <ts>] [--until <ts>] [--mutations-only] [OPTIONS]

Options:
  --before <id>           Return logs before this positive log id (desc order)
  --after <id>            Return logs after this positive log id (asc order)
  --order <asc|desc>      Log sort order (default: desc, or asc with --after)
  --page-size <n>         Number of logs per page (1..=100)
  --method <name>         Filter by RPC name or path (repeatable)
  --admin <public_id>     Filter by admin public UUIDv7
  --code <status>         Filter by gRPC status name or 0..=16 (repeatable)
  --since <ts>            Lower bound UTC timestamp or unix seconds
  --until <ts>            Upper bound UTC timestamp or unix seconds
  --mutations-only        Exclude read-only RPCs
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_MELTS_HELP: &str = "\
List pending melt quotes, reconcile by ID, or resolve by quote digest

Usage:
  serialmint admin melts list-pending [--after-seconds <s> [--after-nanos <ns>] --after-id <id>]
  serialmint admin melts reconcile --id <id> --pay-message-id <id> --payment-hash <hex> \\
    --reason <text> (--settle --fee-paid <sat> | --fail <dead:<n>|expired|finished>) [OPTIONS]
  serialmint admin melts resolve <quote_digest> --state-version <n> --reason <text> \\
    (--settle --fee-paid <sat> | --fail <dead:<n>|expired|finished>) [OPTIONS]

Options:
  --after-seconds <s>     Cursor pending_at unix seconds (must pair with --after-id)
  --after-nanos <ns>      Cursor pending_at nanoseconds (0..=999999999)
  --after-id <id>         Cursor positive melt id (must pair with --after-seconds)
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_MESSAGES_HELP: &str = "\
List or revive dead outbox messages

Usage:
  serialmint admin messages list-dead [--address <addr>] [--after <id>] [OPTIONS]
  serialmint admin messages revive <id> [OPTIONS]

Options:
  --address <addr>        Filter dead messages by queue address
  --after <id>            Return dead messages after this positive message id
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

const ADMIN_SOLVENCY_HELP: &str = "\
Show liabilities, reserves and ledger anomalies

Usage:
  serialmint admin solvency [OPTIONS]

Requires a signed-in session with the GetSolvency permission.

Options:
  --endpoint <host:port>  Admin gRPC endpoint (defaults to ADMIN_GRPC_SOCKET)
  --session-file <path>   Path to the session token file
  -h, --help              Print help
";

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
    AdminCrons,
    AdminKeysets,
    AdminLogs,
    AdminMelts,
    AdminMessages,
    AdminSolvency,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Serve,
    Doctor { json: bool },
    Help(HelpTopic),
    Version,
    AdminCreate { solo: bool },
    AdminDeactivate,
    AdminRemovePasskeys,
    AdminSyncPermissions,
    AdminClient(crate::admin_cli::Request),
}

pub(crate) fn is_help(flag: &str) -> bool {
    matches!(flag, "-h" | "--help")
}

fn is_version(flag: &str) -> bool {
    matches!(flag, "-V" | "--version")
}

impl Command {
    pub(crate) fn parse(
        arguments: impl IntoIterator<Item = std::ffi::OsString>,
    ) -> Result<Self, String> {
        let arguments: Vec<std::ffi::OsString> = arguments.into_iter().collect();
        let mut words = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let word = argument.into_string().map_err(|_| format!("not UTF-8: {USAGE}"))?;
            words.push(word);
        }
        match words.as_slice() {
            [] => Ok(Self::Serve),
            [flag] if is_help(flag) => Ok(Self::Help(HelpTopic::Root)),
            [flag] if is_version(flag) => Ok(Self::Version),
            [doctor] if doctor == "doctor" => Ok(Self::Doctor { json: false }),
            [doctor, flag] if doctor == "doctor" && flag == "--json" => {
                Ok(Self::Doctor { json: true })
            },
            [doctor, flag] if doctor == "doctor" && is_help(flag) => {
                Ok(Self::Help(HelpTopic::Doctor))
            },
            [admin, flag] if admin == "admin" && is_help(flag) => Ok(Self::Help(HelpTopic::Admin)),
            [admin, create] if admin == "admin" && create == "create" => {
                Ok(Self::AdminCreate { solo: false })
            },
            [admin, create, solo] if admin == "admin" && create == "create" && solo == "--solo" => {
                Ok(Self::AdminCreate { solo: true })
            },
            [admin, create, flag] if admin == "admin" && create == "create" && is_help(flag) => {
                Ok(Self::Help(HelpTopic::AdminCreate))
            },
            [admin, create, solo, flag]
                if admin == "admin" && create == "create" && solo == "--solo" && is_help(flag) =>
            {
                Ok(Self::Help(HelpTopic::AdminCreate))
            },
            [admin, deactivate] if admin == "admin" && deactivate == "deactivate" => {
                Ok(Self::AdminDeactivate)
            },
            [admin, deactivate, flag]
                if admin == "admin" && deactivate == "deactivate" && is_help(flag) =>
            {
                Ok(Self::Help(HelpTopic::AdminDeactivate))
            },
            [admin, remove] if admin == "admin" && remove == "remove-passkeys" => {
                Ok(Self::AdminRemovePasskeys)
            },
            [admin, remove, flag]
                if admin == "admin" && remove == "remove-passkeys" && is_help(flag) =>
            {
                Ok(Self::Help(HelpTopic::AdminRemovePasskeys))
            },
            [admin, sync] if admin == "admin" && sync == "sync-permissions" => {
                Ok(Self::AdminSyncPermissions)
            },
            [admin, sync, flag]
                if admin == "admin" && sync == "sync-permissions" && is_help(flag) =>
            {
                Ok(Self::Help(HelpTopic::AdminSyncPermissions))
            },
            [admin, rest @ ..] if admin == "admin" => match crate::admin_cli::parse(rest) {
                Some(Ok(crate::admin_cli::Parsed::Request(request))) => {
                    Ok(Self::AdminClient(request))
                },
                Some(Ok(crate::admin_cli::Parsed::Help(topic))) => Ok(Self::Help(topic)),
                Some(Err(error)) => Err(error),
                None => Err(USAGE.to_owned()),
            },
            _ => Err(USAGE.to_owned()),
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
        HelpTopic::AdminCrons => ADMIN_CRONS_HELP,
        HelpTopic::AdminKeysets => ADMIN_KEYSETS_HELP,
        HelpTopic::AdminLogs => ADMIN_LOGS_HELP,
        HelpTopic::AdminMelts => ADMIN_MELTS_HELP,
        HelpTopic::AdminMessages => ADMIN_MESSAGES_HELP,
        HelpTopic::AdminSolvency => ADMIN_SOLVENCY_HELP,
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

pub(crate) async fn admin_deactivate(
    settings: crate::environment::AdminSettings,
) -> Result<(), String> {
    let email = read_stdin_email("admin deactivate")?;
    let crate::environment::AdminSettings { database_url, indexes } = settings;
    with_database(database_url, async |database, sessions, out| {
        deactivate(database, sessions, &indexes, &email, out).await
    })
    .await
}

async fn deactivate(
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    indexes: &blind_index::Indexes,
    email: &features::admins::Email,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    check_migrations(sessions).await?;
    crate::keys::check_blind_index(database, indexes).await.map_err(|error| error.to_string())?;
    let pool = database.pool();
    let outcome = database::within(
        database::Budget::of(1),
        features::admin_sessions::deactivate(&pool, indexes, email),
    )
    .await;
    match outcome.map_err(|error| format!("admin deactivate: {error}"))? {
        features::admin_sessions::DeactivateOutcome::Deactivated => {
            writeln!(out, "deactivated, and every session of the admin ended")
                .and_then(|()| out.flush())
                .map_err(|error| format!("the admin was deactivated, and it wasn't shown: {error}"))
        },
        features::admin_sessions::DeactivateOutcome::NotFound => {
            Err("admin deactivate: no admin has that email".to_owned())
        },
        features::admin_sessions::DeactivateOutcome::AlreadyDeactivated => {
            Err("admin deactivate: the admin of that email is deactivated already".to_owned())
        },
    }
}

pub(crate) async fn admin_remove_passkeys(
    settings: crate::environment::AdminSettings,
) -> Result<(), String> {
    let email = read_stdin_email("admin remove-passkeys")?;
    let crate::environment::AdminSettings { database_url, indexes } = settings;
    let host = current_host("admin remove-passkeys")?;
    with_database(database_url, async |database, sessions, out| {
        remove_passkeys(database, sessions, &indexes, &email, &host, out).await
    })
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
    check_migrations(sessions).await?;
    crate::keys::check_blind_index(database, indexes).await.map_err(|error| error.to_string())?;
    let pool = database.pool();
    let outcome = database::within(
        database::Budget::of(1),
        features::admin_passkeys::remove_all(&pool, indexes, email, host),
    );
    match outcome.await.map_err(|error| format!("admin remove-passkeys: {error}"))? {
        features::admin_passkeys::RemoveAllOutcome::Removed(removed) => {
            writeln!(out, "removed {removed} passkeys, and the admin's session ended")
                .and_then(|()| out.flush())
                .map_err(|error| format!("the passkeys were removed, and it wasn't shown: {error}"))
        },
        features::admin_passkeys::RemoveAllOutcome::NotFound => {
            Err("admin remove-passkeys: no admin has that email".to_owned())
        },
        features::admin_passkeys::RemoveAllOutcome::Deactivated => {
            Err("admin remove-passkeys: the admin of that email is deactivated".to_owned())
        },
        features::admin_passkeys::RemoveAllOutcome::NoPasskey => {
            Err("admin remove-passkeys: the admin of that email has no live passkey".to_owned())
        },
    }
}

pub(crate) async fn admin_sync_permissions(
    settings: crate::environment::AdminSettings,
) -> Result<(), String> {
    let email = read_stdin_email("admin sync-permissions")?;
    let crate::environment::AdminSettings { database_url, indexes } = settings;
    with_database(database_url, async |database, sessions, out| {
        sync_permissions(database, sessions, &indexes, &email, out).await
    })
    .await
}

async fn sync_permissions(
    database: &database_runtime::Database,
    sessions: &database_runtime::Sessions,
    indexes: &blind_index::Indexes,
    email: &features::admins::Email,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    check_migrations(sessions).await?;
    crate::keys::check_blind_index(database, indexes).await.map_err(|error| error.to_string())?;
    let pool = database.pool();
    let outcome = database::within(
        database::Budget::of(1),
        features::admins::sync_permissions(&pool, indexes, email),
    )
    .await;
    match outcome.map_err(|error| format!("admin sync-permissions: {error}"))? {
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
            writeln!(out, "public id: {}", *public_id)
                .and_then(|()| writeln!(out, "granted: {granted}"))
                .and_then(|()| out.flush())
                .map_err(|error| {
                    format!("the permissions were synced, and it wasn't shown: {error}")
                })
        },
        features::admins::SyncPermissionsOutcome::NotFound => {
            Err("admin sync-permissions: no admin has that email".to_owned())
        },
        features::admins::SyncPermissionsOutcome::Deactivated => {
            Err("admin sync-permissions: the admin of that email is deactivated".to_owned())
        },
    }
}

fn read_stdin_email(command: &str) -> Result<features::admins::Email, String> {
    read_email(std::io::stdin().lock()).map_err(|error| format!("{command}: {error}"))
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

const NO_EMAIL: &str = "read no email from stdin";

fn read_email(input: impl std::io::BufRead) -> Result<features::admins::Email, String> {
    let line_bytes_max = features::admins::EMAIL_BYTES_MAX + 1;
    let limit = u64::try_from(line_bytes_max)
        .unwrap_or_else(|error| unreachable!("an email's line is a few bytes: {error}"));
    let mut line = Vec::with_capacity(line_bytes_max);
    input.take(limit).read_until(b'\n', &mut line).map_err(|error| format!("stdin: {error}"))?;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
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
        assert_eq!(parse(&["admin", "deactivate"]), Ok(crate::commands::Command::AdminDeactivate));
        assert_eq!(
            parse(&["admin", "remove-passkeys"]),
            Ok(crate::commands::Command::AdminRemovePasskeys)
        );
        assert_eq!(
            parse(&["admin", "sync-permissions"]),
            Ok(crate::commands::Command::AdminSyncPermissions)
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
                parse(&["admin", flag]),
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
                parse(&["admin", "deactivate", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminDeactivate))
            );
            assert_eq!(
                parse(&["admin", "remove-passkeys", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminRemovePasskeys))
            );
            assert_eq!(
                parse(&["admin", "sync-permissions", flag]),
                Ok(crate::commands::Command::Help(
                    crate::commands::HelpTopic::AdminSyncPermissions,
                ))
            );
            for (subcommand, topic) in [
                ("sign-in", crate::commands::HelpTopic::AdminSignIn),
                ("sign-out", crate::commands::HelpTopic::AdminSignOut),
                ("change-password", crate::commands::HelpTopic::AdminChangePassword),
                ("whoami", crate::commands::HelpTopic::AdminWhoAmI),
                ("list", crate::commands::HelpTopic::AdminList),
                ("totp", crate::commands::HelpTopic::AdminTotp),
                ("permissions", crate::commands::HelpTopic::AdminPermissions),
                ("crons", crate::commands::HelpTopic::AdminCrons),
                ("keysets", crate::commands::HelpTopic::AdminKeysets),
                ("logs", crate::commands::HelpTopic::AdminLogs),
                ("melts", crate::commands::HelpTopic::AdminMelts),
                ("messages", crate::commands::HelpTopic::AdminMessages),
                ("solvency", crate::commands::HelpTopic::AdminSolvency),
            ] {
                assert_eq!(
                    parse(&["admin", subcommand, flag]),
                    Ok(crate::commands::Command::Help(topic)),
                    "{subcommand} {flag}"
                );
            }
            assert_eq!(
                parse(&["admin", "logs", "list", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminLogs))
            );
            assert_eq!(
                parse(&["admin", "--endpoint", "mint.internal:50052", "logs", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::AdminLogs))
            );
            assert_eq!(
                parse(&["admin", "--endpoint", "mint.internal:50052", flag]),
                Ok(crate::commands::Command::Help(crate::commands::HelpTopic::Admin))
            );
        }
        for flag in ["-V", "--version"] {
            assert_eq!(parse(&[flag]), Ok(crate::commands::Command::Version));
        }
        assert_eq!(
            crate::commands::version_text(),
            format!("serialmint {}\n", env!("CARGO_PKG_VERSION"))
        );
        for topic in [
            crate::commands::HelpTopic::Root,
            crate::commands::HelpTopic::Admin,
            crate::commands::HelpTopic::AdminCreate,
            crate::commands::HelpTopic::AdminDeactivate,
            crate::commands::HelpTopic::AdminRemovePasskeys,
            crate::commands::HelpTopic::AdminSyncPermissions,
            crate::commands::HelpTopic::AdminSignIn,
            crate::commands::HelpTopic::AdminSignOut,
            crate::commands::HelpTopic::AdminChangePassword,
            crate::commands::HelpTopic::AdminWhoAmI,
            crate::commands::HelpTopic::AdminList,
            crate::commands::HelpTopic::AdminTotp,
            crate::commands::HelpTopic::AdminPermissions,
            crate::commands::HelpTopic::AdminCrons,
            crate::commands::HelpTopic::AdminKeysets,
            crate::commands::HelpTopic::AdminLogs,
            crate::commands::HelpTopic::AdminMelts,
            crate::commands::HelpTopic::AdminMessages,
            crate::commands::HelpTopic::AdminSolvency,
        ] {
            assert!(crate::commands::help_text(topic).contains("Usage:"), "{topic:?}");
        }
        for help in [
            crate::commands::help_text(crate::commands::HelpTopic::Root),
            crate::commands::help_text(crate::commands::HelpTopic::Admin),
        ] {
            for token in [
                "--solo",
                "--endpoint",
                "--session-file",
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
            ] {
                assert!(help.contains(token), "missing {token} in:\n{help}");
            }
        }
        let logs_help = crate::commands::help_text(crate::commands::HelpTopic::AdminLogs);
        for token in ["--before", "--order", "--method", "--mutations-only"] {
            assert!(logs_help.contains(token), "missing {token} in:\n{logs_help}");
        }
    }

    #[test]
    fn any_other_arguments_are_refused_with_the_usage() {
        let refused = [
            &["serve"][..],
            &["admin"],
            &["other", "whoami"],
            &["other", "list", "--help"],
            &["admin", "other", "--help"],
            &["admin", "create", "admin@example.com"],
            &["admin", "create", "a@b", "c@d"],
            &["admin", "delete"],
            &["admin", "deactivate", "admin@example.com"],
            &["admin", "remove-passkeys", "admin@example.com"],
            &["admin", "sync-permissions", "admin@example.com"],
            &["admin", "remove_passkeys"],
            &["Admin", "create"],
            &["admin", "Deactivate"],
            &["admin", "--version"],
            &["admin", "create", "--version"],
            &["other", "create", "--solo", "--help"],
            &["admin", "other", "--solo", "--help"],
            &["admin", "create", "--other", "--help"],
            &["admin", "create", "--solo", "--version"],
        ];
        for arguments in refused {
            assert_eq!(parse(arguments), Err(crate::commands::USAGE.to_owned()), "{arguments:?}");
        }
    }

    fn read_email(input: &[u8]) -> Result<String, String> {
        crate::commands::read_email(input).map(|email| email.as_str().to_owned())
    }

    #[test]
    fn the_email_is_the_first_line_of_stdin_without_its_line_ending() {
        let longest = format!("{}@b", "a".repeat(features::admins::EMAIL_BYTES_MAX - "@b".len()));
        for input in ["admin@example.com\n", "admin@example.com", "admin@example.com\nc@d\n"] {
            assert_eq!(read_email(input.as_bytes()), Ok("admin@example.com".to_owned()));
        }
        assert_eq!(read_email(format!("{longest}\n").as_bytes()), Ok(longest));
    }

    #[test]
    fn stdin_with_no_email_or_one_that_isnt_one_is_refused_without_it() {
        let longer =
            format!("{}@b", "a".repeat(features::admins::EMAIL_BYTES_MAX + 1 - "@b".len()));
        let refused = [
            (&b""[..], crate::commands::NO_EMAIL.to_owned()),
            (b"\n", crate::commands::NO_EMAIL.to_owned()),
            (
                b"someone at example.com\n",
                "an email is of printable ASCII, with no space".to_owned(),
            ),
            (b"admin@example.com\r\n", "an email is of printable ASCII, with no space".to_owned()),
            (
                b"admin\xff@example.com\n",
                "an email is of printable ASCII, with no space".to_owned(),
            ),
            (
                longer.as_bytes(),
                format!("an email is at most {} bytes", features::admins::EMAIL_BYTES_MAX),
            ),
        ];
        for (input, said) in refused {
            let refused = read_email(input).unwrap_err();
            assert!(refused.ends_with(&said), "{input:?}: {refused}");
            assert!(!refused.contains("example.com"), "{input:?}: {refused}");
        }
        let endless = "a".repeat(10 * features::admins::EMAIL_BYTES_MAX);
        let refused = read_email(endless.as_bytes()).unwrap_err();
        assert!(refused.ends_with("bytes"), "{refused}");
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_that_isnt_utf_8_is_refused() {
        use std::os::unix::ffi::OsStringExt as _;

        let arguments =
            [std::ffi::OsString::from("admin"), std::ffi::OsString::from_vec(vec![0xff])];
        assert_eq!(
            crate::commands::Command::parse(arguments),
            Err(format!("not UTF-8: {}", crate::commands::USAGE))
        );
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
}
