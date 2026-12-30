use prost::Message as _;
use std::io::BufRead as _;
use std::io::IsTerminal as _;
use std::io::Read as _;
use std::io::Write as _;
use std::os::fd::AsFd as _;

mod retired;

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

const PROMPT_LINE_BYTES_MAX: usize = 4096;

const SESSION_TOKEN_FILE_BYTES_MAX: usize = 4096;

const CA_CERT_FILE_BYTES_MAX: usize = 1024 * 1024;

const NANOS_PER_SECOND: i32 = 1_000_000_000;

const TEMP_FILE_ATTEMPTS_MAX: u32 = 16;

const _: () = assert!(CONNECT_TIMEOUT.as_secs() <= REQUEST_TIMEOUT.as_secs());

static TEMP_FILE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
enum AdminEndpoint {
    Http(axum::http::uri::Authority),
    Https { authority: axum::http::uri::Authority, ca_cert: Option<std::path::PathBuf> },
}

impl AdminEndpoint {
    fn parse(source: EndpointSource, raw: &str) -> Result<Self, String> {
        let source = source.as_str();
        let (scheme, address) = match raw.split_once("://") {
            Some((scheme, address)) => {
                if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
                    return Err(format!("{source}: scheme must be http or https"));
                }
                (Some(scheme), address.strip_suffix('/').unwrap_or(address))
            },
            None => (None, raw),
        };
        if address.contains('@') {
            return Err(format!("{source}: expected host:port without userinfo"));
        }
        if address.contains(['/', '?', '#']) {
            return Err(format!("{source}: paths, queries and fragments are not supported"));
        }
        let invalid = || match scheme {
            Some(_) => format!("{source}: invalid HTTP or HTTPS authority"),
            None => format!("{source} {raw}: expected http:// or https:// URI or host:port"),
        };
        let authority = address
            .parse::<axum::http::uri::Authority>()
            .map_err(|error| format!("{}: {error}", invalid()))?;
        if scheme.is_none() && address.parse::<std::net::SocketAddrV6>().is_ok() {
            return Ok(Self::Http(authority));
        }
        let host = authority.host();
        if let Some(literal) = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
            literal.parse::<std::net::Ipv6Addr>().map_err(|_| invalid())?;
        } else {
            rustls::pki_types::ServerName::try_from(host).map_err(|_| invalid())?;
        }
        match &address[host.len()..] {
            "" if scheme.is_some() => {},
            suffix => {
                let port = suffix.strip_prefix(':').ok_or_else(invalid)?;
                if !port.bytes().all(|byte| byte.is_ascii_digit()) || authority.port().is_none() {
                    return Err(invalid());
                }
            },
        }
        if scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("https")) {
            Ok(Self::Https { authority, ca_cert: None })
        } else {
            Ok(Self::Http(authority))
        }
    }

    fn uri(&self) -> tonic::transport::Uri {
        let (scheme, authority) = match self {
            Self::Http(authority) => ("http", authority),
            Self::Https { authority, .. } => ("https", authority),
        };
        tonic::transport::Uri::builder()
            .scheme(scheme)
            .authority(authority.clone())
            .path_and_query("/")
            .build()
            .unwrap_or_else(|error| unreachable!("validated admin authority: {error}"))
    }
}

impl std::fmt::Display for AdminEndpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.uri(), formatter)
    }
}

impl std::str::FromStr for AdminEndpoint {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(EndpointSource::Flag, raw)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct LogsList {
    pub(crate) order: database::queries::admin_logs::Order,
    pub(crate) page_size: Option<database::queries::admin_logs::PageSize>,
    pub(crate) methods: Vec<database::queries::admin_logs::MethodName>,
    pub(crate) admin: Option<database::types::Uuidv7>,
    pub(crate) codes: Vec<database::queries::admin_logs::Code>,
    pub(crate) since: Option<prost_types::Timestamp>,
    pub(crate) until: Option<prost_types::Timestamp>,
    pub(crate) mutations_only: bool,
    pub(crate) json: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct MeltCursor {
    seconds: i64,
    nanos: i32,
    id: i64,
}

impl MeltCursor {
    fn new(seconds: i64, nanos: i32, id: i64) -> Result<Self, String> {
        if seconds < 0 {
            return Err("seconds must be non-negative".to_owned());
        }
        if !(0..NANOS_PER_SECOND).contains(&nanos) {
            return Err("nanos must be between 0 and 999999999".to_owned());
        }
        if id <= 0 {
            return Err("id must be positive".to_owned());
        }
        Ok(Self { seconds, nanos, id })
    }
}

impl std::fmt::Display for MeltCursor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}:{}:{}", self.seconds, self.nanos, self.id)
    }
}

impl std::str::FromStr for MeltCursor {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let mut parts = raw.split(':');
        let (Some(seconds), Some(nanos), Some(id), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err("expected <seconds>:<nanos>:<id>".to_owned());
        };
        Self::new(
            seconds.parse().map_err(|error| format!("seconds: {error}"))?,
            nanos.parse().map_err(|error| format!("nanos: {error}"))?,
            id.parse().map_err(|error| format!("id: {error}"))?,
        )
    }
}

impl TryFrom<&crate::proto::admin::PendingMeltCursor> for MeltCursor {
    type Error = String;

    fn try_from(cursor: &crate::proto::admin::PendingMeltCursor) -> Result<Self, Self::Error> {
        let Some(pending_at) = cursor.pending_at.as_ref() else {
            return Err("server returned next_after without pending_at".to_owned());
        };
        Self::new(pending_at.seconds, pending_at.nanos, cursor.id)
            .map_err(|error| format!("server returned invalid next_after: {error}"))
    }
}

impl From<MeltCursor> for crate::proto::admin::PendingMeltCursor {
    fn from(MeltCursor { seconds, nanos, id }: MeltCursor) -> Self {
        Self { pending_at: Some(prost_types::Timestamp { seconds, nanos }), id }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Request {
    endpoint: Option<AdminEndpoint>,
    ca_cert: Option<std::path::PathBuf>,
    pub(crate) session_file: Option<std::path::PathBuf>,
    pub(crate) operation: Operation,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Parsed {
    Request(Box<Request>),
    Help(crate::commands::HelpTopic),
    PermissionsMethods,
}

enum ParsedAction {
    Operation(Operation),
    Help(crate::commands::HelpTopic),
    PermissionsMethods,
}

impl ParsedAction {
    fn authenticated(action: Action) -> Self {
        Self::Operation(Operation::Authenticated(action))
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum MeltReconcileResolution {
    Settle { fee_paid_satoshis: database::types::NonNegativeBigint },
    Fail(features::melt::InactiveDispatch),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CronSwitch {
    Enable,
    Disable { yes: bool },
}

#[derive(Debug, PartialEq)]
pub(crate) enum Operation {
    SignIn { email: String },
    Authenticated(Action),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    SignOut,
    ChangePassword,
    WhoAmI {
        json: bool,
    },
    AdminsList {
        after: Option<database::types::AdminUserId>,
        active_only: bool,
        json: bool,
    },
    TotpEnrol,
    TotpConfirm,
    TotpRemove,
    PermissionsList {
        public_id: database::types::Uuidv7,
        after: Option<i64>,
        status: Option<database::queries::admin_user_permissions::ListStatus>,
        json: bool,
    },
    PermissionsGrant {
        public_id: database::types::Uuidv7,
        method: features::admin_permissions::Permission,
        expires_at: Option<prost_types::Timestamp>,
        json: bool,
    },
    PermissionsRevoke {
        public_id: database::types::Uuidv7,
        method: features::admin_permissions::Permission,
        json: bool,
    },
    McpTokensList {
        after: Option<database::types::Uuidv7>,
        json: bool,
    },
    McpTokensCreate {
        name: database::queries::mcp_tokens::Name,
        expires_at: prost_types::Timestamp,
        json: bool,
    },
    McpTokensRevoke {
        public_id: database::types::Uuidv7,
        yes: bool,
        json: bool,
    },
    McpCallsList(Box<McpCallsList>),
    CronsList {
        json: bool,
    },
    CronsSet {
        key: String,
        switch: CronSwitch,
        json: bool,
    },
    KeysetsList {
        json: bool,
    },
    KeysetsRotate {
        input_fee_ppk: database::queries::keysets::InputFeePartsPerThousand,
        expected_active_keyset_id: Option<database::queries::keysets::KeysetIdV2>,
        yes: bool,
        json: bool,
    },
    LogsList(Box<LogsList>),
    MeltsListPending {
        after: Option<MeltCursor>,
        json: bool,
    },
    MeltsReconcile {
        attempt: features::melt::MeltAttempt,
        reason: String,
        resolution: MeltReconcileResolution,
        yes: bool,
        json: bool,
    },
    MessagesListDead {
        address: Option<String>,
        after: Option<i64>,
        json: bool,
    },
    MessagesRevive {
        id: i64,
        yes: bool,
        json: bool,
    },
    MessagesDismiss {
        id: database::queries::outbox::MessageId,
        reason: String,
        yes: bool,
        json: bool,
    },
    Solvency {
        json: bool,
    },
    Activity {
        json: bool,
    },
    ControlsGet {
        json: bool,
    },
    ControlsSet {
        update: features::operational_controls::Update,
        yes: bool,
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlobalFlag {
    Endpoint,
    SessionFile,
    CaCert,
}

impl GlobalFlag {
    pub(crate) fn parse(flag: &str) -> Option<Self> {
        match flag {
            "--endpoint" => Some(Self::Endpoint),
            "--session-file" => Some(Self::SessionFile),
            "--ca-cert" => Some(Self::CaCert),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AdminParseError {
    MissingSubcommand,
    UnknownSubcommand(String),
    UnrecognizedOption(String),
    UnexpectedArgument(String),
    UnexpectedSecret,
    MissingArgument(&'static str),
    MissingValue { flag: String, expected: &'static str },
    Repeated(String),
    Invalid(String),
}

impl AdminParseError {
    fn unknown_subcommand(token: &str) -> Self {
        if token.starts_with('-') {
            Self::UnrecognizedOption(token.to_owned())
        } else {
            Self::UnknownSubcommand(token.to_owned())
        }
    }

    fn unexpected(token: &str) -> Self {
        if token.starts_with('-') {
            Self::UnrecognizedOption(token.to_owned())
        } else {
            Self::UnexpectedArgument(token.to_owned())
        }
    }

    fn unexpected_secret(token: &str) -> Self {
        if token.starts_with("--") {
            Self::UnrecognizedOption(option_name(token).to_owned())
        } else {
            Self::UnexpectedSecret
        }
    }
}

impl std::fmt::Display for AdminParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingSubcommand => formatter.write_str("missing subcommand"),
            Self::UnknownSubcommand(token) => write!(formatter, "unknown subcommand '{token}'"),
            Self::UnrecognizedOption(token) => write!(formatter, "unrecognized option '{token}'"),
            Self::UnexpectedArgument(token) => write!(formatter, "unexpected argument '{token}'"),
            Self::UnexpectedSecret => formatter
                .write_str("unexpected argument (not shown, as secrets are read from a prompt)"),
            Self::MissingArgument(name) => write!(formatter, "{name} is required"),
            Self::MissingValue { flag, expected } => {
                write!(formatter, "{flag} requires {expected}")
            },
            Self::Repeated(flag) => write!(formatter, "{flag} specified more than once"),
            Self::Invalid(reason) => formatter.write_str(reason),
        }
    }
}

impl From<String> for AdminParseError {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}

const COMMANDS_WITH_SHARED_HELP: [(&str, crate::commands::HelpTopic); 6] = [
    ("admin totp enrol", crate::commands::HelpTopic::AdminTotp),
    ("admin totp confirm", crate::commands::HelpTopic::AdminTotp),
    ("admin totp remove", crate::commands::HelpTopic::AdminTotp),
    ("admin crons list", crate::commands::HelpTopic::AdminCrons),
    ("admin crons enable", crate::commands::HelpTopic::AdminCrons),
    ("admin crons disable", crate::commands::HelpTopic::AdminCrons),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SubcommandContext {
    command: &'static str,
    help: crate::commands::HelpTopic,
}

impl SubcommandContext {
    fn resolve(words: &[String]) -> Self {
        let is_named = |command: &str| {
            let mut words = words.iter();
            let mut names = command.split(' ');
            names.next() == Some("admin")
                && names.all(|name| words.next().is_some_and(|word| word == name))
        };
        crate::commands::HelpTopic::ALL
            .into_iter()
            .map(|help| (help.command(), help))
            .chain(COMMANDS_WITH_SHARED_HELP)
            .filter(|(command, _)| is_named(command))
            .max_by_key(|(command, _)| command.len())
            .map_or(
                Self { command: "admin", help: crate::commands::HelpTopic::Admin },
                |(command, help)| Self { command, help },
            )
    }

    fn format(self, error: &AdminParseError) -> String {
        let message = format!("{}: {error}", self.command);
        crate::commands::parse_error(crate::commands::escape_argument(&message), self.help)
    }
}

fn option_name(token: &str) -> &str {
    token.split_once('=').map_or(token, |(name, _)| name)
}

fn contains_help(args: &[String]) -> bool {
    args.iter().any(|arg| crate::commands::is_help(arg))
}

fn take_global_value<T>(
    iter: &mut std::slice::Iter<'_, String>,
    flag: &str,
    slot: &mut Option<T>,
    expected: &'static str,
    parse: impl FnOnce(&str) -> Result<T, String>,
) -> Result<(), AdminParseError> {
    if iter.as_slice().first().is_some_and(|value| value.starts_with('-')) {
        return Err(AdminParseError::MissingValue { flag: flag.to_owned(), expected });
    }
    take_flag_value(iter, flag, slot, expected, parse)
}

fn take_path_flag(
    iter: &mut std::slice::Iter<'_, String>,
    flag: &str,
    slot: &mut Option<std::path::PathBuf>,
) -> Result<(), AdminParseError> {
    take_global_value(iter, flag, slot, "a path", |value| {
        if value.is_empty() {
            return Err(format!("{flag} must not be empty"));
        }
        Ok(std::path::PathBuf::from(value))
    })
}

pub(crate) fn parse(words: &[String]) -> Result<Parsed, String> {
    if let Some(first) = words.first() {
        assert!(
            crate::commands::LocalAdminCommand::parse(first).is_none(),
            "local admin command '{first}' must be parsed by Command::parse",
        );
    }
    let mut endpoint = None;
    let mut session_file = None;
    let mut ca_cert = None;
    let mut remote_flag = None;
    let mut refused = None;
    let mut rest = Vec::with_capacity(words.len());
    let mut iter = words.iter();
    while let Some(word) = iter.next() {
        let Some(flag) = GlobalFlag::parse(word) else {
            rest.push(word.clone());
            continue;
        };
        remote_flag.get_or_insert(word.as_str());
        let taken = match flag {
            GlobalFlag::Endpoint => take_global_value(
                &mut iter,
                word,
                &mut endpoint,
                "a URI or host:port address",
                str::parse::<AdminEndpoint>,
            ),
            GlobalFlag::SessionFile => take_path_flag(&mut iter, word, &mut session_file),
            GlobalFlag::CaCert => take_path_flag(&mut iter, word, &mut ca_cert),
        };
        if let Err(error) = taken {
            refused.get_or_insert(error);
        }
    }
    let context = SubcommandContext::resolve(&rest);
    let outcome = match refused {
        Some(error) => Err(error),
        None => parse_action(&rest, remote_flag),
    };
    let operation = match outcome.map_err(|error| context.format(&error))? {
        ParsedAction::Help(topic) => return Ok(Parsed::Help(topic)),
        ParsedAction::PermissionsMethods => return Ok(Parsed::PermissionsMethods),
        ParsedAction::Operation(operation) => operation,
    };
    Ok(Parsed::Request(Box::new(Request { endpoint, ca_cert, session_file, operation })))
}

fn parse_action(
    words: &[String],
    remote_flag: Option<&str>,
) -> Result<ParsedAction, AdminParseError> {
    let (first, tail) = words.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    let first = first.as_str();
    if crate::commands::is_help(first) {
        if tail.is_empty() {
            return Ok(ParsedAction::Help(crate::commands::HelpTopic::Admin));
        }
        return Err(format!("{first} takes no extra arguments").into());
    }
    if let Some(local) = crate::commands::LocalAdminCommand::parse(first) {
        assert!(
            remote_flag.is_some(),
            "local admin command '{}' reached remote parser without remote flags",
            local.name(),
        );
        if contains_help(tail) {
            return Ok(ParsedAction::Help(local.help_topic()));
        }
        return Err(AdminParseError::Invalid(
            "direct-database commands do not accept remote gRPC flags".to_owned(),
        ));
    }
    match first {
        "sign-in" => parse_sign_in(tail),
        "sign-out" => expect_empty(
            tail,
            Action::SignOut,
            AdminParseError::unexpected,
            crate::commands::HelpTopic::AdminSignOut,
        ),
        "change-password" => expect_empty(
            tail,
            Action::ChangePassword,
            AdminParseError::unexpected_secret,
            crate::commands::HelpTopic::AdminChangePassword,
        ),
        "whoami" => parse_json_only(
            tail,
            |json| Action::WhoAmI { json },
            crate::commands::HelpTopic::AdminWhoAmI,
        ),
        "list" => parse_list_admins(tail),
        "totp" => parse_totp(tail),
        "permissions" => match (parse_permissions(tail)?, remote_flag) {
            (ParsedAction::PermissionsMethods, Some(flag)) => {
                Err(format!("offline commands do not accept remote gRPC flags like {flag}").into())
            },
            (action, _) => Ok(action),
        },
        "mcp-tokens" => parse_mcp_tokens(tail),
        "mcp-calls" => parse_mcp_calls(tail),
        "crons" => parse_crons(tail),
        "keysets" => parse_keysets(tail),
        "logs" => parse_logs(tail),
        "melts" => parse_melts(tail),
        "messages" => parse_messages(tail),
        "solvency" => parse_json_only(
            tail,
            |json| Action::Solvency { json },
            crate::commands::HelpTopic::AdminSolvency,
        ),
        "activity" => parse_json_only(
            tail,
            |json| Action::Activity { json },
            crate::commands::HelpTopic::AdminActivity,
        ),
        "controls" => parse_controls(tail),
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn parse_json_only(
    tail: &[String],
    build: impl FnOnce(bool) -> Action,
    help: crate::commands::HelpTopic,
) -> Result<ParsedAction, AdminParseError> {
    if contains_help(tail) {
        return Ok(ParsedAction::Help(help));
    }
    let json = parse_json_switch(tail)?;
    Ok(ParsedAction::authenticated(build(json)))
}

fn expect_empty(
    tail: &[String],
    action: Action,
    refuse: impl FnOnce(&str) -> AdminParseError,
    help: crate::commands::HelpTopic,
) -> Result<ParsedAction, AdminParseError> {
    if contains_help(tail) {
        return Ok(ParsedAction::Help(help));
    }
    match tail.first() {
        None => Ok(ParsedAction::authenticated(action)),
        Some(extra) => Err(refuse(extra)),
    }
}

fn parse_sign_in(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    if contains_help(tail) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminSignIn));
    }
    match tail {
        [] => Err(AdminParseError::MissingArgument("<email>")),
        [option, ..] if option.starts_with('-') => Err(AdminParseError::unexpected_secret(option)),
        [email] => Ok(ParsedAction::Operation(Operation::SignIn { email: email.clone() })),
        [_, extra, ..] => Err(AdminParseError::unexpected_secret(extra)),
    }
}

fn parse_list_admins(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    if contains_help(tail) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminList));
    }
    let mut args = tail.iter();
    let mut after = None;
    let mut active_only = false;
    let mut json = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--after" => {
                take_flag_value(&mut args, arg, &mut after, "a positive admin id", |value| {
                    let raw = parse_i64(arg, value)?;
                    database::types::AdminUserId::from_positive(raw)
                        .ok_or_else(|| format!("{arg} {raw}: must be between 1 and {}", i32::MAX))
                })?;
            },
            "--active-only" => {
                set_switch("--active-only", &mut active_only)?;
            },
            "--json" => {
                set_switch("--json", &mut json)?;
            },
            other => return Err(AdminParseError::unexpected(other)),
        }
    }
    Ok(ParsedAction::authenticated(Action::AdminsList { after, active_only, json }))
}

fn parse_totp(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    if contains_help(tail) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminTotp));
    }
    let (sub, extra) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    let action = match sub.as_str() {
        "enrol" => Action::TotpEnrol,
        "confirm" => Action::TotpConfirm,
        "remove" => Action::TotpRemove,
        other => return Err(AdminParseError::unknown_subcommand(other)),
    };
    match extra.first() {
        None => Ok(ParsedAction::authenticated(action)),
        Some(extra) => Err(AdminParseError::unexpected_secret(extra)),
    }
}

fn parse_admin_public_id(label: &str, value: &str) -> Result<database::types::Uuidv7, String> {
    let uuid =
        uuid::Uuid::try_parse(value).map_err(|_| format!("{label} {value}: is not a uuid"))?;
    database::types::Uuidv7::try_from(uuid).map_err(|error| format!("{label} {value}: {error}"))
}

fn parse_permission_method(input: &str) -> Result<features::admin_permissions::Permission, String> {
    let result = if input.starts_with('/') {
        features::admin_permissions::Permission::from_path(input)
    } else {
        match features::admin_permissions::Rpc::named(input) {
            Some(rpc) => features::admin_permissions::Permission::from_rpc(rpc)
                .ok_or(features::admin_permissions::NotAPermission::SelfService),
            None => Err(features::admin_permissions::NotAPermission::NoRpc),
        }
    };
    result.map_err(|error| match error {
        features::admin_permissions::NotAPermission::NoRpc => format!(
            "unknown permission method '{input}'; run `serialmint admin permissions methods` to \
             list grantable methods",
        ),
        features::admin_permissions::NotAPermission::SelfService => format!(
            "'{input}' is a self-service RPC and cannot be granted or revoked; run \
             `serialmint admin permissions methods` to list grantable methods",
        ),
    })
}

fn parse_permissions(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminPermissions));
    }
    match sub.as_str() {
        "list" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminPermissionsList));
            }
            let (public_id, rest) = take_positional(args, "<public_id>")?;
            let public_id = parse_admin_public_id("public_id", public_id)?;
            let mut iter = rest.iter();
            let mut after = None;
            let mut status = None;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--after" => {
                        take_flag_value(&mut iter, flag, &mut after, "a permission id", |value| {
                            parse_i64(flag, value)
                        })?;
                    },
                    "--status" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut status,
                            "all, live, or past",
                            parse_permission_status,
                        )?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            Ok(ParsedAction::authenticated(Action::PermissionsList {
                public_id,
                after,
                status,
                json,
            }))
        },
        "grant" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminPermissionsGrant));
            }
            let (public_id, rest) = take_positional(args, "<public_id>")?;
            let (method, rest) = take_positional(rest, "<method>")?;
            let public_id = parse_admin_public_id("public_id", public_id)?;
            let method = parse_permission_method(method)?;
            let mut iter = rest.iter();
            let mut expires_at = None;
            let mut never = false;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--expires-at" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut expires_at,
                            "a timestamp",
                            |value| parse_timestamp(flag, value),
                        )?;
                    },
                    "--never" => {
                        set_switch("--never", &mut never)?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            if never && expires_at.is_some() {
                return Err(AdminParseError::Invalid(
                    "--never and --expires-at cannot be used together".to_owned(),
                ));
            }
            Ok(ParsedAction::authenticated(Action::PermissionsGrant {
                public_id,
                method,
                expires_at,
                json,
            }))
        },
        "revoke" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminPermissionsRevoke));
            }
            let (public_id, rest) = take_positional(args, "<public_id>")?;
            let (method, rest) = take_positional(rest, "<method>")?;
            let public_id = parse_admin_public_id("public_id", public_id)?;
            let method = parse_permission_method(method)?;
            let json = parse_json_switch(rest)?;
            Ok(ParsedAction::authenticated(Action::PermissionsRevoke { public_id, method, json }))
        },
        "methods" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminPermissionsMethods));
            }
            match args.first() {
                None => Ok(ParsedAction::PermissionsMethods),
                Some(extra) => Err(AdminParseError::unexpected(extra)),
            }
        },
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn parse_mcp_tokens(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMcpTokens));
    }
    match sub.as_str() {
        "list" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMcpTokensList));
            }
            let mut iter = args.iter();
            let mut after = None;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--after" => {
                        take_flag_value(&mut iter, flag, &mut after, "a token's id", |value| {
                            parse_admin_public_id(flag, value)
                        })?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            Ok(ParsedAction::authenticated(Action::McpTokensList { after, json }))
        },
        "create" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMcpTokensCreate));
            }
            let (name, rest) = take_positional(args, "<name>")?;
            let name = database::queries::mcp_tokens::Name::try_from(name.to_owned())
                .map_err(|error| format!("<name>: {error}"))?;
            let mut iter = rest.iter();
            let mut expires_at = None;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--expires-at" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut expires_at,
                            "a timestamp",
                            |value| parse_timestamp(flag, value),
                        )?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            let expires_at = expires_at.ok_or(AdminParseError::MissingArgument("--expires-at"))?;
            Ok(ParsedAction::authenticated(Action::McpTokensCreate { name, expires_at, json }))
        },
        "revoke" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMcpTokensRevoke));
            }
            let (public_id, rest) = take_positional(args, "<public_id>")?;
            let public_id = parse_admin_public_id("public_id", public_id)?;
            let ConfirmationSwitches { yes, json } = parse_confirmation_switches(rest)?;
            Ok(ParsedAction::authenticated(Action::McpTokensRevoke { public_id, yes, json }))
        },
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn parse_bool_flag(flag: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{flag} {value}: expected true or false")),
    }
}

fn parse_controls(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminControls));
    }
    match sub.as_str() {
        "get" => parse_json_only(
            args,
            |json| Action::ControlsGet { json },
            crate::commands::HelpTopic::AdminControlsGet,
        ),
        "set" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminControlsSet));
            }
            let mut iter = args.iter();
            let mut mint_disabled = None;
            let mut melt_disabled = None;
            let mut set_motd = None;
            let mut clear_motd = false;
            let mut yes = false;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--mint-disabled" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut mint_disabled,
                            "true or false",
                            |value| parse_bool_flag(flag, value),
                        )?;
                    },
                    "--melt-disabled" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut melt_disabled,
                            "true or false",
                            |value| parse_bool_flag(flag, value),
                        )?;
                    },
                    "--motd" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut set_motd,
                            "a message of the day",
                            |value| {
                                value
                                    .parse::<features::info::Motd>()
                                    .map_err(|error| format!("{flag}: {error}"))
                            },
                        )?;
                    },
                    "--clear-motd" => {
                        set_switch("--clear-motd", &mut clear_motd)?;
                    },
                    "--yes" => {
                        set_switch("--yes", &mut yes)?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            if clear_motd && set_motd.is_some() {
                return Err(AdminParseError::Invalid(
                    "--motd and --clear-motd cannot be used together".to_owned(),
                ));
            }
            let motd = if clear_motd {
                features::operational_controls::MotdUpdate::Clear
            } else if let Some(motd) = set_motd {
                features::operational_controls::MotdUpdate::Set(motd)
            } else {
                features::operational_controls::MotdUpdate::Keep
            };
            let Ok(update) =
                features::operational_controls::Update::new(mint_disabled, melt_disabled, motd)
            else {
                return Err(AdminParseError::Invalid(
                    "pass at least one of --mint-disabled, --melt-disabled, --motd, or --clear-motd"
                        .to_owned(),
                ));
            };
            Ok(ParsedAction::authenticated(Action::ControlsSet { update, yes, json }))
        },
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn parse_crons(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    if contains_help(tail) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminCrons));
    }
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    match sub.as_str() {
        "list" => parse_json_only(
            args,
            |json| Action::CronsList { json },
            crate::commands::HelpTopic::AdminCrons,
        ),
        "enable" | "disable" => {
            let (key, flags) = take_positional(args, "<key>")?;
            let key = database::queries::cron_runs::KeyName::parse(key).ok_or_else(|| {
                format!(
                    "{}, not '{key}'; run `serialmint admin crons list` to list the keys",
                    handlers::grpc::admin::NOT_A_CRON_KEY,
                )
            })?;
            let (switch, json) = if sub == "disable" {
                let ConfirmationSwitches { yes, json } = parse_confirmation_switches(flags)?;
                (CronSwitch::Disable { yes }, json)
            } else {
                assert_eq!(sub, "enable");
                (CronSwitch::Enable, parse_json_switch(flags)?)
            };
            Ok(ParsedAction::authenticated(Action::CronsSet {
                key: key.as_str().to_owned(),
                switch,
                json,
            }))
        },
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn parse_active_keyset_id(
    source: &str,
    value: &str,
) -> Result<database::queries::keysets::KeysetIdV2, String> {
    let id = cashu::KeysetId::from_hex(value).map_err(|error| format!("{source}: {error}"))?;
    database::queries::keysets::KeysetIdV2::try_from(id)
        .map_err(|error| format!("{source}: {error}"))
}

fn parse_keysets(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminKeysets));
    }
    match sub.as_str() {
        "list" => parse_json_only(
            args,
            |json| Action::KeysetsList { json },
            crate::commands::HelpTopic::AdminKeysetsList,
        ),
        "rotate" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminKeysetsRotate));
            }
            let mut iter = args.iter();
            let mut unit_seen = None;
            let mut input_fee_ppk = None;
            let mut expected_active_keyset_id = None;
            let mut yes = false;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--unit" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut unit_seen,
                            "a unit (sat)",
                            |value| {
                                if value != "sat" {
                                    return Err(format!("{flag} {value}: only sat is supported"));
                                }
                                Ok(())
                            },
                        )?;
                    },
                    "--input-fee" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut input_fee_ppk,
                            "parts per thousand",
                            |value| {
                                let raw = value
                                    .parse::<u32>()
                                    .map_err(|error| format!("{flag} {value}: {error}"))?;
                                database::queries::keysets::InputFeePartsPerThousand::new(raw)
                                    .map_err(|error| format!("{flag} {value}: {error}"))
                            },
                        )?;
                    },
                    "--expected-active-keyset-id" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut expected_active_keyset_id,
                            "a v2 keyset id",
                            |value| parse_active_keyset_id(flag, value),
                        )?;
                    },
                    "--yes" => {
                        set_switch("--yes", &mut yes)?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            let input_fee_ppk = input_fee_ppk.ok_or_else(|| {
                format!(
                    "--input-fee is required (0..={})",
                    database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX,
                )
            })?;
            Ok(ParsedAction::authenticated(Action::KeysetsRotate {
                input_fee_ppk,
                expected_active_keyset_id,
                yes,
                json,
            }))
        },
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct McpCallsList {
    pub(crate) order: database::queries::mcp_calls::Order,
    pub(crate) page_size: Option<database::queries::admin_logs::PageSize>,
    pub(crate) token_id: Option<database::types::Uuidv7>,
    pub(crate) tools: Vec<database::queries::mcp_calls::ToolName>,
    pub(crate) outcomes: Vec<database::queries::mcp_calls::Outcome>,
    pub(crate) since: Option<prost_types::Timestamp>,
    pub(crate) until: Option<prost_types::Timestamp>,
    pub(crate) json: bool,
}

fn parse_mcp_call_outcome_arg(
    value: &str,
) -> Result<database::queries::mcp_calls::Outcome, String> {
    let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
    database::queries::mcp_calls::Outcome::parse(&normalized).ok_or_else(|| {
        format!(
            "--outcome {value}: must be answered, invalid_arguments, refused, forbidden, or failed"
        )
    })
}

trait PagedListCursor: Copy {
    fn from_positive(raw: i64) -> Option<Self>;

    fn as_i64(self) -> i64;
}

impl PagedListCursor for database::types::McpCallId {
    fn from_positive(raw: i64) -> Option<Self> {
        Self::from_positive(raw)
    }

    fn as_i64(self) -> i64 {
        *self
    }
}

impl PagedListCursor for database::types::AdminLogId {
    fn from_positive(raw: i64) -> Option<Self> {
        Self::from_positive(raw)
    }

    fn as_i64(self) -> i64 {
        *self
    }
}

#[derive(Clone, Copy)]
enum PagedListOrder<Id> {
    Asc { after: Option<Id> },
    Desc { before: Option<Id> },
}

impl From<database::queries::mcp_calls::Order> for PagedListOrder<database::types::McpCallId> {
    fn from(order: database::queries::mcp_calls::Order) -> Self {
        match order {
            database::queries::mcp_calls::Order::Asc { after } => Self::Asc { after },
            database::queries::mcp_calls::Order::Desc { before } => Self::Desc { before },
        }
    }
}

impl From<database::queries::admin_logs::Order> for PagedListOrder<database::types::AdminLogId> {
    fn from(order: database::queries::admin_logs::Order) -> Self {
        match order {
            database::queries::admin_logs::Order::Asc { after } => Self::Asc { after },
            database::queries::admin_logs::Order::Desc { before } => Self::Desc { before },
        }
    }
}

struct PagedListQuery<Id> {
    order: PagedListOrder<Id>,
    page_size: Option<database::queries::admin_logs::PageSize>,
    since: Option<prost_types::Timestamp>,
    until: Option<prost_types::Timestamp>,
    json: bool,
}

enum PagedListParse<Id> {
    Help(crate::commands::HelpTopic),
    List(PagedListQuery<Id>),
}

#[derive(Clone, Copy)]
struct PagedListCommand {
    parent_help: crate::commands::HelpTopic,
    list_help: crate::commands::HelpTopic,
    cursor_expected: &'static str,
}

const _: () = assert!(database::queries::admin_logs::PAGE_ROWS_MAX.get() == 100);

fn parse_paged_list<Id, F>(
    tail: &[String],
    command: PagedListCommand,
    mut parse_extra: F,
) -> Result<PagedListParse<Id>, AdminParseError>
where
    Id: PagedListCursor,
    F: FnMut(&str, &mut std::slice::Iter<'_, String>) -> Result<(), AdminParseError>,
{
    assert_ne!(command.cursor_expected, "");
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(PagedListParse::Help(command.parent_help));
    }
    if sub != "list" {
        return Err(AdminParseError::unknown_subcommand(sub));
    }
    if contains_help(args) {
        return Ok(PagedListParse::Help(command.list_help));
    }
    let mut iter = args.iter();
    let mut after = None;
    let mut before = None;
    let mut order = None;
    let mut page_size = None;
    let mut since = None;
    let mut until = None;
    let mut json = false;
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--after" | "--before" => {
                let slot = if flag == "--after" { &mut after } else { &mut before };
                take_flag_value(&mut iter, flag, slot, command.cursor_expected, |value| {
                    let raw = parse_i64(flag, value)?;
                    Id::from_positive(raw).ok_or_else(|| format!("{flag} {raw}: must be positive"))
                })?;
            },
            "--order" => {
                take_flag_value(&mut iter, flag, &mut order, "asc or desc", parse_order)?;
            },
            "--page-size" => {
                take_flag_value(
                    &mut iter,
                    flag,
                    &mut page_size,
                    "a number between 1 and 100",
                    |value| {
                        let raw = value
                            .parse::<u32>()
                            .map_err(|error| format!("{flag} {value}: {error}"))?;
                        database::queries::admin_logs::PageSize::new(raw)
                            .map_err(|error| format!("{flag} {value}: {error}"))
                    },
                )?;
            },
            "--since" | "--until" => {
                let slot = if flag == "--since" { &mut since } else { &mut until };
                take_flag_value(
                    &mut iter,
                    flag,
                    slot,
                    "a UTC timestamp or unix seconds",
                    |value| parse_log_timestamp(flag, value),
                )?;
            },
            "--json" => {
                set_switch("--json", &mut json)?;
            },
            other => parse_extra(other, &mut iter)?,
        }
    }
    let order = match (order, after, before) {
        (_, Some(_), Some(_)) => {
            return Err(AdminParseError::Invalid(
                "--after and --before cannot be used together".to_owned(),
            ));
        },
        (Some(crate::proto::admin::admin_log_order::Direction::Asc(())), _, Some(_)) => {
            return Err(AdminParseError::Invalid("--before requires --order desc".to_owned()));
        },
        (Some(crate::proto::admin::admin_log_order::Direction::Desc(())), Some(_), _) => {
            return Err(AdminParseError::Invalid(
                "--after cannot be used with --order desc".to_owned(),
            ));
        },
        (Some(crate::proto::admin::admin_log_order::Direction::Asc(())), after, None) => {
            PagedListOrder::Asc { after }
        },
        (Some(crate::proto::admin::admin_log_order::Direction::Desc(())), None, before) => {
            PagedListOrder::Desc { before }
        },
        (None, Some(after), None) => PagedListOrder::Asc { after: Some(after) },
        (None, None, before) => PagedListOrder::Desc { before },
    };
    if let (Some(since_timestamp), Some(until_timestamp)) = (since, until)
        && (since_timestamp.seconds, since_timestamp.nanos)
            > (until_timestamp.seconds, until_timestamp.nanos)
    {
        return Err(AdminParseError::Invalid("--since must not be after --until".to_owned()));
    }
    Ok(PagedListParse::List(PagedListQuery { order, page_size, since, until, json }))
}

fn parse_mcp_calls(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let mut token_id = None;
    let mut tools = Vec::new();
    let mut outcomes = Vec::new();
    let command = PagedListCommand {
        parent_help: crate::commands::HelpTopic::AdminMcpCalls,
        list_help: crate::commands::HelpTopic::AdminMcpCallsList,
        cursor_expected: "a positive call id",
    };
    let paged =
        match parse_paged_list::<database::types::McpCallId, _>(tail, command, |flag, iter| {
            match flag {
                "--token-id" => {
                    take_flag_value(iter, flag, &mut token_id, "an MCP token public id", |v| {
                        parse_admin_public_id(flag, v)
                    })
                },
                "--tool" => {
                    let mut tool = None;
                    take_flag_value(iter, flag, &mut tool, "an MCP tool name", |value| {
                        database::queries::mcp_calls::ToolName::parse(value)
                            .map_err(|error| format!("{flag} {value}: {error}"))
                    })?;
                    tools.extend(tool);
                    Ok(())
                },
                "--outcome" => {
                    let mut outcome = None;
                    take_flag_value(
                        iter,
                        flag,
                        &mut outcome,
                        "answered, invalid_arguments, refused, forbidden, or failed",
                        parse_mcp_call_outcome_arg,
                    )?;
                    outcomes.extend(outcome);
                    Ok(())
                },
                other => Err(AdminParseError::unexpected(other)),
            }
        })? {
            PagedListParse::Help(topic) => return Ok(ParsedAction::Help(topic)),
            PagedListParse::List(paged) => paged,
        };
    let order = match paged.order {
        PagedListOrder::Asc { after } => database::queries::mcp_calls::Order::Asc { after },
        PagedListOrder::Desc { before } => database::queries::mcp_calls::Order::Desc { before },
    };
    Ok(ParsedAction::authenticated(Action::McpCallsList(Box::new(McpCallsList {
        order,
        page_size: paged.page_size,
        token_id,
        tools,
        outcomes,
        since: paged.since,
        until: paged.until,
        json: paged.json,
    }))))
}

fn parse_logs(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let mut methods = Vec::new();
    let mut admin = None;
    let mut codes = Vec::new();
    let mut mutations_only = false;
    let command = PagedListCommand {
        parent_help: crate::commands::HelpTopic::AdminLogs,
        list_help: crate::commands::HelpTopic::AdminLogsList,
        cursor_expected: "a positive log id",
    };
    let paged =
        match parse_paged_list::<database::types::AdminLogId, _>(tail, command, |flag, iter| {
            match flag {
                "--method" => {
                    let mut method = None;
                    take_flag_value(iter, flag, &mut method, "an RPC name or path", |value| {
                        database::queries::admin_logs::MethodName::parse(value)
                            .map_err(|error| format!("{flag} {value}: {error}"))
                    })?;
                    methods.extend(method);
                    Ok(())
                },
                "--admin" => {
                    take_flag_value(iter, flag, &mut admin, "an admin public id", |value| {
                        parse_admin_public_id(flag, value)
                    })
                },
                "--code" => {
                    let mut code = None;
                    take_flag_value(
                        iter,
                        flag,
                        &mut code,
                        "a gRPC status name or number",
                        parse_grpc_code,
                    )?;
                    codes.extend(code);
                    Ok(())
                },
                "--mutations-only" => set_switch("--mutations-only", &mut mutations_only),
                other => Err(AdminParseError::unexpected(other)),
            }
        })? {
            PagedListParse::Help(topic) => return Ok(ParsedAction::Help(topic)),
            PagedListParse::List(paged) => paged,
        };
    let order = match paged.order {
        PagedListOrder::Asc { after } => database::queries::admin_logs::Order::Asc { after },
        PagedListOrder::Desc { before } => database::queries::admin_logs::Order::Desc { before },
    };
    Ok(ParsedAction::authenticated(Action::LogsList(Box::new(LogsList {
        order,
        page_size: paged.page_size,
        methods,
        admin,
        codes,
        since: paged.since,
        until: paged.until,
        mutations_only,
        json: paged.json,
    }))))
}

fn parse_log_timestamp(flag: &str, value: &str) -> Result<prost_types::Timestamp, String> {
    let timestamp = match value.split_once('.') {
        None => parse_timestamp(flag, value)?,
        Some((whole, fraction)) => {
            let digits = fraction.strip_suffix('Z').unwrap_or_default();
            if !(1..=9).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(format!("{flag} {value}: expected 1 to 9 fractional digits and Z"));
            }
            let mut timestamp = parse_timestamp(flag, &format!("{whole}Z"))?;
            timestamp.nanos = format!("{digits:0<9}")
                .parse::<i32>()
                .map_err(|error| format!("{flag} {value}: {error}"))?;
            timestamp
        },
    };
    if timestamp.seconds < -62_135_596_800 {
        return Err(format!("{flag} {value}: must be in year 1 or later"));
    }
    Ok(timestamp)
}

fn parse_order(value: &str) -> Result<crate::proto::admin::admin_log_order::Direction, String> {
    if value.eq_ignore_ascii_case("asc") {
        Ok(crate::proto::admin::admin_log_order::Direction::Asc(()))
    } else if value.eq_ignore_ascii_case("desc") {
        Ok(crate::proto::admin::admin_log_order::Direction::Desc(()))
    } else {
        Err(format!("--order {value}: expected asc or desc"))
    }
}

fn parse_permission_status(
    value: &str,
) -> Result<database::queries::admin_user_permissions::ListStatus, String> {
    if value.eq_ignore_ascii_case("all") {
        Ok(database::queries::admin_user_permissions::ListStatus::All)
    } else if value.eq_ignore_ascii_case("live") {
        Ok(database::queries::admin_user_permissions::ListStatus::Live)
    } else if value.eq_ignore_ascii_case("past") {
        Ok(database::queries::admin_user_permissions::ListStatus::Past)
    } else {
        Err(format!("--status {value}: expected all, live, or past"))
    }
}

const fn proto_permission_status(
    status: database::queries::admin_user_permissions::ListStatus,
) -> crate::proto::admin::PermissionStatus {
    let kind = match status {
        database::queries::admin_user_permissions::ListStatus::All => {
            crate::proto::admin::permission_status::Kind::All(())
        },
        database::queries::admin_user_permissions::ListStatus::Live => {
            crate::proto::admin::permission_status::Kind::Live(())
        },
        database::queries::admin_user_permissions::ListStatus::Past => {
            crate::proto::admin::permission_status::Kind::Past(())
        },
    };
    crate::proto::admin::PermissionStatus { kind: Some(kind) }
}

const GRPC_CODE_NAMES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

fn parse_grpc_code(value: &str) -> Result<database::queries::admin_logs::Code, String> {
    let number = match value.parse::<i32>() {
        Ok(number) => i16::try_from(number).ok(),
        Err(_) => GRPC_CODE_NAMES
            .iter()
            .position(|name| name.eq_ignore_ascii_case(value))
            .and_then(|index| i16::try_from(index).ok()),
    };
    number
        .and_then(|number| database::queries::admin_logs::Code::try_from(number).ok())
        .ok_or_else(|| format!("--code {value}: expected a gRPC status name or 0 to 16"))
}

fn format_grpc_code(code: Option<i32>) -> String {
    let Some(code) = code else {
        return "UNANSWERED".to_owned();
    };
    usize::try_from(code)
        .ok()
        .and_then(|index| GRPC_CODE_NAMES.get(index))
        .map_or_else(|| format!("UNKNOWN({code})"), |name| (*name).to_owned())
}

fn parse_melts(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMelts));
    }
    match sub.as_str() {
        "list-pending" => parse_melts_list_pending(args),
        "reconcile" if contains_help(args) => {
            Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMeltsReconcile))
        },
        "reconcile" => parse_melts_reconcile(args),
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn parse_melts_list_pending(args: &[String]) -> Result<ParsedAction, AdminParseError> {
    if contains_help(args) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMeltsListPending));
    }
    let mut iter = args.iter();
    let mut after_token = None;
    let mut seconds = None;
    let mut nanos = None;
    let mut id = None;
    let mut json = false;
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--after" => {
                take_flag_value(
                    &mut iter,
                    flag,
                    &mut after_token,
                    "<seconds>:<nanos>:<id>",
                    |value| {
                        value
                            .parse::<MeltCursor>()
                            .map_err(|error| format!("{flag} {value}: {error}"))
                    },
                )?;
            },
            "--after-seconds" => {
                take_flag_value(&mut iter, flag, &mut seconds, "seconds", |value| {
                    parse_i64(flag, value)
                })?;
            },
            "--after-nanos" => {
                take_flag_value(&mut iter, flag, &mut nanos, "nanoseconds", |value| {
                    value.parse::<i32>().map_err(|error| format!("{flag} {value}: {error}"))
                })?;
            },
            "--after-id" => {
                take_flag_value(&mut iter, flag, &mut id, "an id", |value| parse_i64(flag, value))?;
            },
            "--json" => {
                set_switch("--json", &mut json)?;
            },
            other => return Err(AdminParseError::unexpected(other)),
        }
    }
    let has_legacy = seconds.is_some() || nanos.is_some() || id.is_some();
    if after_token.is_some() && has_legacy {
        return Err(AdminParseError::Invalid(
            "--after cannot be combined with --after-seconds, --after-nanos or --after-id"
                .to_owned(),
        ));
    }
    let after = if let Some(cursor) = after_token {
        Some(cursor)
    } else {
        match (seconds, nanos, id) {
            (None, None, None) => None,
            (Some(seconds), nanos, Some(id)) => {
                let nanos = nanos.unwrap_or(0);
                let cursor = MeltCursor::new(seconds, nanos, id).map_err(|error| {
                    format!(
                        "--after-seconds {seconds}, --after-nanos {nanos} and --after-id {id}: \
                         {error}",
                    )
                })?;
                Some(cursor)
            },
            _ => {
                return Err(AdminParseError::Invalid(
                    "--after-seconds and --after-id must be given together".to_owned(),
                ));
            },
        }
    };
    Ok(ParsedAction::authenticated(Action::MeltsListPending { after, json }))
}

fn parse_reason(flag: &str, value: &str) -> Result<String, String> {
    let limit = handlers::grpc::admin::RECONCILE_REASON_BYTES_MAX;
    if value.trim().is_empty() {
        return Err(format!("{flag} must not be empty"));
    }
    if value.len() > limit {
        return Err(format!("{flag} must be at most {limit} bytes"));
    }
    Ok(value.to_owned())
}

const INACTIVE_DISPATCH_FORMS: &str = "dead:<revivals>, expired or finished";

fn parse_inactive_dispatch(
    flag: &str,
    value: &str,
) -> Result<features::melt::InactiveDispatch, String> {
    let dead = |revivals: &str| {
        revivals
            .parse::<u32>()
            .ok()
            .map(|revivals| features::melt::InactiveDispatch::Dead { revivals })
    };
    match value {
        "finished" => Some(features::melt::InactiveDispatch::Finished),
        "expired" => Some(features::melt::InactiveDispatch::Expired),
        value => value.strip_prefix("dead:").and_then(dead),
    }
    .ok_or_else(|| format!("{flag} {value}: expected {INACTIVE_DISPATCH_FORMS}"))
}

fn parse_melts_reconcile(args: &[String]) -> Result<ParsedAction, AdminParseError> {
    let mut iter = args.iter();
    let mut id = None;
    let mut pay_message_id = None;
    let mut payment_hash = None;
    let mut reason = None;
    let mut settle = false;
    let mut fail = None;
    let mut fee_paid = None;
    let mut yes = false;
    let mut json = false;
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--id" => {
                take_flag_value(&mut iter, flag, &mut id, "a melt quote id", |value| {
                    database::types::MeltQuoteId::from_positive(parse_i64(flag, value)?)
                        .ok_or_else(|| format!("{flag} {value}: must be positive"))
                })?;
            },
            "--pay-message-id" => {
                take_flag_value(&mut iter, flag, &mut pay_message_id, "a positive id", |value| {
                    database::queries::outbox::MessageId::parse(value)
                        .ok_or_else(|| format!("{flag} {value}: must be a positive id"))
                })?;
            },
            "--payment-hash" => {
                take_flag_value(
                    &mut iter,
                    flag,
                    &mut payment_hash,
                    "a 64-character hex hash",
                    |value| {
                        database::queries::mint_quotes::PaymentHash::from_hex(value)
                            .map_err(|error| format!("{flag} {value}: {error}"))
                    },
                )?;
            },
            "--reason" => {
                take_flag_value(
                    &mut iter,
                    flag,
                    &mut reason,
                    "a non-empty explanation",
                    |value| parse_reason(flag, value),
                )?;
            },
            "--settle" => {
                set_switch("--settle", &mut settle)?;
            },
            "--fail" => {
                take_flag_value(&mut iter, flag, &mut fail, INACTIVE_DISPATCH_FORMS, |value| {
                    parse_inactive_dispatch(flag, value)
                })?;
            },
            preimage if option_name(preimage) == "--preimage" => {
                return Err(AdminParseError::Invalid(
                    "--preimage is not accepted; enter the payment preimage at the secret prompt"
                        .to_owned(),
                ));
            },
            "--fee-paid" => {
                take_flag_value(&mut iter, flag, &mut fee_paid, "a satoshi amount", |value| {
                    database::types::NonNegativeBigint::try_from(parse_i64(flag, value)?)
                        .map_err(|error| format!("{flag} {value}: {error}"))
                })?;
            },
            "--yes" => {
                set_switch("--yes", &mut yes)?;
            },
            "--json" => {
                set_switch("--json", &mut json)?;
            },
            other => return Err(AdminParseError::unexpected_secret(other)),
        }
    }
    let attempt = features::melt::MeltAttempt {
        id: id.ok_or(AdminParseError::MissingArgument("--id"))?,
        expected_pay_message_id: pay_message_id
            .ok_or(AdminParseError::MissingArgument("--pay-message-id"))?,
        expected_payment_hash: payment_hash
            .ok_or(AdminParseError::MissingArgument("--payment-hash"))?,
    };
    let reason = reason.ok_or(AdminParseError::MissingArgument("--reason"))?;
    let resolution = match (settle, fail, fee_paid) {
        (true, None, Some(fee_paid_satoshis)) => {
            MeltReconcileResolution::Settle { fee_paid_satoshis }
        },
        (true, None, None) => {
            return Err(AdminParseError::Invalid("--settle requires --fee-paid".to_owned()));
        },
        (false, Some(state), None) => MeltReconcileResolution::Fail(state),
        (false, Some(_), Some(_)) => {
            return Err(AdminParseError::Invalid(
                "--fee-paid cannot be used with --fail".to_owned(),
            ));
        },
        (true, Some(_), _) | (false, None, _) => {
            return Err(AdminParseError::Invalid(
                "specify exactly one of --settle or --fail".to_owned(),
            ));
        },
    };
    Ok(ParsedAction::authenticated(Action::MeltsReconcile {
        attempt,
        reason,
        resolution,
        yes,
        json,
    }))
}

fn fail_resolution(
    state: features::melt::InactiveDispatch,
) -> crate::proto::admin::reconcile_stuck_melt_request::Resolution {
    match state {
        features::melt::InactiveDispatch::Dead { revivals } => {
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(
                revivals,
            )
        },
        features::melt::InactiveDispatch::Expired => {
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailExpired(())
        },
        features::melt::InactiveDispatch::Finished => {
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(())
        },
    }
}

fn parse_messages(tail: &[String]) -> Result<ParsedAction, AdminParseError> {
    let (sub, args) = tail.split_first().ok_or(AdminParseError::MissingSubcommand)?;
    if crate::commands::is_help(sub) {
        return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMessages));
    }
    match sub.as_str() {
        "list-dead" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMessagesListDead));
            }
            let mut iter = args.iter();
            let mut address = None;
            let mut after = None;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--address" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut address,
                            "a queue address",
                            |value| Ok(value.to_owned()),
                        )?;
                    },
                    "--after" => {
                        take_flag_value(&mut iter, flag, &mut after, "a message id", |value| {
                            let parsed = parse_i64(flag, value)?;
                            if parsed <= 0 {
                                return Err(format!("{flag} {value}: must be positive"));
                            }
                            Ok(parsed)
                        })?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            Ok(ParsedAction::authenticated(Action::MessagesListDead { address, after, json }))
        },
        "revive" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMessagesRevive));
            }
            let (raw_id, flags) = take_positional(args, "<id>")?;
            let id = parse_i64("id", raw_id)?;
            if id <= 0 {
                return Err(format!("id {raw_id}: must be positive").into());
            }
            let ConfirmationSwitches { yes, json } = parse_confirmation_switches(flags)?;
            Ok(ParsedAction::authenticated(Action::MessagesRevive { id, yes, json }))
        },
        "dismiss" => {
            if contains_help(args) {
                return Ok(ParsedAction::Help(crate::commands::HelpTopic::AdminMessagesDismiss));
            }
            let (raw_id, rest) = take_positional(args, "<id>")?;
            let parsed = parse_i64("id", raw_id)?;
            let id = database::types::PositiveBigint::try_from(parsed)
                .map(database::queries::outbox::MessageId::new)
                .map_err(|_| format!("id {raw_id}: must be positive"))?;
            let mut iter = rest.iter();
            let mut reason = None;
            let mut yes = false;
            let mut json = false;
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "--reason" => {
                        take_flag_value(
                            &mut iter,
                            flag,
                            &mut reason,
                            "a non-empty reason",
                            |value| parse_reason(flag, value),
                        )?;
                    },
                    "--yes" => {
                        set_switch("--yes", &mut yes)?;
                    },
                    "--json" => {
                        set_switch("--json", &mut json)?;
                    },
                    other => return Err(AdminParseError::unexpected(other)),
                }
            }
            let reason = reason.ok_or(AdminParseError::MissingArgument("--reason"))?;
            Ok(ParsedAction::authenticated(Action::MessagesDismiss { id, reason, yes, json }))
        },
        other => Err(AdminParseError::unknown_subcommand(other)),
    }
}

fn take_positional<'args>(
    args: &'args [String],
    name: &'static str,
) -> Result<(&'args str, &'args [String]), AdminParseError> {
    let (value, rest) = args.split_first().ok_or(AdminParseError::MissingArgument(name))?;
    if value.starts_with("--") {
        return Err(format!("expected {name} before '{}'", option_name(value)).into());
    }
    Ok((value, rest))
}

fn take_flag_value<T>(
    iter: &mut std::slice::Iter<'_, String>,
    flag: &str,
    slot: &mut Option<T>,
    expected: &'static str,
    parse: impl FnOnce(&str) -> Result<T, String>,
) -> Result<(), AdminParseError> {
    let value = iter.next();
    if slot.is_some() {
        return Err(AdminParseError::Repeated(flag.to_owned()));
    }
    let Some(value) = value else {
        return Err(AdminParseError::MissingValue { flag: flag.to_owned(), expected });
    };
    *slot = Some(parse(value)?);
    Ok(())
}

fn set_switch(flag: &str, slot: &mut bool) -> Result<(), AdminParseError> {
    if *slot {
        return Err(AdminParseError::Repeated(flag.to_owned()));
    }
    *slot = true;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConfirmationSwitches {
    yes: bool,
    json: bool,
}

fn parse_json_switch(args: &[String]) -> Result<bool, AdminParseError> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => {
                set_switch("--json", &mut json)?;
            },
            other => return Err(AdminParseError::unexpected(other)),
        }
    }
    assert_eq!(args.len(), usize::from(json));
    Ok(json)
}

fn parse_confirmation_switches(args: &[String]) -> Result<ConfirmationSwitches, AdminParseError> {
    let mut yes = false;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--yes" => {
                set_switch("--yes", &mut yes)?;
            },
            "--json" => {
                set_switch("--json", &mut json)?;
            },
            other => return Err(AdminParseError::unexpected(other)),
        }
    }
    assert_eq!(args.len(), usize::from(yes) + usize::from(json));
    Ok(ConfirmationSwitches { yes, json })
}

fn parse_i64(flag: &str, value: &str) -> Result<i64, String> {
    value.parse::<i64>().map_err(|error| format!("{flag} {value}: {error}"))
}

fn parse_fixed_digits<T: std::str::FromStr>(
    flag: &str,
    segment: &str,
    width: usize,
    value: &str,
    label: &str,
) -> Result<T, String> {
    if segment.len() != width || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("{flag} {value}: invalid {label}"));
    }
    segment.parse::<T>().map_err(|_| format!("{flag} {value}: invalid {label}"))
}

fn parse_timestamp(flag: &str, value: &str) -> Result<prost_types::Timestamp, String> {
    if let Ok(seconds) = value.parse::<i64>() {
        let datetime = time::OffsetDateTime::from_unix_timestamp(seconds)
            .map_err(|error| format!("{flag} {value}: {error}"))?;
        return Ok(prost_types::Timestamp { seconds: datetime.unix_timestamp(), nanos: 0 });
    }
    let trimmed = value
        .strip_suffix('Z')
        .ok_or_else(|| format!("{flag} {value}: expected YYYY-MM-DDTHH:MM:SSZ or unix seconds"))?;
    let Some((date, clock)) = trimmed.split_once('T') else {
        return Err(format!("{flag} {value}: expected YYYY-MM-DDTHH:MM:SSZ or unix seconds"));
    };
    let date_parts: Vec<&str> = date.split('-').collect();
    let time_parts: Vec<&str> = clock.split(':').collect();
    if date_parts.len() != 3 || time_parts.len() != 3 {
        return Err(format!("{flag} {value}: expected YYYY-MM-DDTHH:MM:SSZ or unix seconds"));
    }
    let year: i32 = parse_fixed_digits(flag, date_parts[0], 4, value, "year")?;
    let month_number: u8 = parse_fixed_digits(flag, date_parts[1], 2, value, "month")?;
    let month = time::Month::try_from(month_number)
        .map_err(|_| format!("{flag} {value}: invalid month"))?;
    let day: u8 = parse_fixed_digits(flag, date_parts[2], 2, value, "day")?;
    let hour: u8 = parse_fixed_digits(flag, time_parts[0], 2, value, "hour")?;
    let minute: u8 = parse_fixed_digits(flag, time_parts[1], 2, value, "minute")?;
    let second: u8 = parse_fixed_digits(flag, time_parts[2], 2, value, "second")?;
    let date = time::Date::from_calendar_date(year, month, day)
        .map_err(|error| format!("{flag} {value}: {error}"))?;
    let clock = time::Time::from_hms(hour, minute, second)
        .map_err(|error| format!("{flag} {value}: {error}"))?;
    let datetime = date.with_time(clock).assume_utc();
    Ok(prost_types::Timestamp { seconds: datetime.unix_timestamp(), nanos: 0 })
}

fn dial_socket_addr(address: std::net::SocketAddr) -> std::net::SocketAddr {
    match address {
        std::net::SocketAddr::V4(v4) if v4.ip().is_unspecified() => std::net::SocketAddr::V4(
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, v4.port()),
        ),
        std::net::SocketAddr::V6(v6) if v6.ip().is_unspecified() => {
            std::net::SocketAddr::V6(std::net::SocketAddrV6::new(
                std::net::Ipv6Addr::LOCALHOST,
                v6.port(),
                v6.flowinfo(),
                v6.scope_id(),
            ))
        },
        other => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndpointSource {
    Flag,
    EnvVar,
    AdminGrpcSocket,
}

impl EndpointSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "--endpoint",
            Self::EnvVar => "SERIALMINT_ADMIN_ENDPOINT",
            Self::AdminGrpcSocket => "ADMIN_GRPC_SOCKET",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaCertSource {
    Flag,
    EnvVar,
}

impl CaCertSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "--ca-cert",
            Self::EnvVar => "SERIALMINT_ADMIN_CA_CERT",
        }
    }
}

fn resolve_endpoint(
    cli_endpoint: Option<AdminEndpoint>,
    cli_ca_cert: Option<std::path::PathBuf>,
) -> Result<AdminEndpoint, String> {
    resolve_endpoint_with(
        cli_endpoint,
        cli_ca_cert,
        crate::environment::read_admin_endpoint,
        crate::environment::default_admin_ca_cert_path,
        crate::environment::read_admin_grpc_socket,
    )
}

fn resolve_endpoint_with(
    cli_endpoint: Option<AdminEndpoint>,
    cli_ca_cert: Option<std::path::PathBuf>,
    read_env_endpoint: impl FnOnce() -> Result<Option<String>, String>,
    read_env_ca_cert: impl FnOnce() -> Result<Option<std::path::PathBuf>, String>,
    read_admin_socket: impl FnOnce() -> Result<std::net::SocketAddr, String>,
) -> Result<AdminEndpoint, String> {
    let (mut endpoint, endpoint_source) = if let Some(endpoint) = cli_endpoint {
        (endpoint, EndpointSource::Flag)
    } else {
        let (raw, source) = match read_env_endpoint()? {
            Some(raw) => (raw, EndpointSource::EnvVar),
            None => (
                dial_socket_addr(read_admin_socket()?).to_string(),
                EndpointSource::AdminGrpcSocket,
            ),
        };
        (AdminEndpoint::parse(source, &raw)?, source)
    };
    let ca_cert = match cli_ca_cert {
        Some(path) => Some((path, CaCertSource::Flag)),
        None => read_env_ca_cert()?.map(|path| (path, CaCertSource::EnvVar)),
    };
    if let Some((path, ca_source)) = ca_cert {
        match &mut endpoint {
            AdminEndpoint::Https { ca_cert: slot, .. } => *slot = Some(path),
            AdminEndpoint::Http(_) => {
                return Err(format!(
                    "{} requires an https:// endpoint (resolved endpoint from {} uses http://)",
                    ca_source.as_str(),
                    endpoint_source.as_str(),
                ));
            },
        }
    }
    Ok(endpoint)
}

pub(crate) async fn run(request: Request) -> Result<std::process::ExitCode, String> {
    let endpoint = resolve_endpoint(request.endpoint, request.ca_cert)?;
    let session_file = match request.session_file {
        Some(path) => path,
        None => crate::environment::default_admin_session_path()?,
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut prompt = std::io::stderr();
    let interactive = stdin.is_terminal() && prompt.is_terminal();
    if stdin.is_terminal() {
        let mut signals =
            crate::shutdown::Signals::new().map_err(|error| format!("signals: {error}"))?;
        let mut io = Io { input: Input::Terminal, interactive, out: &mut out, prompt: &mut prompt };
        tokio::select! {
            biased;
            _ = signals.next() => {},
            result = run_with_io(
                &endpoint,
                &session_file,
                request.operation,
                &mut io,
            ) => return result,
        }
        writeln!(prompt).map_err(|error| format!("prompt: {error}"))?;
        Err("interrupted".to_owned())
    } else {
        let mut input = stdin.lock();
        let mut io = Io {
            input: Input::Buffered(&mut input),
            interactive,
            out: &mut out,
            prompt: &mut prompt,
        };
        run_with_io(&endpoint, &session_file, request.operation, &mut io).await
    }
}

enum Input<'io> {
    Terminal,
    Buffered(&'io mut dyn std::io::BufRead),
}

struct Io<'io> {
    input: Input<'io>,
    interactive: bool,
    out: &'io mut dyn std::io::Write,
    prompt: &'io mut dyn std::io::Write,
}

struct EchoGuard<'fd> {
    state: Option<(std::os::fd::BorrowedFd<'fd>, rustix::termios::Termios)>,
}

impl<'fd> EchoGuard<'fd> {
    fn disable_on(fd: std::os::fd::BorrowedFd<'fd>) -> Result<Self, String> {
        let original =
            rustix::termios::tcgetattr(fd).map_err(|error| format!("tcgetattr: {error}"))?;
        let mut hidden = original.clone();
        hidden.local_modes.remove(rustix::termios::LocalModes::ECHO);
        rustix::termios::tcsetattr(fd, rustix::termios::OptionalActions::Now, &hidden)
            .map_err(|error| format!("tcsetattr: {error}"))?;
        let guard = Self { state: Some((fd, original)) };
        let applied =
            rustix::termios::tcgetattr(fd).map_err(|error| format!("tcgetattr: {error}"))?;
        if applied.local_modes.contains(rustix::termios::LocalModes::ECHO) {
            return Err("terminal echo is still enabled; refusing to read secret".to_owned());
        }
        Ok(guard)
    }

    fn restore(&mut self) -> Result<(), String> {
        if let Some((fd, original)) = &self.state {
            rustix::termios::tcsetattr(fd, rustix::termios::OptionalActions::Now, original)
                .map_err(|error| format!("failed to restore terminal echo: {error}"))?;
            self.state = None;
        }
        Ok(())
    }
}

impl Drop for EchoGuard<'_> {
    fn drop(&mut self) {
        let Some((fd, _)) = &self.state else {
            return;
        };
        let mut stderr = std::io::stderr();
        if let Err(error) = rustix::termios::tcflush(fd, rustix::termios::QueueSelector::IFlush) {
            drop(writeln!(stderr, "warning: failed to discard interrupted input: {error}"));
        }
        if let Err(error) = self.restore() {
            drop(writeln!(stderr, "warning: {error}; run `stty echo` to restore terminal echo"));
        }
    }
}

fn read_bounded_line(
    input: &mut impl std::io::BufRead,
    label: &str,
) -> Result<zeroize::Zeroizing<String>, String> {
    let limit = u64::try_from(PROMPT_LINE_BYTES_MAX + 1)
        .unwrap_or_else(|_| unreachable!("PROMPT_LINE_BYTES_MAX fits in u64"));
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    let read = input
        .take(limit)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| format!("stdin: {error}"))?;
    if read == 0 {
        return Err(format!("{label}: unexpected EOF"));
    }
    if bytes.len() > PROMPT_LINE_BYTES_MAX {
        return Err(format!("{label}: input exceeds {PROMPT_LINE_BYTES_MAX} bytes"));
    }
    let raw = std::mem::take(&mut *bytes);
    let mut line = zeroize::Zeroizing::new(
        String::from_utf8(raw).map_err(|_| format!("{label}: input is not UTF-8"))?,
    );
    trim_line_ending(&mut line);
    Ok(line)
}

impl Io<'_> {
    async fn prompt_secret(&mut self, label: &str) -> Result<zeroize::Zeroizing<String>, String> {
        let stdin = std::io::stdin();
        let mut guard = match self.input {
            Input::Terminal => EchoGuard::disable_on(stdin.as_fd())?,
            Input::Buffered(_) => return self.prompt_line(label).await,
        };
        let result = self.prompt_line(label).await;
        guard.restore()?;
        writeln!(self.prompt)
            .and_then(|()| self.prompt.flush())
            .map_err(|error| format!("prompt: {error}"))?;
        result
    }

    async fn prompt_optional_secret(
        &mut self,
        label: &str,
    ) -> Result<Option<zeroize::Zeroizing<String>>, String> {
        let value = self.prompt_secret(label).await?;
        if value.is_empty() { Ok(None) } else { Ok(Some(value)) }
    }

    async fn prompt_line(&mut self, label: &str) -> Result<zeroize::Zeroizing<String>, String> {
        write!(self.prompt, "{label}: ")
            .and_then(|()| self.prompt.flush())
            .map_err(|error| format!("prompt: {error}"))?;
        match &mut self.input {
            Input::Buffered(input) => read_bounded_line(input, label),
            Input::Terminal => {
                let (sender, receiver) = tokio::sync::oneshot::channel();
                let reader_label = label.to_owned();
                std::thread::Builder::new()
                    .name("admin-prompt-read".to_owned())
                    .spawn(move || {
                        let line = read_bounded_line(&mut std::io::stdin().lock(), &reader_label);
                        drop(sender.send(line));
                    })
                    .map_err(|error| format!("{label}: {error}"))?;
                receiver.await.map_err(|_| format!("{label}: reader thread exited unexpectedly"))?
            },
        }
    }

    fn ensure_confirmable(&self, yes: bool) -> Result<(), String> {
        if yes || self.interactive {
            return Ok(());
        }
        Err("confirmation requires terminal stdin and stderr; pass --yes for non-interactive use"
            .to_owned())
    }

    fn write_stdout(
        &mut self,
        write: impl FnOnce(&mut dyn std::io::Write) -> std::io::Result<()>,
    ) -> Result<(), String> {
        write(self.out).and_then(|()| self.out.flush()).map_err(|error| format!("stdout: {error}"))
    }

    fn write_line(&mut self, line: impl std::fmt::Display) -> Result<(), String> {
        write_line(self.out, line)
    }
}

fn write_line(out: &mut dyn std::io::Write, line: impl std::fmt::Display) -> Result<(), String> {
    writeln!(out, "{line}").and_then(|()| out.flush()).map_err(|error| format!("stdout: {error}"))
}

fn trim_line_ending(line: &mut String) {
    if line.ends_with('\n') {
        line.pop();
    }
    if line.ends_with('\r') {
        line.pop();
    }
}

enum SecondFactor {
    Totp(zeroize::Zeroizing<String>),
    Recovery(zeroize::Zeroizing<String>),
    None,
}

macro_rules! second_factor_into {
    ($($target:ty),+ $(,)?) => {
        $(
            impl From<SecondFactor> for $target {
                fn from(factor: SecondFactor) -> Self {
                    match factor {
                        SecondFactor::Totp(code) => Self::TotpCode((*code).clone()),
                        SecondFactor::Recovery(code) => Self::RecoveryCode((*code).clone()),
                        SecondFactor::None => Self::None(()),
                    }
                }
            }
        )+
    };
}

second_factor_into!(
    crate::proto::admin::sign_in_request::SecondFactor,
    crate::proto::admin::change_password_request::SecondFactor,
    crate::proto::admin::password_proof::SecondFactor,
);

trait SecondFactorKind {
    fn kind(&self) -> &'static str;
}

macro_rules! second_factor_kind {
    ($($factor:ty),+ $(,)?) => {
        $(
            impl SecondFactorKind for $factor {
                fn kind(&self) -> &'static str {
                    match self {
                        Self::TotpCode(_) => "totp",
                        Self::RecoveryCode(_) => "recovery",
                        Self::None(()) => "none",
                    }
                }
            }
        )+
    };
}

second_factor_kind!(
    crate::proto::admin::sign_in_request::SecondFactor,
    crate::proto::admin::change_password_request::SecondFactor,
);

async fn prompt_second_factor(io: &mut Io<'_>) -> Result<SecondFactor, String> {
    let Some(code) =
        io.prompt_optional_secret("TOTP or recovery code (leave blank if not enrolled)").await?
    else {
        return Ok(SecondFactor::None);
    };
    if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()) {
        Ok(SecondFactor::Totp(code))
    } else {
        Ok(SecondFactor::Recovery(code))
    }
}

async fn prompt_step_up(io: &mut Io<'_>) -> Result<crate::proto::admin::StepUpProof, String> {
    let password = io.prompt_secret("Password").await?;
    let second_factor = prompt_second_factor(io).await?.into();
    Ok(crate::proto::admin::StepUpProof {
        by: Some(crate::proto::admin::step_up_proof::By::Password(
            crate::proto::admin::PasswordProof {
                password: (*password).clone(),
                second_factor: Some(second_factor),
            },
        )),
    })
}

fn read_session_token(path: &std::path::Path) -> Result<zeroize::Zeroizing<String>, String> {
    let file = std::fs::File::open(path).map_err(|error| {
        format!(
            "session file {}: {error} (run `serialmint admin sign-in <email>` first)",
            path.display()
        )
    })?;
    let limit = u64::try_from(SESSION_TOKEN_FILE_BYTES_MAX + 1)
        .unwrap_or_else(|_| unreachable!("SESSION_TOKEN_FILE_BYTES_MAX fits in u64"));
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("session file {}: {error}", path.display()))?;
    if bytes.len() > SESSION_TOKEN_FILE_BYTES_MAX {
        return Err(format!(
            "session file {} exceeds {SESSION_TOKEN_FILE_BYTES_MAX} bytes",
            path.display()
        ));
    }
    let raw = std::mem::take(&mut *bytes);
    let mut token = zeroize::Zeroizing::new(
        String::from_utf8(raw)
            .map_err(|_| format!("session file {} is not UTF-8", path.display()))?,
    );
    trim_line_ending(&mut token);
    if token.is_empty() {
        return Err(format!("session file {} is empty", path.display()));
    }
    Ok(token)
}

fn create_temp_session_file(
    dir: &std::path::Path,
) -> Result<(std::path::PathBuf, std::fs::File), String> {
    let pid = std::process::id();
    for _ in 0..TEMP_FILE_ATTEMPTS_MAX {
        let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp_path = dir.join(format!(".serialmint-admin-session.{pid}.{sequence}.tmp"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&temp_path) {
            Ok(file) => return Ok((temp_path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(error) => return Err(format!("open {}: {error}", temp_path.display())),
        }
    }
    Err(format!("create temporary session file in {}: too many collisions", dir.display()))
}

fn session_parent_dir(path: &std::path::Path) -> Option<&std::path::Path> {
    path.parent().filter(|parent| !parent.as_os_str().is_empty())
}

fn write_session_token(path: &std::path::Path, token: &str) -> Result<(), String> {
    if token.is_empty() {
        return Err("session token is empty".to_owned());
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "refusing to write session token to symlink {}",
                    path.display()
                ));
            }
            if metadata.is_dir() {
                return Err(format!("session file {} is a directory", path.display()));
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(error) => return Err(format!("stat {}: {error}", path.display())),
    }
    let dir = match session_parent_dir(path) {
        Some(parent) => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            builder
                .create(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
            parent
        },
        None => std::path::Path::new("."),
    };
    let (temp_path, mut file) = create_temp_session_file(dir)?;
    let write_outcome = file
        .write_all(token.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("write {}: {error}", path.display()));
    drop(file);
    if let Err(error) = write_outcome {
        return match std::fs::remove_file(&temp_path) {
            Ok(()) => Err(error),
            Err(cleanup) => {
                Err(format!("{error} (failed to remove {}: {cleanup})", temp_path.display()))
            },
        };
    }
    if let Err(error) = std::fs::rename(&temp_path, path) {
        let base = format!("rename {} to {}: {error}", temp_path.display(), path.display());
        return match std::fs::remove_file(&temp_path) {
            Ok(()) => Err(base),
            Err(cleanup) => {
                Err(format!("{base} (failed to remove {}: {cleanup})", temp_path.display()))
            },
        };
    }
    Ok(())
}

fn remove_session_token(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("remove {}: {error}", path.display())),
    }
}

fn bearer_metadata(
    token: &zeroize::Zeroizing<String>,
) -> Result<tonic::metadata::MetadataValue<tonic::metadata::Ascii>, String> {
    let header = zeroize::Zeroizing::new(format!("Bearer {}", token.as_str()));
    tonic::metadata::MetadataValue::try_from(header.as_str())
        .map_err(|_| "stored session token is not valid ASCII metadata".to_owned())
}

fn authorized<T>(
    message: T,
    bearer: &tonic::metadata::MetadataValue<tonic::metadata::Ascii>,
) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    request.metadata_mut().insert("authorization", bearer.clone());
    request
}

const fn status_label(code: tonic::Code) -> &'static str {
    match code {
        tonic::Code::Ok => "unexpected reply",
        tonic::Code::Cancelled => "request cancelled",
        tonic::Code::Unknown => "result unknown",
        tonic::Code::InvalidArgument => "invalid request",
        tonic::Code::DeadlineExceeded => "request timed out",
        tonic::Code::NotFound => "not found",
        tonic::Code::AlreadyExists => "already exists",
        tonic::Code::PermissionDenied => "not allowed",
        tonic::Code::ResourceExhausted => "limit reached",
        tonic::Code::FailedPrecondition => "not possible now",
        tonic::Code::Aborted => "conflict",
        tonic::Code::OutOfRange => "out of range",
        tonic::Code::Unimplemented => "not supported by this server",
        tonic::Code::Internal => "server error",
        tonic::Code::Unavailable => "server unavailable",
        tonic::Code::DataLoss => "server data lost",
        tonic::Code::Unauthenticated => "authentication failed",
    }
}

fn argument_of(rpc: features::admin_permissions::Rpc, field: &str) -> Option<&'static str> {
    match (rpc, field) {
        (_, "password") => Some("password"),
        (_, "current_password") => Some("current password"),
        (_, "new_password") => Some("new password"),
        (_, "totp_code") => Some("TOTP code"),
        (_, "recovery_code") => Some("recovery code"),
        (features::admin_permissions::Rpc::SignIn, "email") => Some("<email>"),
        (
            features::admin_permissions::Rpc::GrantPermission
            | features::admin_permissions::Rpc::RevokePermission
            | features::admin_permissions::Rpc::ListPermissions
            | features::admin_permissions::Rpc::RevokeMcpToken,
            "public_id",
        ) => Some("<public_id>"),
        (
            features::admin_permissions::Rpc::GrantPermission
            | features::admin_permissions::Rpc::RevokePermission,
            "method",
        ) => Some("<method>"),
        (
            features::admin_permissions::Rpc::GrantPermission
            | features::admin_permissions::Rpc::CreateMcpToken,
            "expires_at",
        ) => Some("--expires-at"),
        (features::admin_permissions::Rpc::CreateMcpToken, "name") => Some("<name>"),
        (
            features::admin_permissions::Rpc::ListPermissions
            | features::admin_permissions::Rpc::ListDeadMessages
            | features::admin_permissions::Rpc::ListAdminLogs
            | features::admin_permissions::Rpc::ListAdmins
            | features::admin_permissions::Rpc::ListMcpTokens
            | features::admin_permissions::Rpc::ListMcpCalls,
            "after",
        )
        | (features::admin_permissions::Rpc::ListPendingMelts, "after.id" | "after.pending_at") => {
            Some("--after")
        },
        (features::admin_permissions::Rpc::ListPermissions, "status" | "status.kind") => {
            Some("--status")
        },
        (features::admin_permissions::Rpc::SetCronEnabled, "key") => Some("<key>"),
        (features::admin_permissions::Rpc::RotateKeyset, "unit") => Some("--unit"),
        (features::admin_permissions::Rpc::RotateKeyset, "input_fee.parts_per_thousand") => {
            Some("--input-fee")
        },
        (features::admin_permissions::Rpc::RotateKeyset, "expected_active_keyset_id") => {
            Some("--expected-active-keyset-id")
        },
        (features::admin_permissions::Rpc::ReconcileStuckMelt, "id") => Some("--id"),
        (features::admin_permissions::Rpc::ReconcileStuckMelt, "expected_pay_message_id") => {
            Some("--pay-message-id")
        },
        (features::admin_permissions::Rpc::ReconcileStuckMelt, "expected_payment_hash") => {
            Some("--payment-hash")
        },
        (
            features::admin_permissions::Rpc::ReconcileStuckMelt,
            "resolution.settle.preimage" | "preimage",
        ) => Some("--preimage (secret prompt)"),
        (
            features::admin_permissions::Rpc::ReconcileStuckMelt,
            "resolution.settle.fee_paid_satoshis",
        ) => Some("--fee-paid"),
        (
            features::admin_permissions::Rpc::ReconcileStuckMelt
            | features::admin_permissions::Rpc::DismissMessage,
            "reason",
        ) => Some("--reason"),
        (features::admin_permissions::Rpc::ListDeadMessages, "address") => Some("--address"),
        (
            features::admin_permissions::Rpc::ReviveMessage
            | features::admin_permissions::Rpc::DismissMessage,
            "id",
        ) => Some("<id>"),
        (
            features::admin_permissions::Rpc::ListAdminLogs
            | features::admin_permissions::Rpc::ListMcpCalls,
            "before",
        ) => Some("--before"),
        (
            features::admin_permissions::Rpc::ListAdminLogs
            | features::admin_permissions::Rpc::ListMcpCalls,
            "page_size",
        ) => Some("--page-size"),
        (features::admin_permissions::Rpc::ListAdminLogs, "methods") => Some("--method"),
        (features::admin_permissions::Rpc::ListAdminLogs, "admin_public_id") => Some("--admin"),
        (features::admin_permissions::Rpc::ListAdminLogs, "response_codes") => Some("--code"),
        (features::admin_permissions::Rpc::ListMcpCalls, "token_public_id") => Some("--token-id"),
        (features::admin_permissions::Rpc::ListMcpCalls, "tools") => Some("--tool"),
        (features::admin_permissions::Rpc::ListMcpCalls, "outcomes") => Some("--outcome"),
        (
            features::admin_permissions::Rpc::ListAdminLogs
            | features::admin_permissions::Rpc::ListMcpCalls,
            "from",
        ) => Some("--since"),
        (
            features::admin_permissions::Rpc::ListAdminLogs
            | features::admin_permissions::Rpc::ListMcpCalls,
            "to",
        ) => Some("--until"),
        (features::admin_permissions::Rpc::SetControls, "set") => Some("--motd"),
        _ => None,
    }
}

fn without_field<'message>(message: &'message str, field: &str) -> &'message str {
    match message.split_once(": ") {
        Some((named, cause)) if field.ends_with(named) => cause,
        _ => message.strip_prefix(field).map_or(message, str::trim_start),
    }
}

const fn state_command(rpc: features::admin_permissions::Rpc) -> Option<&'static str> {
    match rpc {
        features::admin_permissions::Rpc::SetCronEnabled => Some("serialmint admin crons list"),
        features::admin_permissions::Rpc::RotateKeyset => Some("serialmint admin keysets list"),
        features::admin_permissions::Rpc::ReconcileStuckMelt => {
            Some("serialmint admin melts list-pending")
        },
        features::admin_permissions::Rpc::ReviveMessage
        | features::admin_permissions::Rpc::DismissMessage => {
            Some("serialmint admin messages list-dead")
        },
        _ => None,
    }
}

fn invalid_field_command(
    rpc: features::admin_permissions::Rpc,
    field: &str,
) -> Option<&'static str> {
    match field {
        "password" | "totp_code" | "recovery_code" | "reason" => None,
        _ => state_command(rpc),
    }
}

const fn recovery_command(
    rpc: features::admin_permissions::Rpc,
    refusal: handlers::grpc::admin::refusal::Refusal,
) -> Option<&'static str> {
    match refusal {
        handlers::grpc::admin::refusal::Refusal::NoSession => {
            Some("serialmint admin sign-in <email>")
        },
        handlers::grpc::admin::refusal::Refusal::MustChangePassword => {
            Some("serialmint admin change-password")
        },
        handlers::grpc::admin::refusal::Refusal::LockedOut
        | handlers::grpc::admin::refusal::Refusal::ChangedMeanwhile
        | handlers::grpc::admin::refusal::Refusal::TotpOff
        | handlers::grpc::admin::refusal::Refusal::GrantToOneself
        | handlers::grpc::admin::refusal::Refusal::RevokeOfOneself
        | handlers::grpc::admin::refusal::Refusal::PasskeysFull
        | handlers::grpc::admin::refusal::Refusal::NoChallenge
        | handlers::grpc::admin::refusal::Refusal::ChallengeExpired
        | handlers::grpc::admin::refusal::Refusal::PasskeyNameTaken
        | handlers::grpc::admin::refusal::Refusal::CredentialTaken
        | handlers::grpc::admin::refusal::Refusal::NoPasskey
        | handlers::grpc::admin::refusal::Refusal::NoLivePasskey
        | handlers::grpc::admin::refusal::Refusal::NoStepUpChallenge
        | handlers::grpc::admin::refusal::Refusal::StepUpExpired
        | handlers::grpc::admin::refusal::Refusal::NoControlChange => None,
        handlers::grpc::admin::refusal::Refusal::TotpOn => Some("serialmint admin totp remove"),
        handlers::grpc::admin::refusal::Refusal::NoTotpEnrolment
        | handlers::grpc::admin::refusal::Refusal::TotpEnrolmentExpired => {
            Some("serialmint admin totp enrol")
        },
        handlers::grpc::admin::refusal::Refusal::NoAdmin
        | handlers::grpc::admin::refusal::Refusal::NoActiveAdmin => Some("serialmint admin list"),
        handlers::grpc::admin::refusal::Refusal::AlreadyGranted
        | handlers::grpc::admin::refusal::Refusal::NoLiveGrant => {
            Some("serialmint admin permissions list <public_id>")
        },
        handlers::grpc::admin::refusal::Refusal::McpTokenNameTaken
        | handlers::grpc::admin::refusal::Refusal::NoMcpToken
        | handlers::grpc::admin::refusal::Refusal::McpTokenRevoked => {
            Some("serialmint admin mcp-tokens list")
        },
        handlers::grpc::admin::refusal::Refusal::MessageHasPendingMelt => {
            Some("serialmint admin melts list-pending")
        },
        handlers::grpc::admin::refusal::Refusal::NotACronKey
        | handlers::grpc::admin::refusal::Refusal::NoCron
        | handlers::grpc::admin::refusal::Refusal::NoActiveKeyset
        | handlers::grpc::admin::refusal::Refusal::ActiveKeysetChanged
        | handlers::grpc::admin::refusal::Refusal::DerivationIndexExhausted
        | handlers::grpc::admin::refusal::Refusal::NoDeadMessage
        | handlers::grpc::admin::refusal::Refusal::DeadMessageExpired
        | handlers::grpc::admin::refusal::Refusal::MessageNotDead
        | handlers::grpc::admin::refusal::Refusal::NoMeltQuote
        | handlers::grpc::admin::refusal::Refusal::MeltPaymentHashMismatch
        | handlers::grpc::admin::refusal::Refusal::MeltAlreadyPaid
        | handlers::grpc::admin::refusal::Refusal::MeltNotPending
        | handlers::grpc::admin::refusal::Refusal::MeltPreimageMismatch
        | handlers::grpc::admin::refusal::Refusal::MeltDispatchInProgress
        | handlers::grpc::admin::refusal::Refusal::MeltAttemptChanged => state_command(rpc),
    }
}

fn format_status(rpc: features::admin_permissions::Rpc, status: &tonic::Status) -> String {
    let detail = handlers::grpc::admin::refusal::Detail::of(status);
    let message = status.message();
    let field = detail
        .as_ref()
        .and_then(handlers::grpc::admin::refusal::Detail::field)
        .or_else(|| message.split_once(": ").map(|(field, _)| field));
    let argument = field.and_then(|field| Some((field, argument_of(rpc, field)?)));
    let (subject, cause) = match argument {
        Some((field, argument)) => (argument, without_field(message, field)),
        None => (status_label(status.code()), message),
    };
    let run = |command| format!("; run `{command}`");
    let (cause, next_step) = match detail {
        Some(handlers::grpc::admin::refusal::Detail::Forbidden(permission)) => {
            let name = permission.method().name();
            let next_step = format!(
                "; ask an admin who holds GrantPermission to run `serialmint admin permissions \
                 grant <public_id> {name}` with your public_id from `serialmint admin whoami`"
            );
            (format!("missing permission {name}"), next_step)
        },
        Some(handlers::grpc::admin::refusal::Detail::NotAnOutboxAddress { handled }) => {
            let handled = handled.join(", ");
            let known = if handled.is_empty() { "no outbox addresses" } else { &handled };
            (cause.to_owned(), format!("; this server handles: {known}"))
        },
        Some(handlers::grpc::admin::refusal::Detail::Refused(refusal)) => {
            let command = recovery_command(rpc, refusal);
            (cause.to_owned(), command.map_or_default(run))
        },
        Some(handlers::grpc::admin::refusal::Detail::InvalidField(_)) | None => {
            let command = argument.and_then(|(field, _)| invalid_field_command(rpc, field));
            (cause.to_owned(), command.map_or_default(run))
        },
    };
    let separator = if cause.is_empty() { "" } else { ": " };
    crate::commands::escape_argument(&format!("{subject}{separator}{cause}{next_step}"))
}

fn format_optional_timestamp(timestamp: Option<&prost_types::Timestamp>) -> Option<String> {
    let timestamp = timestamp?;
    let nanos = i128::from(timestamp.seconds) * 1_000_000_000 + i128::from(timestamp.nanos);
    Some(match time::OffsetDateTime::from_unix_timestamp_nanos(nanos) {
        Ok(datetime) => datetime
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|_| format!("{}s", timestamp.seconds)),
        Err(_) => format!("{}s", timestamp.seconds),
    })
}

fn format_timestamp(timestamp: Option<&prost_types::Timestamp>) -> String {
    format_optional_timestamp(timestamp).unwrap_or_else(|| "-".to_owned())
}

fn format_optional_duration(duration: Option<&prost_types::Duration>) -> Option<String> {
    let duration = duration?;
    let sign = if duration.seconds < 0 || duration.nanos < 0 { "-" } else { "" };
    let seconds = duration.seconds.unsigned_abs();
    let nanos = duration.nanos.unsigned_abs();
    Some(if nanos == 0 {
        format!("{sign}{seconds}s")
    } else {
        format!("{sign}{seconds}.{nanos:09}s")
    })
}

fn format_duration(duration: Option<&prost_types::Duration>) -> String {
    format_optional_duration(duration).unwrap_or_else(|| "-".to_owned())
}

fn write_json(out: &mut dyn std::io::Write, value: &impl serde::Serialize) -> Result<(), String> {
    let json = serde_json::to_string_pretty(value).map_err(|error| format!("json: {error}"))?;
    writeln!(out, "{json}").and_then(|()| out.flush()).map_err(|error| format!("stdout: {error}"))
}

const CRON_ERROR_PREVIEW_MAX: usize = 120;

fn cron_error_preview(text: &str) -> String {
    let mut characters = text.chars();
    let mut preview: String = characters
        .by_ref()
        .take(CRON_ERROR_PREVIEW_MAX)
        .map(|ch| match ch {
            '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect();
    if characters.next().is_some() {
        preview.push_str("...");
    }
    preview
}

fn format_latest_run(cron: &crate::proto::admin::Cron) -> String {
    match decode_cron_latest_run(cron) {
        DecodedCronLatestRun::None => "last_run=none".to_owned(),
        DecodedCronLatestRun::Unknown(_) => "last_run=unknown".to_owned(),
        DecodedCronLatestRun::Known(run) => {
            let mut parts = format!(
                "last_run={} started_at={}",
                run.outcome,
                format_timestamp(Some(run.started_at))
            );
            if let Some(finished_at) = run.finished_at {
                parts.push_str(" finished_at=");
                parts.push_str(&format_timestamp(Some(finished_at)));
            } else {
                parts.push_str(" deadline=");
                parts.push_str(&format_timestamp(Some(run.deadline)));
            }
            if let Some(error) = run.error {
                parts.push_str(" error=");
                parts.push_str(&cron_error_preview(error));
            }
            parts
        },
    }
}

fn format_cron_switch(cron: &crate::proto::admin::Cron, server_default: bool) -> String {
    let status = |enabled| if enabled { "enabled" } else { "disabled" };
    match decode_cron_switch(cron, server_default) {
        DecodedCronSwitch::Default { enabled } => format!("{} (default)", status(enabled)),
        DecodedCronSwitch::Changed { enabled, at, by } => {
            format!("{} at={} by={by}", status(enabled), format_timestamp(at))
        },
        DecodedCronSwitch::Unknown => "unknown".to_owned(),
    }
}

fn read_ca_cert_pem(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path)
        .map_err(|error| format!("ca-cert {}: {error}", path.display()))?;
    let limit = u64::try_from(CA_CERT_FILE_BYTES_MAX + 1)
        .unwrap_or_else(|_| unreachable!("CA_CERT_FILE_BYTES_MAX fits in u64"));
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("ca-cert {}: {error}", path.display()))?;
    if bytes.is_empty() {
        return Err(format!("ca-cert {}: file is empty", path.display()));
    }
    if bytes.len() > CA_CERT_FILE_BYTES_MAX {
        return Err(format!(
            "ca-cert {}: file exceeds {CA_CERT_FILE_BYTES_MAX} bytes",
            path.display()
        ));
    }
    Ok(bytes)
}

fn build_endpoint(endpoint: &AdminEndpoint) -> Result<tonic::transport::Endpoint, String> {
    use rustls::pki_types::pem::PemObject as _;

    let builder = tonic::transport::Endpoint::from(endpoint.uri())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT);
    let AdminEndpoint::Https { ca_cert, .. } = endpoint else {
        return Ok(builder);
    };
    let tls = tonic::transport::ClientTlsConfig::new().timeout(CONNECT_TIMEOUT);
    let tls = match ca_cert {
        Some(path) => {
            let pem = read_ca_cert_pem(path)?;
            let mut roots = rustls::RootCertStore::empty();
            for certificate in rustls::pki_types::CertificateDer::pem_slice_iter(&pem) {
                let certificate =
                    certificate.map_err(|error| format!("ca-cert {}: {error}", path.display()))?;
                roots
                    .add(certificate)
                    .map_err(|error| format!("ca-cert {}: {error}", path.display()))?;
            }
            if roots.is_empty() {
                return Err(format!("ca-cert {}: no PEM certificates", path.display()));
            }
            tls.trust_anchors(roots.roots)
        },
        None => tls.with_native_roots(),
    };
    builder.tls_config(tls).map_err(|error| format!("tls {endpoint}: {error}"))
}

fn step_up_kind(proof: Option<&crate::proto::admin::StepUpProof>) -> Option<&'static str> {
    match proof?.by.as_ref()? {
        crate::proto::admin::step_up_proof::By::Password(_) => Some("password"),
        crate::proto::admin::step_up_proof::By::Passkey(_) => Some("passkey"),
    }
}

const LOG_SUMMARY_BYTES_MAX: usize = 1024;
const LOG_TRUNCATION_SUFFIX: &str = "...";

fn push_log_char(out: &mut String, character: char) {
    if character.is_ascii_graphic() && !matches!(character, '\\' | ',' | '=') {
        out.push(character);
    } else {
        out.extend(character.escape_unicode());
    }
}

fn log_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        push_log_char(&mut escaped, character);
    }
    escaped
}

fn log_value_bounded(value: &str, max_bytes: usize) -> Option<String> {
    let mut escaped = String::with_capacity(value.len().min(max_bytes));
    let mut prefix_end = 0;
    let prefix_limit = max_bytes.checked_sub(LOG_TRUNCATION_SUFFIX.len());
    for character in value.chars() {
        push_log_char(&mut escaped, character);
        if escaped.len() > max_bytes {
            prefix_limit?;
            escaped.truncate(prefix_end);
            escaped.push_str(LOG_TRUNCATION_SUFFIX);
            return Some(escaped);
        }
        if prefix_limit.is_some_and(|limit| escaped.len() <= limit) {
            prefix_end = escaped.len();
        }
    }
    Some(escaped)
}

fn push_bounded_field(parts: &mut Vec<String>, key: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    let structured_len =
        parts.iter().map(String::len).sum::<usize>() + parts.len().saturating_sub(1);
    let separator = usize::from(!parts.is_empty());
    let Some(budget) = LOG_SUMMARY_BYTES_MAX
        .checked_sub(structured_len)
        .and_then(|remaining| remaining.checked_sub(separator + key.len() + 1))
    else {
        return;
    };
    if let Some(bounded) = log_value_bounded(value, budget) {
        parts.push(format!("{key}={bounded}"));
    }
}

fn push_reason(parts: &mut Vec<String>, reason: &str) {
    push_bounded_field(parts, "reason", reason);
}

fn push_settle_resolution(parts: &mut Vec<String>, fee_paid_satoshis: Option<u64>) {
    parts.push("resolution=settle".to_owned());
    if let Some(fee) = fee_paid_satoshis {
        parts.push(format!("fee_paid_satoshis={fee}"));
    }
}

fn decode_reconcile_stuck_melt(
    parts: &mut Vec<String>,
    req: &crate::proto::admin::ReconcileStuckMeltRequest,
) {
    parts.push(format!("melt_quote_id={}", req.id));
    parts.push(format!("expected_pay_message_id={}", req.expected_pay_message_id));
    if !req.expected_payment_hash.is_empty() {
        parts.push(format!("expected_payment_hash={}", log_value(&req.expected_payment_hash)));
    }
    if let Some(resolution) = &req.resolution {
        match resolution {
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(settle) => {
                push_settle_resolution(parts, settle.fee_paid_satoshis);
            },
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(
                revivals,
            ) => parts.push(format!("resolution=fail_dead_revivals={revivals}")),
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailExpired(()) => {
                parts.push("resolution=fail_expired".to_owned());
            },
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()) => {
                parts.push("resolution=fail_finished".to_owned());
            },
        }
    }
    if let Some(kind) = step_up_kind(req.proof.as_ref()) {
        parts.push(format!("proof={kind}"));
    }
    push_reason(parts, &req.reason);
}

fn undecoded_body(body: &[u8]) -> String {
    format!("body_bytes={}", body.len())
}

fn log_summary(parts: &[String], body: &[u8]) -> String {
    let summary = parts.join(" ");
    if summary.is_empty() || summary.len() > LOG_SUMMARY_BYTES_MAX {
        undecoded_body(body)
    } else {
        summary
    }
}

fn decode_request_body(method: &str, body: &[u8]) -> String {
    let fallback = || undecoded_body(body);
    if body.is_empty() || body.len() > features::admin_logs::BODY_BYTES_MAX {
        return fallback();
    }
    let Some(name) = database::queries::admin_logs::Method::name_of_stored_path(method) else {
        return fallback();
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(method) = database::queries::admin_user_permissions::RetiredMethod::named(name) {
        return match retired::decode(&mut parts, method, body) {
            Ok(()) => log_summary(&parts, body),
            Err(_) => fallback(),
        };
    }
    let Some(rpc) = features::admin_permissions::Rpc::named(name) else {
        return fallback();
    };
    match rpc {
        features::admin_permissions::Rpc::SignIn => {
            let Ok(req) = crate::proto::admin::SignInRequest::decode(body) else {
                return fallback();
            };
            if !req.email.is_empty() {
                parts.push(format!("email={}", log_value(&req.email)));
            }
            if let Some(factor) = req.second_factor {
                parts.push(format!("second_factor={}", factor.kind()));
            }
        },
        features::admin_permissions::Rpc::ChangePassword => {
            let Ok(req) = crate::proto::admin::ChangePasswordRequest::decode(body) else {
                return fallback();
            };
            if let Some(factor) = req.second_factor {
                parts.push(format!("second_factor={}", factor.kind()));
            }
        },
        features::admin_permissions::Rpc::RemoveTotp => {
            let Ok(req) = crate::proto::admin::RemoveTotpRequest::decode(body) else {
                return fallback();
            };
            if let Some(kind) = step_up_kind(req.proof.as_ref()) {
                parts.push(format!("proof={kind}"));
            }
        },
        features::admin_permissions::Rpc::FinishAddPasskey => {
            let Ok(req) = crate::proto::admin::FinishAddPasskeyRequest::decode(body) else {
                return fallback();
            };
            if !req.name.is_empty() {
                parts.push(format!("name={}", log_value(&req.name)));
            }
            if let Some(kind) = step_up_kind(req.proof.as_ref()) {
                parts.push(format!("proof={kind}"));
            }
        },
        features::admin_permissions::Rpc::RemovePasskey => {
            let Ok(req) = crate::proto::admin::RemovePasskeyRequest::decode(body) else {
                return fallback();
            };
            if !req.credential_id.is_empty() {
                parts.push(format!(
                    "credential_id={}",
                    cashu::hex::encode_lowercase_slice(&req.credential_id)
                ));
            }
            if let Some(kind) = step_up_kind(req.proof.as_ref()) {
                parts.push(format!("proof={kind}"));
            }
        },
        features::admin_permissions::Rpc::FinishPasskeySignIn => {
            let Ok(req) = crate::proto::admin::FinishPasskeySignInRequest::decode(body) else {
                return fallback();
            };
            if let Some(assertion) = req.assertion
                && !assertion.credential_id.is_empty()
            {
                parts.push(format!(
                    "credential_id={}",
                    cashu::hex::encode_lowercase_slice(&assertion.credential_id)
                ));
            }
        },
        features::admin_permissions::Rpc::GrantPermission => {
            let Ok(req) = crate::proto::admin::GrantPermissionRequest::decode(body) else {
                return fallback();
            };
            if !req.public_id.is_empty() {
                parts.push(format!("public_id={}", log_value(&req.public_id)));
            }
            if !req.method.is_empty() {
                parts.push(format!("target_method={}", log_value(&req.method)));
            }
            if let Some(expiry) = req.expiry {
                match expiry {
                    crate::proto::admin::grant_permission_request::Expiry::ExpiresAt(ts) => {
                        parts.push(format!("expires_at={}", format_timestamp(Some(&ts))));
                    },
                    crate::proto::admin::grant_permission_request::Expiry::Never(()) => {
                        parts.push("expires_at=never".to_owned());
                    },
                }
            }
        },
        features::admin_permissions::Rpc::RevokePermission => {
            let Ok(req) = crate::proto::admin::RevokePermissionRequest::decode(body) else {
                return fallback();
            };
            if !req.public_id.is_empty() {
                parts.push(format!("public_id={}", log_value(&req.public_id)));
            }
            if !req.method.is_empty() {
                parts.push(format!("target_method={}", log_value(&req.method)));
            }
        },
        features::admin_permissions::Rpc::ListPermissions => {
            let Ok(req) = crate::proto::admin::ListPermissionsRequest::decode(body) else {
                return fallback();
            };
            if !req.public_id.is_empty() {
                parts.push(format!("public_id={}", log_value(&req.public_id)));
            }
            if let Some(after) = req.after {
                parts.push(format!("after={after}"));
            }
            if let Some(status) = req.status.and_then(|status| status.kind) {
                let name = match status {
                    crate::proto::admin::permission_status::Kind::All(()) => "all",
                    crate::proto::admin::permission_status::Kind::Live(()) => "live",
                    crate::proto::admin::permission_status::Kind::Past(()) => "past",
                };
                parts.push(format!("status={name}"));
            }
        },
        features::admin_permissions::Rpc::CreateMcpToken => {
            let Ok(req) = crate::proto::admin::CreateMcpTokenRequest::decode(body) else {
                return fallback();
            };
            if !req.name.is_empty() {
                parts.push(format!("name={}", log_value(&req.name)));
            }
            if let Some(expires_at) = req.expires_at {
                parts.push(format!("expires_at={}", format_timestamp(Some(&expires_at))));
            }
            if let Some(kind) = step_up_kind(req.proof.as_ref()) {
                parts.push(format!("proof={kind}"));
            }
        },
        features::admin_permissions::Rpc::ListMcpTokens => {
            let Ok(req) = crate::proto::admin::ListMcpTokensRequest::decode(body) else {
                return fallback();
            };
            if let Some(after) = req.after {
                parts.push(format!("after={}", log_value(&after)));
            }
        },
        features::admin_permissions::Rpc::RevokeMcpToken => {
            let Ok(req) = crate::proto::admin::RevokeMcpTokenRequest::decode(body) else {
                return fallback();
            };
            if !req.public_id.is_empty() {
                parts.push(format!("public_id={}", log_value(&req.public_id)));
            }
        },
        features::admin_permissions::Rpc::ListMcpCalls => {
            let Ok(req) = crate::proto::admin::ListMcpCallsRequest::decode(body) else {
                return fallback();
            };
            push_paged_list_query_parts(
                &mut parts,
                &DecodedPagedListQuery {
                    order: req.order,
                    after: req.after,
                    before: req.before,
                    page_size: req.page_size,
                },
            );
            if let Some(token_public_id) = req.token_public_id {
                parts.push(format!("token_id={}", log_value(&token_public_id)));
            }
            if !req.tools.is_empty() {
                let tools: Vec<_> = req.tools.iter().map(|name| log_value(name)).collect();
                parts.push(format!("tools={}", tools.join(",")));
            }
            if !req.outcomes.is_empty() {
                let outcomes: Vec<&str> =
                    req.outcomes.iter().copied().map(mcp_call_outcome_kind_label).collect();
                parts.push(format!("outcomes={}", outcomes.join(",")));
            }
            push_time_range_query_parts(
                &mut parts,
                &DecodedTimeRange { from: req.from, to: req.to },
            );
        },
        features::admin_permissions::Rpc::SetCronEnabled => {
            let Ok(req) = crate::proto::admin::SetCronEnabledRequest::decode(body) else {
                return fallback();
            };
            if !req.key.is_empty() {
                parts.push(format!("key={}", log_value(&req.key)));
            }
            if let Some(switch) = req.switch {
                let state = match switch {
                    crate::proto::admin::set_cron_enabled_request::Switch::On(()) => "on",
                    crate::proto::admin::set_cron_enabled_request::Switch::Off(()) => "off",
                };
                parts.push(format!("switch={state}"));
            }
        },
        features::admin_permissions::Rpc::RotateKeyset => {
            let Ok(req) = crate::proto::admin::RotateKeysetRequest::decode(body) else {
                return fallback();
            };
            if let Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())) = req.unit {
                parts.push("unit=sat".to_owned());
            }
            if let Some(fee) = req.input_fee {
                match fee {
                    crate::proto::admin::rotate_keyset_request::InputFee::Zero(()) => {
                        parts.push("fee_ppk=0".to_owned());
                    },
                    crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(ppk) => {
                        parts.push(format!("fee_ppk={ppk}"));
                    },
                }
            }
            if !req.expected_active_keyset_id.is_empty() {
                parts
                    .push(format!("expected_active={}", log_value(&req.expected_active_keyset_id)));
            }
        },
        features::admin_permissions::Rpc::ListPendingMelts => {
            let Ok(req) = crate::proto::admin::ListPendingMeltsRequest::decode(body) else {
                return fallback();
            };
            if let Some(after) = req.after {
                parts.push(format!("after_id={}", after.id));
            }
        },
        features::admin_permissions::Rpc::ReconcileStuckMelt => {
            let Ok(req) = crate::proto::admin::ReconcileStuckMeltRequest::decode(body) else {
                return fallback();
            };
            decode_reconcile_stuck_melt(&mut parts, &req);
        },
        features::admin_permissions::Rpc::ListDeadMessages => {
            let Ok(req) = crate::proto::admin::ListDeadMessagesRequest::decode(body) else {
                return fallback();
            };
            if let Some(address) = req.address {
                parts.push(format!("address={}", log_value(&address)));
            }
            if let Some(after) = req.after {
                parts.push(format!("after={after}"));
            }
        },
        features::admin_permissions::Rpc::ReviveMessage => {
            let Ok(req) = crate::proto::admin::ReviveMessageRequest::decode(body) else {
                return fallback();
            };
            parts.push(format!("message_id={}", req.id));
        },
        features::admin_permissions::Rpc::DismissMessage => {
            let Ok(req) = crate::proto::admin::DismissMessageRequest::decode(body) else {
                return fallback();
            };
            parts.push(format!("message_id={}", req.id));
            if !req.reason.is_empty() {
                parts.push(format!("reason={}", log_value(&req.reason)));
            }
        },
        features::admin_permissions::Rpc::ListAdminLogs => {
            let Ok(req) = crate::proto::admin::ListAdminLogsRequest::decode(body) else {
                return fallback();
            };
            push_paged_list_query_parts(
                &mut parts,
                &DecodedPagedListQuery {
                    order: req.order,
                    after: req.after,
                    before: req.before,
                    page_size: req.page_size,
                },
            );
            if !req.methods.is_empty() {
                let methods: Vec<_> = req.methods.iter().map(|name| log_value(name)).collect();
                parts.push(format!("methods={}", methods.join(",")));
            }
            if let Some(admin_id) = req.admin_public_id {
                parts.push(format!("filter_admin={}", log_value(&admin_id)));
            }
            if !req.response_codes.is_empty() {
                let names: Vec<String> = req
                    .response_codes
                    .into_iter()
                    .map(|code| format_grpc_code(Some(code)))
                    .collect();
                parts.push(format!("codes={}", names.join(",")));
            }
            push_time_range_query_parts(
                &mut parts,
                &DecodedTimeRange { from: req.from, to: req.to },
            );
            if req.mutations_only == Some(true) {
                parts.push("mutations_only=true".to_owned());
            }
            if req.redact_personal_data == Some(true) {
                parts.push("redact_personal_data=true".to_owned());
            }
        },
        features::admin_permissions::Rpc::ListAdmins => {
            let Ok(req) = crate::proto::admin::ListAdminsRequest::decode(body) else {
                return fallback();
            };
            if let Some(after) = req.after {
                parts.push(format!("after={after}"));
            }
            if let Some(active_only) = req.active_only {
                parts.push(format!("active_only={active_only}"));
            }
            if req.redact_personal_data == Some(true) {
                parts.push("redact_personal_data=true".to_owned());
            }
        },
        features::admin_permissions::Rpc::SetControls => {
            let Ok(req) = crate::proto::admin::SetControlsRequest::decode(body) else {
                return fallback();
            };
            if let Some(mint_disabled) = req.mint_disabled {
                parts.push(format!("mint_disabled={mint_disabled}"));
            }
            if let Some(melt_disabled) = req.melt_disabled {
                parts.push(format!("melt_disabled={melt_disabled}"));
            }
            match req.motd_update {
                Some(crate::proto::admin::set_controls_request::MotdUpdate::Clear(())) => {
                    parts.push("motd=clear".to_owned());
                },
                Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(motd)) => {
                    push_bounded_field(&mut parts, "motd", &motd);
                },
                Some(crate::proto::admin::set_controls_request::MotdUpdate::Keep(())) | None => {},
            }
            if let Some(kind) = step_up_kind(req.proof.as_ref()) {
                parts.push(format!("proof={kind}"));
            }
        },
        features::admin_permissions::Rpc::SignOut
        | features::admin_permissions::Rpc::WhoAmI
        | features::admin_permissions::Rpc::EnrolTotp
        | features::admin_permissions::Rpc::ConfirmTotp
        | features::admin_permissions::Rpc::ListCrons
        | features::admin_permissions::Rpc::BeginAddPasskey
        | features::admin_permissions::Rpc::ListPasskeys
        | features::admin_permissions::Rpc::BeginPasskeySignIn
        | features::admin_permissions::Rpc::BeginPasskeyStepUp
        | features::admin_permissions::Rpc::ListKeysets
        | features::admin_permissions::Rpc::GetSolvency
        | features::admin_permissions::Rpc::GetControls
        | features::admin_permissions::Rpc::GetActivity => return fallback(),
    }
    log_summary(&parts, body)
}

type AdminClient =
    crate::proto::admin::admin_service_client::AdminServiceClient<tonic::transport::Channel>;

async fn connect_admin_client(endpoint: &AdminEndpoint) -> Result<AdminClient, String> {
    let channel = build_endpoint(endpoint)?
        .connect()
        .await
        .map_err(|error| format!("connect {endpoint}: {error}"))?;
    Ok(crate::proto::admin::admin_service_client::AdminServiceClient::new(channel))
}

fn rpc_reply<Reply>(
    rpc: features::admin_permissions::Rpc,
    result: Result<tonic::Response<Reply>, tonic::Status>,
) -> Result<Reply, String> {
    result.map(tonic::Response::into_inner).map_err(|status| format_status(rpc, &status))
}

trait SessionRequest {
    const RPC: features::admin_permissions::Rpc;
}

macro_rules! session_requests {
    ($($rpc:ident => $request:ident),+ $(,)?) => {
        $(
            impl SessionRequest for crate::proto::admin::$request {
                const RPC: features::admin_permissions::Rpc =
                    features::admin_permissions::Rpc::$rpc;
            }
        )+
    };
}

session_requests!(
    SignOut => SignOutRequest,
    ChangePassword => ChangePasswordRequest,
    WhoAmI => WhoAmIRequest,
    ListAdmins => ListAdminsRequest,
    EnrolTotp => EnrolTotpRequest,
    ConfirmTotp => ConfirmTotpRequest,
    RemoveTotp => RemoveTotpRequest,
    ListPermissions => ListPermissionsRequest,
    GrantPermission => GrantPermissionRequest,
    RevokePermission => RevokePermissionRequest,
    ListMcpTokens => ListMcpTokensRequest,
    CreateMcpToken => CreateMcpTokenRequest,
    RevokeMcpToken => RevokeMcpTokenRequest,
    ListMcpCalls => ListMcpCallsRequest,
    ListCrons => ListCronsRequest,
    SetCronEnabled => SetCronEnabledRequest,
    ListKeysets => ListKeysetsRequest,
    RotateKeyset => RotateKeysetRequest,
    ListAdminLogs => ListAdminLogsRequest,
    ListPendingMelts => ListPendingMeltsRequest,
    ReconcileStuckMelt => ReconcileStuckMeltRequest,
    ListDeadMessages => ListDeadMessagesRequest,
    ReviveMessage => ReviveMessageRequest,
    DismissMessage => DismissMessageRequest,
    GetSolvency => GetSolvencyRequest,
    GetControls => GetControlsRequest,
    SetControls => SetControlsRequest,
    GetActivity => GetActivityRequest,
);

struct AdminSession<'session> {
    endpoint: &'session AdminEndpoint,
    client: AdminClient,
    bearer: &'session tonic::metadata::MetadataValue<tonic::metadata::Ascii>,
}

impl AdminSession<'_> {
    async fn call<Message: SessionRequest, Reply>(
        &mut self,
        message: Message,
        send: impl AsyncFnOnce(
            &mut AdminClient,
            tonic::Request<Message>,
        ) -> Result<tonic::Response<Reply>, tonic::Status>,
    ) -> Result<Reply, String> {
        rpc_reply(Message::RPC, send(&mut self.client, authorized(message, self.bearer)).await)
    }

    async fn confirm(
        &self,
        io: &mut Io<'_>,
        yes: bool,
        changes: &[(&'static str, String)],
        prompt: &str,
        abort_message: &str,
    ) -> Result<(), String> {
        io.ensure_confirmable(yes)?;
        if yes {
            return Ok(());
        }
        write_requested_changes(io.prompt, self.endpoint, changes)
            .map_err(|error| format!("prompt: {error}"))?;
        let confirmation = io.prompt_line(prompt).await?;
        if confirmation.as_str() != "yes" {
            return Err(abort_message.to_owned());
        }
        Ok(())
    }
}

async fn run_with_io(
    endpoint: &AdminEndpoint,
    session_file: &std::path::Path,
    operation: Operation,
    io: &mut Io<'_>,
) -> Result<std::process::ExitCode, String> {
    match operation {
        Operation::SignIn { email } => {
            let client = connect_admin_client(endpoint).await?;
            sign_in(client, session_file, email, io).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        Operation::Authenticated(action) => {
            let bearer = bearer_metadata(&read_session_token(session_file)?)?;
            let client = connect_admin_client(endpoint).await?;
            let session = AdminSession { endpoint, client, bearer: &bearer };
            run_authenticated(session, session_file, action, io).await
        },
    }
}

async fn sign_in(
    mut client: AdminClient,
    session_file: &std::path::Path,
    email: String,
    io: &mut Io<'_>,
) -> Result<(), String> {
    let password = io.prompt_secret("Password").await?;
    let second_factor = prompt_second_factor(io).await?.into();
    let request = crate::proto::admin::SignInRequest {
        email,
        password: (*password).clone(),
        second_factor: Some(second_factor),
    };
    let response =
        rpc_reply(features::admin_permissions::Rpc::SignIn, client.sign_in(request).await)?;
    let token = zeroize::Zeroizing::new(response.session_token);
    write_session_token(session_file, &token)?;
    io.write_stdout(|out| {
        writeln!(out, "signed in; session saved to {}", session_file.display())?;
        if response.password_must_change {
            writeln!(out, "password_must_change: true (run `serialmint admin change-password`)")?;
        }
        Ok(())
    })
}

async fn run_authenticated(
    mut session: AdminSession<'_>,
    session_file: &std::path::Path,
    action: Action,
    io: &mut Io<'_>,
) -> Result<std::process::ExitCode, String> {
    match action {
        Action::SignOut => {
            session.call(crate::proto::admin::SignOutRequest {}, AdminClient::sign_out).await?;
            remove_session_token(session_file)?;
            io.write_line("signed out")?;
        },
        Action::ChangePassword => {
            let current_password = io.prompt_secret("Current password").await?;
            let new_password = io.prompt_secret("New password").await?;
            let confirm_password = io.prompt_secret("Confirm new password").await?;
            if *new_password != *confirm_password {
                return Err("new password confirmation did not match".to_owned());
            }
            let second_factor = prompt_second_factor(io).await?.into();
            let request = crate::proto::admin::ChangePasswordRequest {
                current_password: (*current_password).clone(),
                new_password: (*new_password).clone(),
                second_factor: Some(second_factor),
            };
            session.call(request, AdminClient::change_password).await?;
            io.write_line("password changed")?;
        },
        Action::WhoAmI { json } => {
            let response =
                session.call(crate::proto::admin::WhoAmIRequest {}, AdminClient::who_am_i).await?;
            write_whoami(io.out, &response, json)?;
        },
        Action::AdminsList { after, active_only, json } => {
            let request = crate::proto::admin::ListAdminsRequest {
                after: after.map(|id| i64::from(*id)),
                active_only: active_only.then_some(true),
                redact_personal_data: None,
            };
            let response = session.call(request, AdminClient::list_admins).await?;
            write_admins_list(io.out, &response, json)?;
        },
        Action::TotpEnrol => {
            let response = session
                .call(crate::proto::admin::EnrolTotpRequest {}, AdminClient::enrol_totp)
                .await?;
            let otpauth_uri = zeroize::Zeroizing::new(response.otpauth_uri);
            io.write_line(format_args!("otpauth_uri: {}", otpauth_uri.as_str()))?;
        },
        Action::TotpConfirm => {
            let password = io.prompt_secret("Password").await?;
            let totp_code = io.prompt_secret("TOTP code").await?;
            let request = crate::proto::admin::ConfirmTotpRequest {
                password: (*password).clone(),
                totp_code: (*totp_code).clone(),
            };
            let response = session.call(request, AdminClient::confirm_totp).await?;
            let recovery_codes = zeroize::Zeroizing::new(response.recovery_codes);
            io.write_stdout(|out| {
                writeln!(out, "totp confirmed; recovery codes:")?;
                recovery_codes.iter().try_for_each(|code| writeln!(out, "  {code}"))
            })?;
        },
        Action::TotpRemove => {
            let proof = prompt_step_up(io).await?;
            let request = crate::proto::admin::RemoveTotpRequest { proof: Some(proof) };
            session.call(request, AdminClient::remove_totp).await?;
            io.write_line("totp removed")?;
        },
        Action::PermissionsList { public_id, after, status, json } => {
            let request = crate::proto::admin::ListPermissionsRequest {
                public_id: public_id.to_string(),
                after,
                status: status.map(proto_permission_status),
            };
            let response = session.call(request, AdminClient::list_permissions).await?;
            write_permissions_list(io.out, &response, json)?;
        },
        Action::PermissionsGrant { public_id, method, expires_at, json } => {
            let proof = prompt_step_up(io).await?;
            let expiry = match expires_at {
                Some(ts) => crate::proto::admin::grant_permission_request::Expiry::ExpiresAt(ts),
                None => crate::proto::admin::grant_permission_request::Expiry::Never(()),
            };
            let request = crate::proto::admin::GrantPermissionRequest {
                public_id: public_id.to_string(),
                method: method.path(),
                expiry: Some(expiry),
                proof: Some(proof),
            };
            session.call(request, AdminClient::grant_permission).await?;
            write_permission_granted(io.out, public_id, method, expires_at.as_ref(), json)?;
        },
        Action::PermissionsRevoke { public_id, method, json } => {
            let proof = prompt_step_up(io).await?;
            let request = crate::proto::admin::RevokePermissionRequest {
                public_id: public_id.to_string(),
                method: method.path(),
                proof: Some(proof),
            };
            session.call(request, AdminClient::revoke_permission).await?;
            write_permission_revoked(io.out, public_id, method, json)?;
        },
        Action::McpTokensList { after, json } => {
            let after = after.map(|after| after.to_string());
            let request = crate::proto::admin::ListMcpTokensRequest { after };
            let response = session.call(request, AdminClient::list_mcp_tokens).await?;
            write_mcp_tokens_list(io.out, &response, json)?;
        },
        Action::McpTokensCreate { name, expires_at, json } => {
            let proof = prompt_step_up(io).await?;
            let request = crate::proto::admin::CreateMcpTokenRequest {
                name: name.to_string(),
                expires_at: Some(expires_at),
                proof: Some(proof),
            };
            let made = session.call(request, AdminClient::create_mcp_token).await?;
            write_mcp_token_created(io.out, made, &name, &expires_at, json)?;
        },
        Action::McpTokensRevoke { public_id, yes, json } => {
            let public_id = public_id.to_string();
            session
                .confirm(
                    io,
                    yes,
                    &[("public_id", public_id.clone()), ("action", "revoke MCP token".to_owned())],
                    "Whatever uses this token is refused from its next request on, and this can't \
                     be undone. Type yes to confirm",
                    "MCP token revocation aborted",
                )
                .await?;
            let request =
                crate::proto::admin::RevokeMcpTokenRequest { public_id: public_id.clone() };
            session.call(request, AdminClient::revoke_mcp_token).await?;
            write_mcp_token_revoked(io.out, &public_id, json)?;
        },
        Action::McpCallsList(mcp_calls_list) => {
            let McpCallsList { order, page_size, token_id, tools, outcomes, since, until, json } =
                *mcp_calls_list;
            let paging = proto_paged_list_fields(order.into(), page_size);
            let request = crate::proto::admin::ListMcpCallsRequest {
                after: paging.after,
                page_size: paging.page_size,
                before: paging.before,
                order: Some(paging.order),
                token_public_id: token_id.map(|id| id.to_string()),
                tools: tools.into_iter().map(|tool| tool.as_str().to_owned()).collect(),
                outcomes: outcomes.into_iter().map(proto_mcp_call_outcome).collect(),
                from: since,
                to: until,
            };
            let response = session.call(request, AdminClient::list_mcp_calls).await?;
            write_mcp_calls_list(io.out, &response, json)?;
        },
        Action::CronsList { json } => {
            let response = session
                .call(crate::proto::admin::ListCronsRequest {}, AdminClient::list_crons)
                .await?;
            write_crons_list(io.out, &response, json)?;
        },
        Action::CronsSet { key, switch, json } => {
            let (switch, enabled) = match switch {
                CronSwitch::Enable => {
                    (crate::proto::admin::set_cron_enabled_request::Switch::On(()), true)
                },
                CronSwitch::Disable { yes } => {
                    session
                        .confirm(
                            io,
                            yes,
                            &[("cron", key.clone()), ("enabled", "false".to_owned())],
                            "Disable this scheduled cron? Future runs will stop until re-enabled. \
                             Type yes to confirm",
                            "cron disable aborted",
                        )
                        .await?;
                    (crate::proto::admin::set_cron_enabled_request::Switch::Off(()), false)
                },
            };
            let request = crate::proto::admin::SetCronEnabledRequest {
                key: key.clone(),
                switch: Some(switch),
            };
            session.call(request, AdminClient::set_cron_enabled).await?;
            write_cron_set(io.out, &key, enabled, json)?;
        },
        Action::KeysetsList { json } => {
            let response = session
                .call(crate::proto::admin::ListKeysetsRequest {}, AdminClient::list_keysets)
                .await?;
            write_keysets_list(io.out, &response, json)?;
        },
        Action::KeysetsRotate { input_fee_ppk, expected_active_keyset_id, yes, json } => {
            io.ensure_confirmable(yes)?;
            let (keyset_id, mut changes) = if let Some(id) = expected_active_keyset_id {
                (id, vec![("active_keyset_id", id.to_string())])
            } else {
                let listed = session
                    .call(crate::proto::admin::ListKeysetsRequest {}, AdminClient::list_keysets)
                    .await?;
                let mut active_sat = listed.keysets.into_iter().filter(|keyset| {
                    matches!(keyset.status, Some(crate::proto::admin::keyset::Status::Active(())))
                        && matches!(keyset.unit, Some(crate::proto::admin::keyset::Unit::Sat(())))
                });
                let Some(active) = active_sat.next() else {
                    return Err("no active sat keyset found".to_owned());
                };
                if active_sat.next().is_some() {
                    return Err("server returned more than one active sat keyset".to_owned());
                }
                let id = parse_active_keyset_id("ListKeysets", &active.keyset_id)?;
                let changes = vec![
                    ("active_keyset_id", id.to_string()),
                    ("active_derivation_index", active.derivation_index.to_string()),
                    ("active_input_fee_ppk", active.input_fee_parts_per_thousand.to_string()),
                ];
                (id, changes)
            };
            changes.push(("new_input_fee_ppk", input_fee_ppk.get().to_string()));
            session
                .confirm(
                    io,
                    yes,
                    &changes,
                    "Rotate the active sat keyset? Type yes to confirm",
                    "keyset rotation aborted",
                )
                .await?;
            let proof = prompt_step_up(io).await?;
            let input_fee = if input_fee_ppk.get() == 0 {
                crate::proto::admin::rotate_keyset_request::InputFee::Zero(())
            } else {
                crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(
                    input_fee_ppk.get(),
                )
            };
            let request = crate::proto::admin::RotateKeysetRequest {
                unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
                input_fee: Some(input_fee),
                expected_active_keyset_id: keyset_id.to_hex(),
                proof: Some(proof),
            };
            let rotated = session.call(request, AdminClient::rotate_keyset).await?;
            write_keyset_rotated(io.out, &rotated, json)?;
        },
        Action::LogsList(logs_list) => {
            let LogsList {
                order,
                page_size,
                methods,
                admin,
                codes,
                since,
                until,
                mutations_only,
                json,
            } = *logs_list;
            let paging = proto_paged_list_fields(order.into(), page_size);
            let request = crate::proto::admin::ListAdminLogsRequest {
                after: paging.after,
                page_size: paging.page_size,
                before: paging.before,
                order: Some(paging.order),
                methods: methods.into_iter().map(|name| name.as_str().to_owned()).collect(),
                admin_public_id: admin.map(|id| id.to_string()),
                response_codes: codes.into_iter().map(|code| i32::from(i16::from(code))).collect(),
                from: since,
                to: until,
                mutations_only: mutations_only.then_some(true),
                redact_personal_data: None,
            };
            let response = session.call(request, AdminClient::list_admin_logs).await?;
            write_logs_list(io.out, &response, json)?;
        },
        Action::MeltsListPending { after, json } => {
            let after = after.map(crate::proto::admin::PendingMeltCursor::from);
            let request = crate::proto::admin::ListPendingMeltsRequest { after };
            let response = session.call(request, AdminClient::list_pending_melts).await?;
            write_melts_list_pending(io.out, &response, json)?;
        },
        Action::MeltsReconcile { attempt, reason, resolution, yes, json } => {
            let summary = match &resolution {
                MeltReconcileResolution::Settle { fee_paid_satoshis } => {
                    format!("settled (fee_paid={} sats)", **fee_paid_satoshis)
                },
                MeltReconcileResolution::Fail(state) => {
                    format!("failed (unlock proofs, {state})")
                },
            };
            let features::melt::MeltAttempt { id, expected_pay_message_id, expected_payment_hash } =
                attempt;
            session
                .confirm(
                    io,
                    yes,
                    &[
                        ("melt_quote_id", (*id).to_string()),
                        ("pay_message_id", (*expected_pay_message_id).to_string()),
                        ("payment_hash", expected_payment_hash.to_hex()),
                        ("resolution", summary),
                        ("reason", reason.clone()),
                    ],
                    "Reconcile this stuck melt? Type yes to confirm",
                    "melt reconciliation aborted",
                )
                .await?;
            let resolution = match resolution {
                MeltReconcileResolution::Settle { fee_paid_satoshis } => {
                    let secret =
                        io.prompt_secret("Payment preimage (64 lowercase hex digits)").await?;
                    let preimage =
                        database::queries::melt_quotes::PaymentPreimage::from_hex(&secret)
                            .map_err(|error| format!("payment preimage: {error}"))?;
                    if !preimage.matches(expected_payment_hash) {
                        return Err("payment preimage does not match --payment-hash".to_owned());
                    }
                    crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                        crate::proto::admin::SettleStuckMelt {
                            preimage: preimage.to_hex(),
                            fee_paid_satoshis: Some((*fee_paid_satoshis).unsigned_abs()),
                        },
                    )
                },
                MeltReconcileResolution::Fail(state) => fail_resolution(state),
            };
            let proof = prompt_step_up(io).await?;
            let request = crate::proto::admin::ReconcileStuckMeltRequest {
                id: *id,
                expected_pay_message_id: *expected_pay_message_id,
                expected_payment_hash: expected_payment_hash.to_hex(),
                reason,
                resolution: Some(resolution),
                proof: Some(proof),
            };
            let response = session.call(request, AdminClient::reconcile_stuck_melt).await?;
            write_melt_reconciled(io.out, *id, response, json)?;
        },
        Action::MessagesListDead { address, after, json } => {
            let request = crate::proto::admin::ListDeadMessagesRequest { address, after };
            let response = session.call(request, AdminClient::list_dead_messages).await?;
            write_messages_list_dead(io.out, &response, json)?;
        },
        Action::MessagesRevive { id, yes, json } => {
            session
                .confirm(
                    io,
                    yes,
                    &[
                        ("message_id", id.to_string()),
                        ("action", "revive dead outbox message".to_owned()),
                    ],
                    "Revival can dispatch another Lightning payment attempt. Type yes to confirm",
                    "message revival aborted",
                )
                .await?;
            let request = crate::proto::admin::ReviveMessageRequest { id };
            session.call(request, AdminClient::revive_message).await?;
            write_message_outcome(io.out, id, "revived", json)?;
        },
        Action::MessagesDismiss { id, reason, yes, json } => {
            let message_id = *id;
            session
                .confirm(
                    io,
                    yes,
                    &[
                        ("message_id", message_id.to_string()),
                        ("action", "dismiss dead outbox message".to_owned()),
                        ("reason", reason.clone()),
                    ],
                    "This permanently deletes the message. Type yes to confirm",
                    "message dismissal aborted",
                )
                .await?;
            let request = crate::proto::admin::DismissMessageRequest { id: message_id, reason };
            session.call(request, AdminClient::dismiss_message).await?;
            write_message_outcome(io.out, message_id, "dismissed", json)?;
        },
        Action::Solvency { json } => {
            let response = session
                .call(crate::proto::admin::GetSolvencyRequest {}, AdminClient::get_solvency)
                .await?;
            return write_solvency(io.out, &response, json)
                .map_err(|error| format!("solvency: {error}"));
        },
        Action::Activity { json } => {
            let response = session
                .call(crate::proto::admin::GetActivityRequest {}, AdminClient::get_activity)
                .await?;
            write_activity(io.out, &response, json)?;
        },
        Action::ControlsGet { json } => {
            let response = session
                .call(crate::proto::admin::GetControlsRequest {}, AdminClient::get_controls)
                .await?;
            write_operational_controls(io.out, &response, json)?;
        },
        Action::ControlsSet { update, yes, json } => {
            if !yes {
                confirm_controls_stop(&mut session, &update, io).await?;
            }
            let motd_update = match update.motd() {
                features::operational_controls::MotdUpdate::Keep => {
                    crate::proto::admin::set_controls_request::MotdUpdate::Keep(())
                },
                features::operational_controls::MotdUpdate::Clear => {
                    crate::proto::admin::set_controls_request::MotdUpdate::Clear(())
                },
                features::operational_controls::MotdUpdate::Set(motd) => {
                    crate::proto::admin::set_controls_request::MotdUpdate::Set(
                        motd.as_str().to_owned(),
                    )
                },
            };
            let proof = prompt_step_up(io).await?;
            let request = crate::proto::admin::SetControlsRequest {
                mint_disabled: update.mint_disabled(),
                melt_disabled: update.melt_disabled(),
                motd_update: Some(motd_update),
                proof: Some(proof),
            };
            let response = session.call(request, AdminClient::set_controls).await?;
            write_set_controls(io.out, &response, json)?;
        },
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn controls_stop(
    update: &features::operational_controls::Update,
    current: Option<&crate::proto::admin::GetControlsResponse>,
) -> Option<&'static str> {
    let stops_mint = update.mint_disabled() == Some(true)
        && current.is_none_or(|controls| !controls.mint_disabled);
    let stops_melt = update.melt_disabled() == Some(true)
        && current.is_none_or(|controls| !controls.melt_disabled);
    match (stops_mint, stops_melt) {
        (true, true) => {
            Some("minting (new mint quotes) and melting (new melt quotes and new melts)")
        },
        (true, false) => Some("minting (new mint quotes)"),
        (false, true) => Some("melting (new melt quotes and new melts)"),
        (false, false) => None,
    }
}

fn write_requested_changes(
    out: &mut dyn std::io::Write,
    endpoint: &AdminEndpoint,
    changes: &[(&'static str, String)],
) -> std::io::Result<()> {
    assert_ne!(changes, []);
    writeln!(out, "Requested changes at {endpoint}")?;
    for (label, value) in changes {
        writeln!(out, "  {label}: {}", crate::commands::escape_argument(value))?;
    }
    Ok(())
}

fn controls_changes(
    update: &features::operational_controls::Update,
) -> Vec<(&'static str, String)> {
    let mut changes = Vec::new();
    if let Some(mint_disabled) = update.mint_disabled() {
        changes.push(("mint_disabled", mint_disabled.to_string()));
    }
    if let Some(melt_disabled) = update.melt_disabled() {
        changes.push(("melt_disabled", melt_disabled.to_string()));
    }
    match update.motd() {
        features::operational_controls::MotdUpdate::Keep => {},
        features::operational_controls::MotdUpdate::Clear => {
            changes.push(("motd", "<none>".to_owned()));
        },
        features::operational_controls::MotdUpdate::Set(motd) => {
            changes.push(("motd", motd.as_str().to_owned()));
        },
    }
    changes
}

async fn confirm_controls_stop(
    session: &mut AdminSession<'_>,
    update: &features::operational_controls::Update,
    io: &mut Io<'_>,
) -> Result<(), String> {
    if controls_stop(update, None).is_none() {
        return Ok(());
    }
    let request = authorized(crate::proto::admin::GetControlsRequest {}, session.bearer);
    let (current, unread) = match session.client.get_controls(request).await {
        Ok(response) => (Some(response.into_inner()), String::new()),
        Err(status) if status.code() == tonic::Code::PermissionDenied => {
            let refused = format_status(features::admin_permissions::Rpc::GetControls, &status);
            let unread = format!(
                " The current controls can't be read ({refused}), so this may already be stopped."
            );
            (None, unread)
        },
        Err(status) => {
            return Err(format_status(features::admin_permissions::Rpc::GetControls, &status));
        },
    };
    let Some(stopped) = controls_stop(update, current.as_ref()) else {
        return Ok(());
    };
    if !io.interactive {
        return Err(format!(
            "controls set: this would stop {stopped} for the whole mint.{unread} Confirmation \
             requires terminal stdin and stderr; pass --yes for non-interactive use"
        ));
    }
    session
        .confirm(
            io,
            false,
            &controls_changes(update),
            &format!(
                "This will immediately stop {stopped} for the whole mint.{unread} Type yes to \
                 confirm"
            ),
            "controls set: aborted; nothing was changed",
        )
        .await
}

fn write_controls_fields(
    out: &mut dyn std::io::Write,
    mint_disabled: bool,
    melt_disabled: bool,
    motd: Option<&str>,
    effective_motd: Option<&str>,
) -> std::io::Result<()> {
    writeln!(out, "mint_disabled: {mint_disabled}")?;
    writeln!(out, "melt_disabled: {melt_disabled}")?;
    writeln!(out, "motd: {}", motd.unwrap_or("<none>"))?;
    match (effective_motd, motd) {
        (Some(effective), None) => writeln!(out, "effective_motd: {effective} (from MINT_MOTD)"),
        (Some(effective), Some(_)) => writeln!(out, "effective_motd: {effective}"),
        (None, _) => writeln!(out, "effective_motd: <none>"),
    }
}

#[derive(serde::Serialize)]
struct JsonLimits {
    mint_min_satoshis: u64,
    mint_max_satoshis: u64,
    mint_quote_life_seconds: Option<i64>,
    melt_min_satoshis: u64,
    melt_max_satoshis: u64,
    melt_quote_life_seconds: Option<i64>,
    liabilities_max_satoshis: Option<u64>,
}

impl JsonLimits {
    fn from_response(limits: &crate::proto::admin::OperationalLimits) -> Self {
        Self {
            mint_min_satoshis: limits.mint_min_satoshis,
            mint_max_satoshis: limits.mint_max_satoshis,
            mint_quote_life_seconds: limits.mint_quote_life.map(|life| life.seconds),
            melt_min_satoshis: limits.melt_min_satoshis,
            melt_max_satoshis: limits.melt_max_satoshis,
            melt_quote_life_seconds: limits.melt_quote_life.map(|life| life.seconds),
            liabilities_max_satoshis: limits.liabilities_max_satoshis,
        }
    }
}

fn write_limits(
    out: &mut dyn std::io::Write,
    limits: &crate::proto::admin::OperationalLimits,
) -> std::io::Result<()> {
    let life = |life: Option<&prost_types::Duration>| {
        format_optional_duration(life).unwrap_or_else(|| "-".to_owned())
    };
    writeln!(
        out,
        "mint_limits: min={} sat max={} sat quote_life={}",
        limits.mint_min_satoshis,
        limits.mint_max_satoshis,
        life(limits.mint_quote_life.as_ref()),
    )?;
    writeln!(
        out,
        "melt_limits: min={} sat max={} sat quote_life={}",
        limits.melt_min_satoshis,
        limits.melt_max_satoshis,
        life(limits.melt_quote_life.as_ref()),
    )?;
    write_liabilities_max(out, limits.liabilities_max_satoshis)
}

fn write_liabilities_max(
    out: &mut dyn std::io::Write,
    liabilities_max_satoshis: Option<u64>,
) -> std::io::Result<()> {
    match liabilities_max_satoshis {
        Some(satoshis) => writeln!(out, "liabilities_max: {satoshis} sat"),
        None => writeln!(out, "liabilities_max: <none>"),
    }
}

fn write_operational_controls(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::GetControlsResponse,
    json: bool,
) -> Result<(), String> {
    let motd = response.motd.as_deref();
    let effective_motd = response.effective_motd.as_deref().or(motd);
    if json {
        #[derive(serde::Serialize)]
        struct JsonChange<'a> {
            at: String,
            by_public_id: &'a str,
        }
        #[derive(serde::Serialize)]
        struct JsonControls<'a> {
            mint_disabled: bool,
            melt_disabled: bool,
            motd: Option<&'a str>,
            effective_motd: Option<&'a str>,
            last_change: Option<JsonChange<'a>>,
            limits: Option<JsonLimits>,
        }
        let last_change = response.last_change.as_ref().map(|change| JsonChange {
            at: format_timestamp(change.at.as_ref()),
            by_public_id: &change.by_public_id,
        });
        let report = JsonControls {
            mint_disabled: response.mint_disabled,
            melt_disabled: response.melt_disabled,
            motd,
            effective_motd,
            last_change,
            limits: response.limits.as_ref().map(JsonLimits::from_response),
        };
        return write_json(out, &report);
    }
    write_controls_fields(out, response.mint_disabled, response.melt_disabled, motd, effective_motd)
        .and_then(|()| {
            if let Some(change) = response.last_change.as_ref() {
                writeln!(out, "changed_at: {}", format_timestamp(change.at.as_ref()))?;
                writeln!(out, "changed_by: {}", change.by_public_id)?;
            }
            if let Some(limits) = response.limits.as_ref() {
                write_limits(out, limits)?;
            }
            out.flush()
        })
        .map_err(|error| format!("stdout: {error}"))
}

fn write_set_controls(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::SetControlsResponse,
    json: bool,
) -> Result<(), String> {
    let motd = response.motd.as_deref();
    let effective_motd = response.effective_motd.as_deref().or(motd);
    if json {
        #[derive(serde::Serialize)]
        struct JsonControls<'a> {
            mint_disabled: bool,
            melt_disabled: bool,
            motd: Option<&'a str>,
            effective_motd: Option<&'a str>,
        }
        let report = JsonControls {
            mint_disabled: response.mint_disabled,
            melt_disabled: response.melt_disabled,
            motd,
            effective_motd,
        };
        return write_json(out, &report);
    }
    write_controls_fields(out, response.mint_disabled, response.melt_disabled, motd, effective_motd)
        .and_then(|()| out.flush())
        .map_err(|error| format!("stdout: {error}"))
}

fn write_permission_granted(
    out: &mut dyn std::io::Write,
    public_id: database::types::Uuidv7,
    method: features::admin_permissions::Permission,
    expires_at: Option<&prost_types::Timestamp>,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonGranted {
            public_id: String,
            method: String,
            outcome: &'static str,
            expires_at: Option<String>,
        }
        let report = JsonGranted {
            public_id: public_id.to_string(),
            method: method.path(),
            outcome: "granted",
            expires_at: format_optional_timestamp(expires_at),
        };
        return write_json(out, &report);
    }
    write_line(out, "permission granted")
}

fn write_permission_revoked(
    out: &mut dyn std::io::Write,
    public_id: database::types::Uuidv7,
    method: features::admin_permissions::Permission,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonRevoked {
            public_id: String,
            method: String,
            outcome: &'static str,
        }
        let report = JsonRevoked {
            public_id: public_id.to_string(),
            method: method.path(),
            outcome: "revoked",
        };
        return write_json(out, &report);
    }
    write_line(out, "permission revoked")
}

fn write_mcp_token_created(
    out: &mut dyn std::io::Write,
    made: crate::proto::admin::CreateMcpTokenResponse,
    name: &database::queries::mcp_tokens::Name,
    expires_at: &prost_types::Timestamp,
    json: bool,
) -> Result<(), String> {
    let crate::proto::admin::CreateMcpTokenResponse { public_id, token } = made;
    let token = zeroize::Zeroizing::new(token);
    if json {
        #[derive(serde::Serialize)]
        struct JsonCreated<'a> {
            public_id: &'a str,
            name: &'a str,
            expires_at: Option<String>,
            token: &'a str,
        }
        let report = JsonCreated {
            public_id: &public_id,
            name,
            expires_at: format_optional_timestamp(Some(expires_at)),
            token: &token,
        };
        return write_json(out, &report);
    }
    write_line(
        out,
        format_args!("MCP token {public_id} created; it is shown only now:\n{}", token.as_str()),
    )
}

fn write_mcp_token_revoked(
    out: &mut dyn std::io::Write,
    public_id: &str,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonRevoked<'a> {
            public_id: &'a str,
            outcome: &'static str,
        }
        let report = JsonRevoked { public_id, outcome: "revoked" };
        return write_json(out, &report);
    }
    write_line(out, format_args!("MCP token {public_id} revoked"))
}

const fn mcp_token_state(
    token: &crate::proto::admin::McpToken,
) -> (&'static str, Option<&crate::proto::admin::Revocation>) {
    match &token.state {
        Some(crate::proto::admin::mcp_token::State::Active(())) => ("active", None),
        Some(crate::proto::admin::mcp_token::State::Expired(())) => ("expired", None),
        Some(crate::proto::admin::mcp_token::State::Revoked(revocation)) => {
            ("revoked", Some(revocation))
        },
        None => ("unknown", None),
    }
}

fn write_mcp_tokens_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListMcpTokensResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonMcpToken<'a> {
            public_id: &'a str,
            name: &'a str,
            state: &'static str,
            created_at: Option<String>,
            created_by: &'a str,
            expires_at: Option<String>,
            revoked_at: Option<String>,
            revoked_by: Option<&'a str>,
        }
        #[derive(serde::Serialize)]
        struct JsonMcpTokensList<'a> {
            tokens: Vec<JsonMcpToken<'a>>,
            next_after: Option<&'a str>,
        }
        let tokens = response
            .tokens
            .iter()
            .map(|token| {
                let (state, revocation) = mcp_token_state(token);
                JsonMcpToken {
                    public_id: &token.public_id,
                    name: &token.name,
                    state,
                    created_at: format_optional_timestamp(token.created_at.as_ref()),
                    created_by: &token.created_by,
                    expires_at: format_optional_timestamp(token.expires_at.as_ref()),
                    revoked_at: revocation
                        .and_then(|revoked| format_optional_timestamp(revoked.at.as_ref())),
                    revoked_by: revocation.map(|revoked| revoked.by.as_str()),
                }
            })
            .collect();
        let next_after = response.next_after.as_deref();
        return write_json(out, &JsonMcpTokensList { tokens, next_after });
    }
    if response.tokens.is_empty() {
        writeln!(out, "mcp_tokens: none").map_err(|error| format!("stdout: {error}"))?;
    }
    for token in &response.tokens {
        let (state, revocation) = mcp_token_state(token);
        let revocation = match revocation {
            Some(revoked) => format!(
                " revoked_at={} revoked_by={}",
                format_timestamp(revoked.at.as_ref()),
                revoked.by
            ),
            None => String::new(),
        };
        writeln!(
            out,
            "{} {state} name={} created_at={} created_by={} expires_at={}{revocation}",
            token.public_id,
            log_value(&token.name),
            format_timestamp(token.created_at.as_ref()),
            token.created_by,
            format_timestamp(token.expires_at.as_ref()),
        )
        .map_err(|error| format!("stdout: {error}"))?;
    }
    if let Some(next_after) = &response.next_after {
        writeln!(out, "next_after: {next_after}").map_err(|error| format!("stdout: {error}"))?;
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

fn proto_mcp_call_outcome(
    outcome: database::queries::mcp_calls::Outcome,
) -> crate::proto::admin::McpCallOutcome {
    let kind = match outcome {
        database::queries::mcp_calls::Outcome::Answered => {
            crate::proto::admin::mcp_call_outcome::Kind::Answered(())
        },
        database::queries::mcp_calls::Outcome::InvalidArguments => {
            crate::proto::admin::mcp_call_outcome::Kind::InvalidArguments(())
        },
        database::queries::mcp_calls::Outcome::Refused => {
            crate::proto::admin::mcp_call_outcome::Kind::Refused(())
        },
        database::queries::mcp_calls::Outcome::Forbidden => {
            crate::proto::admin::mcp_call_outcome::Kind::Forbidden(())
        },
        database::queries::mcp_calls::Outcome::Failed => {
            crate::proto::admin::mcp_call_outcome::Kind::Failed(())
        },
    };
    crate::proto::admin::McpCallOutcome { kind: Some(kind) }
}

const fn mcp_call_outcome_kind_label(outcome: crate::proto::admin::McpCallOutcome) -> &'static str {
    match outcome.kind {
        None => "unknown",
        Some(crate::proto::admin::mcp_call_outcome::Kind::Answered(())) => "answered",
        Some(crate::proto::admin::mcp_call_outcome::Kind::InvalidArguments(())) => {
            "invalid_arguments"
        },
        Some(crate::proto::admin::mcp_call_outcome::Kind::Refused(())) => "refused",
        Some(crate::proto::admin::mcp_call_outcome::Kind::Forbidden(())) => "forbidden",
        Some(crate::proto::admin::mcp_call_outcome::Kind::Failed(())) => "failed",
    }
}

fn format_mcp_call_arguments(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => {
            let mut escaped = String::with_capacity(text.len());
            for character in text.chars() {
                if character.is_control()
                    || matches!(
                        character,
                        '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                    )
                {
                    escaped.extend(character.escape_unicode());
                } else {
                    escaped.push(character);
                }
            }
            escaped
        },
        Err(_) => format!("0x{}", cashu::hex::encode_lowercase_slice(bytes)),
    }
}

fn json_mcp_call_arguments(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes)
        .unwrap_or_else(|_| serde_json::Value::String(format_mcp_call_arguments(bytes)))
}

fn write_mcp_calls_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListMcpCallsResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonMcpCall<'a> {
            id: i64,
            at: Option<String>,
            token_public_id: &'a str,
            token_name: &'a str,
            admin_public_id: &'a str,
            tool: &'a str,
            outcome: Option<&'static str>,
            commit: Option<&'a str>,
            trace_id: Option<String>,
            arguments: serde_json::Value,
        }
        #[derive(serde::Serialize)]
        struct JsonMcpCallsList<'a> {
            calls: Vec<JsonMcpCall<'a>>,
            next_after: Option<i64>,
            next_before: Option<i64>,
        }
        let calls = response
            .calls
            .iter()
            .map(|call| JsonMcpCall {
                id: call.id,
                at: format_optional_timestamp(call.at.as_ref()),
                token_public_id: &call.token_public_id,
                token_name: &call.token_name,
                admin_public_id: &call.admin_public_id,
                tool: &call.tool,
                outcome: call.outcome.map(mcp_call_outcome_kind_label),
                commit: call.commit.as_deref(),
                trace_id: call.trace_id.as_deref().map(cashu::hex::encode_lowercase_slice),
                arguments: json_mcp_call_arguments(&call.arguments),
            })
            .collect();
        return write_json(
            out,
            &JsonMcpCallsList {
                calls,
                next_after: response.next_after,
                next_before: response.next_before,
            },
        );
    }
    if response.calls.is_empty() {
        writeln!(out, "mcp_calls: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for call in &response.calls {
            let at = format_timestamp(call.at.as_ref());
            let outcome = call.outcome.map_or("unanswered", mcp_call_outcome_kind_label);
            let commit = call.commit.as_deref().unwrap_or("-");
            let trace = call
                .trace_id
                .as_deref()
                .map_or_else(|| "-".to_owned(), cashu::hex::encode_lowercase_slice);
            let arguments = format_mcp_call_arguments(&call.arguments);
            writeln!(
                out,
                "id={} at={at} token={} token_name={} admin={} tool={} outcome={outcome} \
                 commit={commit} trace={trace} arguments={arguments}",
                call.id,
                call.token_public_id,
                log_value(&call.token_name),
                call.admin_public_id,
                call.tool,
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    write_paged_list_cursors(
        out,
        &PagedListCursors { next_after: response.next_after, next_before: response.next_before },
    )
}

struct PagedListCursors {
    next_after: Option<i64>,
    next_before: Option<i64>,
}

fn write_paged_list_cursors(
    out: &mut dyn std::io::Write,
    cursors: &PagedListCursors,
) -> Result<(), String> {
    if let Some(next_after) = cursors.next_after {
        writeln!(out, "next_after: {next_after}").map_err(|error| format!("stdout: {error}"))?;
    }
    if let Some(next_before) = cursors.next_before {
        writeln!(out, "next_before: {next_before}").map_err(|error| format!("stdout: {error}"))?;
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

struct DecodedPagedListQuery {
    order: Option<crate::proto::admin::AdminLogOrder>,
    after: Option<i64>,
    before: Option<i64>,
    page_size: Option<u32>,
}

fn push_paged_list_query_parts(parts: &mut Vec<String>, query: &DecodedPagedListQuery) {
    if let Some(direction) = query.order.and_then(|order| order.direction) {
        let label = match direction {
            crate::proto::admin::admin_log_order::Direction::Asc(()) => "asc",
            crate::proto::admin::admin_log_order::Direction::Desc(()) => "desc",
        };
        parts.push(format!("order={label}"));
    }
    if let Some(after) = query.after {
        parts.push(format!("after={after}"));
    }
    if let Some(before) = query.before {
        parts.push(format!("before={before}"));
    }
    if let Some(page_size) = query.page_size {
        parts.push(format!("page_size={page_size}"));
    }
}

struct DecodedTimeRange {
    from: Option<prost_types::Timestamp>,
    to: Option<prost_types::Timestamp>,
}

fn push_time_range_query_parts(parts: &mut Vec<String>, range: &DecodedTimeRange) {
    if let Some(from) = range.from {
        parts.push(format!("from={}", format_timestamp(Some(&from))));
    }
    if let Some(to) = range.to {
        parts.push(format!("to={}", format_timestamp(Some(&to))));
    }
}

struct ProtoPagedListFields {
    order: crate::proto::admin::AdminLogOrder,
    after: Option<i64>,
    before: Option<i64>,
    page_size: Option<u32>,
}

fn proto_paged_list_fields<Id: PagedListCursor>(
    order: PagedListOrder<Id>,
    page_size: Option<database::queries::admin_logs::PageSize>,
) -> ProtoPagedListFields {
    let (direction, after, before) = match order {
        PagedListOrder::Asc { after } => {
            (crate::proto::admin::admin_log_order::Direction::Asc(()), after, None)
        },
        PagedListOrder::Desc { before } => {
            (crate::proto::admin::admin_log_order::Direction::Desc(()), None, before)
        },
    };
    let after = after.map(Id::as_i64);
    let before = before.map(Id::as_i64);
    let page_size = page_size.map(|size| u32::from(size.get().get()));
    assert!(after.is_none() || before.is_none());
    if let Some(after) = after {
        assert!(after > 0);
    }
    if let Some(before) = before {
        assert!(before > 0);
    }
    if let Some(page_size) = page_size {
        assert!(page_size >= 1);
        assert!(page_size <= u32::from(database::queries::admin_logs::PAGE_ROWS_MAX.get()));
    }
    ProtoPagedListFields {
        order: crate::proto::admin::AdminLogOrder { direction: Some(direction) },
        after,
        before,
        page_size,
    }
}

fn write_cron_set(
    out: &mut dyn std::io::Write,
    key: &str,
    enabled: bool,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonCronSet<'a> {
            key: &'a str,
            enabled: bool,
        }
        return write_json(out, &JsonCronSet { key, enabled });
    }
    let label = if enabled { "enabled" } else { "disabled" };
    write_line(out, format_args!("cron {key}: {label}"))
}

fn write_keyset_rotated(
    out: &mut dyn std::io::Write,
    rotated: &crate::proto::admin::RotateKeysetResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonRotated<'a> {
            keyset_id: &'a str,
            unit: &'static str,
            derivation_index: u32,
            input_fee_parts_per_thousand: u32,
        }
        let unit = match rotated.unit {
            Some(crate::proto::admin::rotate_keyset_response::Unit::Sat(())) => "sat",
            None => "unknown",
        };
        let report = JsonRotated {
            keyset_id: &rotated.keyset_id,
            unit,
            derivation_index: rotated.derivation_index,
            input_fee_parts_per_thousand: rotated.input_fee_parts_per_thousand,
        };
        return write_json(out, &report);
    }
    write_line(
        out,
        format_args!(
            "rotated to {} index={} fee_ppk={}",
            rotated.keyset_id, rotated.derivation_index, rotated.input_fee_parts_per_thousand
        ),
    )
}

const NO_RECONCILE_OUTCOME: &str = "the server accepted the reconciliation but didn't say how it \
     ended; check `serialmint admin melts list-pending`";

fn write_melt_reconciled(
    out: &mut dyn std::io::Write,
    id: i64,
    response: crate::proto::admin::ReconcileStuckMeltResponse,
    json: bool,
) -> Result<(), String> {
    let (outcome, change_count) = match response.outcome {
        Some(crate::proto::admin::reconcile_stuck_melt_response::Outcome::Settled(settled)) => {
            ("settled", Some(settled.change_count))
        },
        Some(crate::proto::admin::reconcile_stuck_melt_response::Outcome::Failed(())) => {
            ("failed", None)
        },
        None => return Err(NO_RECONCILE_OUTCOME.to_owned()),
    };
    if json {
        #[derive(serde::Serialize)]
        struct JsonReconciled {
            id: i64,
            outcome: &'static str,
            change_count: Option<u32>,
        }
        return write_json(out, &JsonReconciled { id, outcome, change_count });
    }
    match change_count {
        Some(count) => write_line(out, format_args!("melt {id} {outcome} (change_count={count})")),
        None => write_line(out, format_args!("melt {id} {outcome}")),
    }
}

fn write_message_outcome(
    out: &mut dyn std::io::Write,
    id: i64,
    outcome: &'static str,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonMessageOutcome {
            id: i64,
            outcome: &'static str,
        }
        return write_json(out, &JsonMessageOutcome { id, outcome });
    }
    write_line(out, format_args!("message {id} {outcome}"))
}

fn write_whoami(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::WhoAmIResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonWhoAmI<'a> {
            public_id: &'a str,
            password_must_change: bool,
            totp_on: bool,
            permissions: &'a [String],
        }
        return write_json(
            out,
            &JsonWhoAmI {
                public_id: &response.public_id,
                password_must_change: response.password_must_change,
                totp_on: response.totp_on,
                permissions: &response.permissions,
            },
        );
    }
    write_whoami_lines(out, response).map_err(|error| format!("stdout: {error}"))
}

fn write_whoami_lines(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::WhoAmIResponse,
) -> std::io::Result<()> {
    writeln!(out, "public_id: {}", response.public_id)?;
    if response.password_must_change {
        writeln!(out, "password_must_change: true (run `serialmint admin change-password`)")?;
    }
    writeln!(out, "totp_on: {}", response.totp_on)?;
    if response.permissions.is_empty() {
        writeln!(out, "permissions: none")?;
    } else {
        writeln!(out, "permissions:")?;
        for path in &response.permissions {
            let name = database::queries::admin_logs::Method::name_of_path(path);
            writeln!(out, "  {}", name.unwrap_or(path))?;
        }
    }
    out.flush()
}

fn write_activity(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::GetActivityResponse,
    json: bool,
) -> Result<(), String> {
    if response.days.len() > usize::from(database::queries::activity::DAYS.get()) {
        return Err("activity: server exceeded the day limit".to_owned());
    }
    let Some(errors) = response.errors.as_ref() else {
        return Err("activity: server omitted the error counts".to_owned());
    };
    if json {
        #[derive(serde::Serialize)]
        struct JsonDay {
            start: String,
            mints: u64,
            minted_satoshis: u64,
            melts: u64,
            melted_satoshis: u64,
            melt_fees_satoshis: u64,
        }
        #[derive(serde::Serialize)]
        struct JsonErrors {
            failed_cron_runs: u64,
            dead_messages: u64,
            unavailable_payments: u64,
        }
        #[derive(serde::Serialize)]
        struct JsonActivity {
            days: Vec<JsonDay>,
            errors: JsonErrors,
        }
        let days = response
            .days
            .iter()
            .map(|day| JsonDay {
                start: format_timestamp(day.start.as_ref()),
                mints: day.mints,
                minted_satoshis: day.minted_satoshis,
                melts: day.melts,
                melted_satoshis: day.melted_satoshis,
                melt_fees_satoshis: day.melt_fees_satoshis,
            })
            .collect();
        let errors = JsonErrors {
            failed_cron_runs: errors.failed_cron_runs,
            dead_messages: errors.dead_messages,
            unavailable_payments: errors.unavailable_payments,
        };
        return write_json(out, &JsonActivity { days, errors });
    }
    write_activity_lines(out, &response.days, errors).map_err(|error| format!("stdout: {error}"))
}

fn write_activity_lines(
    out: &mut dyn std::io::Write,
    days: &[crate::proto::admin::ActivityDay],
    errors: &crate::proto::admin::ActivityErrors,
) -> std::io::Result<()> {
    for day in days {
        let start = format_timestamp(day.start.as_ref());
        let date = start.split_once('T').map_or(start.as_str(), |(date, _)| date);
        writeln!(
            out,
            "day={date} mints={} minted={} melts={} melted={} melt_fees={}",
            day.mints, day.minted_satoshis, day.melts, day.melted_satoshis, day.melt_fees_satoshis,
        )?;
    }
    writeln!(out, "failed_cron_runs_24h: {}", errors.failed_cron_runs)?;
    writeln!(out, "dead_messages: {}", errors.dead_messages)?;
    writeln!(out, "unavailable_payments_24h: {}", errors.unavailable_payments)?;
    out.flush()
}

fn write_admins_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListAdminsResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonAdmin<'a> {
            public_id: &'a str,
            email: &'a str,
            created_at: Option<String>,
            deactivated_at: Option<String>,
            active: bool,
        }
        #[derive(serde::Serialize)]
        struct JsonAdminsList<'a> {
            admins: Vec<JsonAdmin<'a>>,
            next_after: Option<i64>,
        }
        let admins = response
            .admins
            .iter()
            .map(|admin| JsonAdmin {
                public_id: &admin.public_id,
                email: &admin.email,
                created_at: format_optional_timestamp(admin.created_at.as_ref()),
                deactivated_at: format_optional_timestamp(admin.deactivated_at.as_ref()),
                active: admin.deactivated_at.is_none(),
            })
            .collect();
        return write_json(out, &JsonAdminsList { admins, next_after: response.next_after });
    }
    if response.admins.is_empty() {
        writeln!(out, "admins: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for admin in &response.admins {
            let created_at = format_timestamp(admin.created_at.as_ref());
            let status = match admin.deactivated_at.as_ref() {
                Some(ts) => format!("deactivated at={}", format_timestamp(Some(ts))),
                None => "active".to_owned(),
            };
            writeln!(
                out,
                "{} email={} created_at={created_at} {status}",
                admin.public_id, admin.email
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    if let Some(next_after) = response.next_after {
        writeln!(out, "next_after: {next_after}").map_err(|error| format!("stdout: {error}"))?;
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

enum DecodedPermissionExpiry<'a> {
    At(&'a prost_types::Timestamp),
    Never,
    Unknown,
}

enum DecodedPermissionGranter<'a> {
    AtCreation,
    Host,
    GrantedBy { by: &'a str, expiry: DecodedPermissionExpiry<'a> },
    Unknown,
}

struct DecodedPermissionRevocation<'a> {
    at: Option<&'a prost_types::Timestamp>,
    by: &'a str,
}

struct DecodedPermission<'a> {
    granter: DecodedPermissionGranter<'a>,
    revocation: Option<DecodedPermissionRevocation<'a>>,
}

fn decode_permission(permission: &crate::proto::admin::Permission) -> DecodedPermission<'_> {
    let granter = match permission.granter.as_ref() {
        Some(crate::proto::admin::permission::Granter::AtCreation(())) => {
            DecodedPermissionGranter::AtCreation
        },
        Some(crate::proto::admin::permission::Granter::Host(())) => DecodedPermissionGranter::Host,
        Some(crate::proto::admin::permission::Granter::GrantedBy(by)) => {
            let expiry = match by.expiry.as_ref() {
                Some(crate::proto::admin::granted_by::Expiry::ExpiresAt(ts)) => {
                    DecodedPermissionExpiry::At(ts)
                },
                Some(crate::proto::admin::granted_by::Expiry::Never(())) => {
                    DecodedPermissionExpiry::Never
                },
                None => DecodedPermissionExpiry::Unknown,
            };
            DecodedPermissionGranter::GrantedBy { by: by.by.as_str(), expiry }
        },
        None => DecodedPermissionGranter::Unknown,
    };
    let revocation = permission.revocation.as_ref().map(|revoked| DecodedPermissionRevocation {
        at: revoked.at.as_ref(),
        by: revoked.by.as_str(),
    });
    DecodedPermission { granter, revocation }
}

fn write_permissions_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListPermissionsResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonPermission<'a> {
            method: &'a str,
            granted_at: Option<String>,
            granter: &'static str,
            granted_by: Option<&'a str>,
            expiry: Option<&'static str>,
            expires_at: Option<String>,
            revoked_at: Option<String>,
            revoked_by: Option<&'a str>,
            retired: bool,
        }
        #[derive(serde::Serialize)]
        struct JsonPermissionsList<'a> {
            permissions: Vec<JsonPermission<'a>>,
            next_after: Option<i64>,
        }
        let permissions = response
            .permissions
            .iter()
            .map(|permission| {
                let decoded = decode_permission(permission);
                let (granter, granted_by, expiry, expires_at) = match decoded.granter {
                    DecodedPermissionGranter::AtCreation => ("at_creation", None, None, None),
                    DecodedPermissionGranter::Host => ("host", None, None, None),
                    DecodedPermissionGranter::GrantedBy { by, expiry } => {
                        let (expiry, expires_at) = match expiry {
                            DecodedPermissionExpiry::At(ts) => {
                                ("at", format_optional_timestamp(Some(ts)))
                            },
                            DecodedPermissionExpiry::Never => ("never", None),
                            DecodedPermissionExpiry::Unknown => ("unknown", None),
                        };
                        ("granted_by", Some(by), Some(expiry), expires_at)
                    },
                    DecodedPermissionGranter::Unknown => ("unknown", None, None, None),
                };
                let (revoked_at, revoked_by) = match decoded.revocation {
                    Some(revoked) => (format_optional_timestamp(revoked.at), Some(revoked.by)),
                    None => (None, None),
                };
                JsonPermission {
                    method: &permission.method,
                    granted_at: format_optional_timestamp(permission.granted_at.as_ref()),
                    granter,
                    granted_by,
                    expiry,
                    expires_at,
                    revoked_at,
                    revoked_by,
                    retired: permission.retired,
                }
            })
            .collect();
        return write_json(
            out,
            &JsonPermissionsList { permissions, next_after: response.next_after },
        );
    }
    if response.permissions.is_empty() {
        writeln!(out, "permissions: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for permission in &response.permissions {
            let decoded = decode_permission(permission);
            let granted_at = format_timestamp(permission.granted_at.as_ref());
            let granter = match decoded.granter {
                DecodedPermissionGranter::AtCreation => "at_creation".to_owned(),
                DecodedPermissionGranter::Host => "host".to_owned(),
                DecodedPermissionGranter::GrantedBy { by, expiry } => {
                    let expiry = match expiry {
                        DecodedPermissionExpiry::At(ts) => {
                            format!("expires_at={}", format_timestamp(Some(ts)))
                        },
                        DecodedPermissionExpiry::Never => "never".to_owned(),
                        DecodedPermissionExpiry::Unknown => "unknown".to_owned(),
                    };
                    format!("by={by} ({expiry})")
                },
                DecodedPermissionGranter::Unknown => "-".to_owned(),
            };
            let revocation = match decoded.revocation {
                Some(revoked) => format!(
                    " revoked_at={} revoked_by={}",
                    format_timestamp(revoked.at),
                    revoked.by
                ),
                None => String::new(),
            };
            let retired = if permission.retired { " retired" } else { "" };
            writeln!(
                out,
                "{} granted_at={granted_at} {granter}{revocation}{retired}",
                permission.method
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    if let Some(next_after) = response.next_after {
        writeln!(out, "next_after: {next_after}").map_err(|error| format!("stdout: {error}"))?;
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

enum DecodedCronSwitch<'a> {
    Default { enabled: bool },
    Changed { enabled: bool, at: Option<&'a prost_types::Timestamp>, by: &'a str },
    Unknown,
}

fn decode_cron_switch(
    cron: &crate::proto::admin::Cron,
    server_default: bool,
) -> DecodedCronSwitch<'_> {
    match cron.switch.as_ref() {
        Some(crate::proto::admin::cron::Switch::NeverChanged(())) => {
            DecodedCronSwitch::Default { enabled: cron.default_enabled.unwrap_or(server_default) }
        },
        Some(crate::proto::admin::cron::Switch::Changed(change)) => DecodedCronSwitch::Changed {
            enabled: change.enabled,
            at: change.at.as_ref(),
            by: change.by.as_str(),
        },
        None => DecodedCronSwitch::Unknown,
    }
}

struct DecodedCronRun<'a> {
    outcome: &'static str,
    slot: &'a prost_types::Timestamp,
    started_at: &'a prost_types::Timestamp,
    deadline: &'a prost_types::Timestamp,
    finished_at: Option<&'a prost_types::Timestamp>,
    error: Option<&'a str>,
}

enum DecodedCronLatestRun<'a> {
    None,
    Unknown(Option<&'a crate::proto::admin::CronRun>),
    Known(DecodedCronRun<'a>),
}

fn decode_cron_latest_run(cron: &crate::proto::admin::Cron) -> DecodedCronLatestRun<'_> {
    let Some(run) = cron.latest_run.as_ref() else {
        return match cron.default_enabled {
            Some(_) => DecodedCronLatestRun::None,
            None => DecodedCronLatestRun::Unknown(None),
        };
    };
    let (Some(outcome), Some(slot), Some(started_at), Some(deadline)) = (
        cron_run_outcome_label(run),
        run.slot.as_ref(),
        run.started_at.as_ref(),
        run.deadline.as_ref(),
    ) else {
        return DecodedCronLatestRun::Unknown(Some(run));
    };
    DecodedCronLatestRun::Known(DecodedCronRun {
        outcome,
        slot,
        started_at,
        deadline,
        finished_at: run.finished_at.as_ref(),
        error: run.error.as_deref(),
    })
}

fn cron_run_outcome_label(run: &crate::proto::admin::CronRun) -> Option<&'static str> {
    let outcome = crate::proto::admin::CronRunOutcome::try_from(run.outcome);
    match (outcome, run.finished_at, run.error.as_deref()) {
        (Ok(crate::proto::admin::CronRunOutcome::Running), None, None) => Some("running"),
        (Ok(crate::proto::admin::CronRunOutcome::Success), Some(_), None) => Some("success"),
        (Ok(crate::proto::admin::CronRunOutcome::Failure), Some(_), Some(error))
            if !error.is_empty() =>
        {
            Some("failure")
        },
        (Ok(crate::proto::admin::CronRunOutcome::Interrupted), Some(_), None) => {
            Some("interrupted")
        },
        (Ok(crate::proto::admin::CronRunOutcome::Abandoned), Some(_), None) => Some("abandoned"),
        _ => None,
    }
}

fn write_crons_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListCronsResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonCronRun<'a> {
            outcome: &'static str,
            slot: Option<String>,
            started_at: Option<String>,
            deadline: Option<String>,
            finished_at: Option<String>,
            error: Option<&'a str>,
        }
        #[derive(serde::Serialize)]
        struct JsonCron<'a> {
            key: &'a str,
            interval: Option<String>,
            timeout: Option<String>,
            enabled: Option<bool>,
            default_enabled: Option<bool>,
            switch: &'static str,
            changed_at: Option<String>,
            changed_by: Option<&'a str>,
            latest_run: Option<JsonCronRun<'a>>,
        }
        #[derive(serde::Serialize)]
        struct JsonCronsList<'a> {
            enabled_by_default: bool,
            crons: Vec<JsonCron<'a>>,
        }
        let crons = response
            .crons
            .iter()
            .map(|cron| {
                let (enabled, switch, changed_at, changed_by) =
                    match decode_cron_switch(cron, response.enabled_by_default) {
                        DecodedCronSwitch::Default { enabled } => {
                            (Some(enabled), "default", None, None)
                        },
                        DecodedCronSwitch::Changed { enabled, at, by } => {
                            (Some(enabled), "changed", format_optional_timestamp(at), Some(by))
                        },
                        DecodedCronSwitch::Unknown => (None, "unknown", None, None),
                    };
                let latest_run = match decode_cron_latest_run(cron) {
                    DecodedCronLatestRun::None => None,
                    DecodedCronLatestRun::Unknown(run) => Some(JsonCronRun {
                        outcome: "unknown",
                        slot: run.and_then(|run| format_optional_timestamp(run.slot.as_ref())),
                        started_at: run
                            .and_then(|run| format_optional_timestamp(run.started_at.as_ref())),
                        deadline: run
                            .and_then(|run| format_optional_timestamp(run.deadline.as_ref())),
                        finished_at: run
                            .and_then(|run| format_optional_timestamp(run.finished_at.as_ref())),
                        error: run.and_then(|run| run.error.as_deref()),
                    }),
                    DecodedCronLatestRun::Known(run) => Some(JsonCronRun {
                        outcome: run.outcome,
                        slot: format_optional_timestamp(Some(run.slot)),
                        started_at: format_optional_timestamp(Some(run.started_at)),
                        deadline: format_optional_timestamp(Some(run.deadline)),
                        finished_at: format_optional_timestamp(run.finished_at),
                        error: run.error,
                    }),
                };
                JsonCron {
                    key: &cron.key,
                    interval: format_optional_duration(cron.interval.as_ref()),
                    timeout: format_optional_duration(cron.timeout.as_ref()),
                    enabled,
                    default_enabled: cron.default_enabled,
                    switch,
                    changed_at,
                    changed_by,
                    latest_run,
                }
            })
            .collect();
        return write_json(
            out,
            &JsonCronsList { enabled_by_default: response.enabled_by_default, crons },
        );
    }
    if response.crons.is_empty() {
        writeln!(out, "crons: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for cron in &response.crons {
            let state = format_cron_switch(cron, response.enabled_by_default);
            let latest_run = format_latest_run(cron);
            writeln!(
                out,
                "{} interval={} timeout={} {state} {latest_run}",
                cron.key,
                format_duration(cron.interval.as_ref()),
                format_duration(cron.timeout.as_ref()),
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

fn keyset_unit_label(unit: Option<crate::proto::admin::keyset::Unit>) -> &'static str {
    match unit {
        Some(crate::proto::admin::keyset::Unit::Sat(())) => "sat",
        None => "unknown",
    }
}

fn decode_keyset_status(
    status: Option<&crate::proto::admin::keyset::Status>,
) -> (&'static str, Option<&prost_types::Timestamp>) {
    match status {
        Some(crate::proto::admin::keyset::Status::Active(())) => ("active", None),
        Some(crate::proto::admin::keyset::Status::DeactivatedAt(ts)) => ("inactive", Some(ts)),
        None => ("unknown", None),
    }
}

fn write_keysets_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListKeysetsResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonKeyset<'a> {
            keyset_id: &'a str,
            unit: &'static str,
            derivation_index: u32,
            input_fee_parts_per_thousand: u32,
            state: &'static str,
            created_at: Option<String>,
            deactivated_at: Option<String>,
        }
        #[derive(serde::Serialize)]
        struct JsonKeysetsList<'a> {
            keysets: Vec<JsonKeyset<'a>>,
        }
        let keysets = response
            .keysets
            .iter()
            .map(|keyset| {
                let unit = keyset_unit_label(keyset.unit);
                let (state, deactivated_at) = decode_keyset_status(keyset.status.as_ref());
                JsonKeyset {
                    keyset_id: &keyset.keyset_id,
                    unit,
                    derivation_index: keyset.derivation_index,
                    input_fee_parts_per_thousand: keyset.input_fee_parts_per_thousand,
                    state,
                    created_at: format_optional_timestamp(keyset.created_at.as_ref()),
                    deactivated_at: format_optional_timestamp(deactivated_at),
                }
            })
            .collect();
        return write_json(out, &JsonKeysetsList { keysets });
    }
    if response.keysets.is_empty() {
        writeln!(out, "keysets: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for keyset in &response.keysets {
            let unit = keyset_unit_label(keyset.unit);
            let (state, deactivated_at) = decode_keyset_status(keyset.status.as_ref());
            let deactivated = deactivated_at.map_or_else(String::new, |ts| {
                format!(" deactivated_at={}", format_timestamp(Some(ts)))
            });
            let created_at = format_timestamp(keyset.created_at.as_ref());
            writeln!(
                out,
                "{} unit={unit} index={} fee_ppk={} state={state} \
                 created_at={created_at}{deactivated}",
                keyset.keyset_id, keyset.derivation_index, keyset.input_fee_parts_per_thousand,
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

fn write_logs_list(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListAdminLogsResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonAdminLog<'a> {
            id: i64,
            at: Option<String>,
            method: &'a str,
            response_code: Option<i32>,
            code: String,
            admin_public_id: Option<&'a str>,
            session_id: Option<i64>,
            commit: Option<&'a str>,
            trace_id: Option<String>,
            request_summary: String,
        }
        #[derive(serde::Serialize)]
        struct JsonLogsList<'a> {
            logs: Vec<JsonAdminLog<'a>>,
            next_after: Option<i64>,
            next_before: Option<i64>,
        }
        let logs = response
            .logs
            .iter()
            .map(|log| JsonAdminLog {
                id: log.id,
                at: format_optional_timestamp(log.at.as_ref()),
                method: &log.method,
                response_code: log.response_code,
                code: format_grpc_code(log.response_code),
                admin_public_id: log
                    .session
                    .as_ref()
                    .map(|session| session.admin_public_id.as_str()),
                session_id: log.session.as_ref().map(|session| session.id),
                commit: log.commit.as_deref(),
                trace_id: log.trace_id.as_deref().map(cashu::hex::encode_lowercase_slice),
                request_summary: decode_request_body(&log.method, &log.request_body),
            })
            .collect();
        return write_json(
            out,
            &JsonLogsList {
                logs,
                next_after: response.next_after,
                next_before: response.next_before,
            },
        );
    }
    if response.logs.is_empty() {
        writeln!(out, "logs: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for log in &response.logs {
            let at = format_timestamp(log.at.as_ref());
            let code = format_grpc_code(log.response_code);
            let (admin, session) = match log.session.as_ref() {
                Some(session) => (session.admin_public_id.as_str(), session.id.to_string()),
                None => ("-", "-".to_owned()),
            };
            let commit = log.commit.as_deref().unwrap_or("-");
            let trace = log
                .trace_id
                .as_deref()
                .map_or_else(|| "-".to_owned(), cashu::hex::encode_lowercase_slice);
            let body = decode_request_body(&log.method, &log.request_body);
            writeln!(
                out,
                "id={} at={at} method={} code={code} admin={admin} session={session} \
                 commit={commit} trace={trace} {body}",
                log.id, log.method,
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    write_paged_list_cursors(
        out,
        &PagedListCursors { next_after: response.next_after, next_before: response.next_before },
    )
}

fn outbox_state_label(value: i32) -> &'static str {
    match crate::proto::admin::OutboxState::try_from(value) {
        Ok(crate::proto::admin::OutboxState::Live) => "live",
        Ok(crate::proto::admin::OutboxState::Dead) => "dead",
        Ok(crate::proto::admin::OutboxState::Expired) => "expired",
        Ok(crate::proto::admin::OutboxState::Finished) => "finished",
        Ok(crate::proto::admin::OutboxState::Unspecified) | Err(_) => "unspecified",
    }
}

fn write_melts_list_pending(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListPendingMeltsResponse,
    json: bool,
) -> Result<(), String> {
    let next_after = response
        .next_after
        .as_ref()
        .map(|cursor| MeltCursor::try_from(cursor).map(|cursor| cursor.to_string()))
        .transpose()?;
    if json {
        #[derive(serde::Serialize)]
        struct JsonPendingMelt<'a> {
            id: i64,
            unit: &'a str,
            amount: u64,
            fee_reserve: u64,
            payment_hash: &'a str,
            pay_message_id: i64,
            outbox_state: &'static str,
            dead_revivals: Option<u32>,
            created_at: Option<String>,
            pending_at: Option<String>,
            expires_at: Option<String>,
            quote_digest: &'a str,
            state_version: u32,
        }
        #[derive(serde::Serialize)]
        struct JsonPendingMeltsList<'a> {
            melts: Vec<JsonPendingMelt<'a>>,
            next_after: Option<String>,
        }
        let melts = response
            .melts
            .iter()
            .map(|melt| JsonPendingMelt {
                id: melt.id,
                unit: &melt.unit,
                amount: melt.amount,
                fee_reserve: melt.fee_reserve,
                payment_hash: &melt.payment_hash,
                pay_message_id: melt.pay_message_id,
                outbox_state: outbox_state_label(melt.outbox_state),
                dead_revivals: melt.dead_revivals,
                created_at: format_optional_timestamp(melt.created_at.as_ref()),
                pending_at: format_optional_timestamp(melt.pending_at.as_ref()),
                expires_at: format_optional_timestamp(melt.expires_at.as_ref()),
                quote_digest: &melt.quote_digest,
                state_version: melt.state_version,
            })
            .collect();
        return write_json(out, &JsonPendingMeltsList { melts, next_after });
    }
    if response.melts.is_empty() {
        writeln!(out, "pending_melts: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for melt in &response.melts {
            let outbox_state = outbox_state_label(melt.outbox_state);
            let revivals = melt
                .dead_revivals
                .map_or_else(String::new, |count| format!(" dead_revivals={count}"));
            writeln!(
                out,
                "id={} unit={} amount={} fee_reserve={} hash={} pay_message_id={} \
                 outbox_state={outbox_state}{revivals} pending_at={} expires_at={} \
                 quote_digest={} state_version={}",
                melt.id,
                melt.unit,
                melt.amount,
                melt.fee_reserve,
                melt.payment_hash,
                melt.pay_message_id,
                format_timestamp(melt.pending_at.as_ref()),
                format_timestamp(melt.expires_at.as_ref()),
                melt.quote_digest,
                melt.state_version,
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    if let Some(next) = next_after {
        writeln!(out, "next_after: {next}").map_err(|error| format!("stdout: {error}"))?;
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

fn write_messages_list_dead(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::ListDeadMessagesResponse,
    json: bool,
) -> Result<(), String> {
    if json {
        #[derive(serde::Serialize)]
        struct JsonDeadMessage<'a> {
            id: i64,
            address: &'a str,
            attempts: u32,
            revivals: u32,
            created_at: Option<String>,
            dead_at: Option<String>,
            expires_at: Option<String>,
            last_error: &'a str,
            payload: &'a str,
        }
        #[derive(serde::Serialize)]
        struct JsonDeadMessagesList<'a> {
            messages: Vec<JsonDeadMessage<'a>>,
            next_after: Option<i64>,
        }
        let messages = response
            .messages
            .iter()
            .map(|message| JsonDeadMessage {
                id: message.id,
                address: &message.address,
                attempts: message.attempts,
                revivals: message.revivals,
                created_at: format_optional_timestamp(message.created_at.as_ref()),
                dead_at: format_optional_timestamp(message.dead_at.as_ref()),
                expires_at: format_optional_timestamp(message.expires_at.as_ref()),
                last_error: &message.last_error,
                payload: &message.payload,
            })
            .collect();
        return write_json(
            out,
            &JsonDeadMessagesList { messages, next_after: response.next_after },
        );
    }
    if response.messages.is_empty() {
        writeln!(out, "dead_messages: none").map_err(|error| format!("stdout: {error}"))?;
    } else {
        for message in &response.messages {
            writeln!(
                out,
                "id={} address={} attempts={} revivals={} dead_at={} error={} payload={}",
                message.id,
                message.address,
                message.attempts,
                message.revivals,
                format_timestamp(message.dead_at.as_ref()),
                message.last_error,
                message.payload,
            )
            .map_err(|error| format!("stdout: {error}"))?;
        }
    }
    if let Some(next_after) = response.next_after {
        writeln!(out, "next_after: {next_after}").map_err(|error| format!("stdout: {error}"))?;
    }
    out.flush().map_err(|error| format!("stdout: {error}"))
}

#[derive(serde::Serialize)]
struct JsonPayingAccount {
    status: &'static str,
    satoshis: Option<u64>,
}

impl JsonPayingAccount {
    const fn from_response(
        account: crate::proto::admin::get_solvency_response::PayingAccount,
    ) -> Self {
        let (status, satoshis) = match account {
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnset(()) => {
                ("unset", None)
            },
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnavailable(
                (),
            ) => ("unavailable", None),
            crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountSatoshis(
                satoshis,
            ) => ("available", Some(satoshis)),
        };
        Self { status, satoshis }
    }
}

fn write_solvency(
    out: &mut dyn std::io::Write,
    response: &crate::proto::admin::GetSolvencyResponse,
    json: bool,
) -> std::io::Result<std::process::ExitCode> {
    let invalid = |message| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    let channel = match response.channel_balance {
        Some(crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(amount)) => {
            Some(amount)
        },
        Some(crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(())) => None,
        None => return Err(invalid("server omitted channel balance status")),
    };
    let limit = database::queries::keysets::KEYSET_COUNT_MAX_USIZE;
    if response.keysets.len() > limit || response.ledger_anomalies.len() > limit {
        return Err(invalid("server exceeded keyset limit"));
    }
    let liabilities = response.total_liabilities_satoshis;
    if let Some(total) = liabilities
        && response.total_outstanding_satoshis.checked_add(response.paid_unminted_satoshis)
            != Some(total)
    {
        return Err(invalid("inconsistent liabilities"));
    }
    let evaluated = match (channel, liabilities, response.evaluation) {
        (Some(local), Some(total), Some(evaluation)) => {
            let reserves = evaluation.total_reserves_satoshis;
            let deficit = evaluation.deficit_satoshis;
            let channel_limbo = evaluation.limbo.map_or(0, |limbo| limbo.channel_limbo_satoshis);
            let balances = features::solvency::LndBalances {
                channel_local_satoshis: local,
                channel_pending_open_satoshis: evaluation.channel_pending_open_satoshis,
                channel_unsettled_satoshis: evaluation.channel_unsettled_satoshis,
                channel_limbo_satoshis: channel_limbo,
                onchain_confirmed_satoshis: evaluation.onchain_confirmed_satoshis,
                onchain_unconfirmed_satoshis: evaluation.onchain_unconfirmed_satoshis,
            };
            let expected = balances
                .evaluate(total, response.ledger_anomalies.len())
                .map_err(|_| invalid("reserve total overflow"))?;
            let uncovered_matches = evaluation.limbo.is_none_or(|limbo| {
                limbo.uncovered_deficit_satoshis == expected.uncovered_deficit_satoshis()
            });
            if reserves != expected.total_reserves_satoshis()
                || deficit != expected.deficit_satoshis()
                || !uncovered_matches
                || evaluation.solvent != expected.is_solvent()
            {
                return Err(invalid("inconsistent solvency evaluation"));
            }
            if evaluation.limbo.is_none() {
                assert!(!matches!(
                    expected.status(),
                    features::solvency::SolvencyStatus::LimboCovered { .. }
                ));
            }
            Some((local, total, evaluation, expected))
        },
        (_, None | Some(_), None) => None,
        _ => return Err(invalid("incomplete solvency evaluation")),
    };
    let healthy = evaluated.is_some_and(|(_, _, evaluation, _)| {
        evaluation.solvent && response.ledger_anomalies.is_empty()
    });
    let exit_code =
        if healthy { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE };
    if json {
        #[derive(serde::Serialize)]
        #[expect(clippy::struct_field_names, reason = "JSON keys carry satoshis unit")]
        struct JsonExcludedReserves {
            channel_pending_open_satoshis: Option<u64>,
            channel_unsettled_satoshis: Option<u64>,
            channel_limbo_satoshis: Option<u64>,
            onchain_unconfirmed_satoshis: u64,
        }
        #[derive(serde::Serialize)]
        struct JsonReserves {
            channel_local_satoshis: u64,
            onchain_confirmed_satoshis: u64,
            total_satoshis: u64,
            excluded: JsonExcludedReserves,
        }
        #[derive(serde::Serialize)]
        #[expect(clippy::struct_field_names, reason = "JSON keys carry satoshis unit")]
        struct JsonLiabilities {
            outstanding_ecash_satoshis: u64,
            paid_unminted_satoshis: u64,
            total_satoshis: u64,
            pending_melt_amount_satoshis: u64,
            pending_melt_fee_reserve_satoshis: u64,
        }
        #[derive(serde::Serialize)]
        struct JsonKeysetSolvency<'a> {
            keyset_id: &'a str,
            unit: &'a str,
            issued_satoshis: u64,
            spent_satoshis: u64,
            outstanding_satoshis: u64,
        }
        #[derive(serde::Serialize)]
        struct JsonLedgerAnomaly<'a> {
            keyset_id: &'a str,
            unit: &'a str,
            issued_satoshis: u64,
            spent_satoshis: u64,
            excess_spent_satoshis: u64,
        }
        #[derive(serde::Serialize)]
        struct JsonSolvency<'a> {
            ok: bool,
            status: &'static str,
            channel_balance_satoshis: Option<u64>,
            total_outstanding_satoshis: u64,
            liabilities: Option<JsonLiabilities>,
            reserves: Option<JsonReserves>,
            deficit_satoshis: Option<u64>,
            uncovered_deficit_satoshis: Option<u64>,
            limbo_covered: Option<bool>,
            keysets: Vec<JsonKeysetSolvency<'a>>,
            ledger_anomalies: Vec<JsonLedgerAnomaly<'a>>,
            liabilities_max_satoshis: Option<u64>,
            paying_account: Option<JsonPayingAccount>,
        }
        let status = match evaluated {
            Some((_, _, evaluation, _)) if evaluation.solvent => "solvent",
            Some(_) => "insolvent",
            None => "unknown",
        };
        let reserves = evaluated.map(|(local, _, evaluation, _)| JsonReserves {
            channel_local_satoshis: local,
            onchain_confirmed_satoshis: evaluation.onchain_confirmed_satoshis,
            total_satoshis: evaluation.total_reserves_satoshis,
            excluded: JsonExcludedReserves {
                channel_pending_open_satoshis: evaluation.channel_pending_open_satoshis,
                channel_unsettled_satoshis: evaluation.channel_unsettled_satoshis,
                channel_limbo_satoshis: evaluation.limbo.map(|limbo| limbo.channel_limbo_satoshis),
                onchain_unconfirmed_satoshis: evaluation.onchain_unconfirmed_satoshis,
            },
        });
        let json_liabilities = liabilities.map(|total| JsonLiabilities {
            outstanding_ecash_satoshis: response.total_outstanding_satoshis,
            paid_unminted_satoshis: response.paid_unminted_satoshis,
            total_satoshis: total,
            pending_melt_amount_satoshis: response.pending_melt_amount_satoshis,
            pending_melt_fee_reserve_satoshis: response.pending_melt_fee_reserve_satoshis,
        });
        let keysets = response
            .keysets
            .iter()
            .map(|keyset| JsonKeysetSolvency {
                keyset_id: &keyset.keyset_id,
                unit: &keyset.unit,
                issued_satoshis: keyset.issued_satoshis,
                spent_satoshis: keyset.spent_satoshis,
                outstanding_satoshis: keyset.outstanding_satoshis,
            })
            .collect();
        let ledger_anomalies = response
            .ledger_anomalies
            .iter()
            .map(|anomaly| JsonLedgerAnomaly {
                keyset_id: &anomaly.keyset_id,
                unit: &anomaly.unit,
                issued_satoshis: anomaly.issued_satoshis,
                spent_satoshis: anomaly.spent_satoshis,
                excess_spent_satoshis: anomaly.excess_spent_satoshis,
            })
            .collect();
        let report = JsonSolvency {
            ok: healthy,
            status,
            channel_balance_satoshis: channel,
            total_outstanding_satoshis: response.total_outstanding_satoshis,
            liabilities: json_liabilities,
            reserves,
            deficit_satoshis: evaluated.map(|(_, _, evaluation, _)| evaluation.deficit_satoshis),
            uncovered_deficit_satoshis: evaluated.and_then(|(_, _, evaluation, _)| {
                evaluation.limbo.map(|limbo| limbo.uncovered_deficit_satoshis)
            }),
            limbo_covered: evaluated.and_then(|(_, _, evaluation, expected)| {
                evaluation.limbo.map(|_| {
                    matches!(
                        expected.status(),
                        features::solvency::SolvencyStatus::LimboCovered { .. }
                    )
                })
            }),
            keysets,
            ledger_anomalies,
            liabilities_max_satoshis: response.liabilities_max_satoshis,
            paying_account: response.paying_account.map(JsonPayingAccount::from_response),
        };
        write_json(out, &report).map_err(std::io::Error::other)?;
        return Ok(exit_code);
    }
    match (evaluated, liabilities) {
        (Some((local, total, evaluation, expected)), _) => {
            let reserves = evaluation.total_reserves_satoshis;
            match expected.status() {
                features::solvency::SolvencyStatus::LimboCovered { deficit_satoshis } => {
                    assert!(evaluation.limbo.is_some());
                    writeln!(
                        out,
                        "status: solvent (limbo-covered; reserves={reserves} sat, \
                         limbo={} sat, liabilities={total} sat, deficit={} sat, \
                         uncovered_deficit=0 sat)",
                        expected.reserves().channel_limbo_satoshis,
                        deficit_satoshis.get(),
                    )?;
                },
                features::solvency::SolvencyStatus::Solvent => {
                    writeln!(
                        out,
                        "status: solvent (reserves={reserves} sat, liabilities={total} sat, \
                         deficit=0 sat)",
                    )?;
                },
                features::solvency::SolvencyStatus::Insolvent {
                    deficit_satoshis,
                    uncovered_deficit_satoshis,
                } => {
                    assert!(uncovered_deficit_satoshis <= deficit_satoshis);
                    if uncovered_deficit_satoshis < deficit_satoshis {
                        writeln!(
                            out,
                            "status: insolvent (reserves={reserves} sat, limbo={} sat, \
                             liabilities={total} sat, deficit={deficit_satoshis} sat, \
                             uncovered_deficit={uncovered_deficit_satoshis} sat)",
                            expected.reserves().channel_limbo_satoshis,
                        )?;
                    } else {
                        writeln!(
                            out,
                            "status: insolvent (reserves={reserves} sat, liabilities={total} sat, \
                             deficit={deficit_satoshis} sat)",
                        )?;
                    }
                },
            }
            writeln!(out, "reserves:")?;
            writeln!(out, "  channel_local: {local} sat")?;
            writeln!(out, "  onchain_confirmed: {} sat", evaluation.onchain_confirmed_satoshis)?;
            writeln!(out, "  total: {reserves} sat")?;
            writeln!(out, "excluded from reserves:")?;
            let optional_amount = |amount: Option<u64>| {
                amount.map_or_else(|| "unavailable".to_owned(), |value| format!("{value} sat"))
            };
            let pending = optional_amount(evaluation.channel_pending_open_satoshis);
            let unsettled = optional_amount(evaluation.channel_unsettled_satoshis);
            let limbo = optional_amount(evaluation.limbo.map(|limbo| limbo.channel_limbo_satoshis));
            writeln!(out, "  channel_pending_open: {pending}")?;
            writeln!(out, "  channel_unsettled: {unsettled}")?;
            writeln!(out, "  channel_limbo: {limbo}")?;
            writeln!(
                out,
                "  onchain_unconfirmed: {} sat",
                evaluation.onchain_unconfirmed_satoshis
            )?;
        },
        (None, None) => writeln!(out, "status: unknown (legacy server)")?,
        (None, Some(total)) => {
            writeln!(out, "status: unknown (reserves=unavailable, liabilities={total} sat)")?;
            writeln!(out, "reserves: unavailable")?;
        },
    }
    match channel {
        Some(amount) => writeln!(out, "channel_balance_satoshis: {amount}")?,
        None => writeln!(out, "channel_balance: unavailable")?,
    }
    if let Some(account) = response.paying_account.map(JsonPayingAccount::from_response) {
        match account.satoshis {
            Some(satoshis) => writeln!(out, "paying_account: {satoshis} sat")?,
            None => writeln!(out, "paying_account: {}", account.status)?,
        }
        write_liabilities_max(out, response.liabilities_max_satoshis)?;
    }
    writeln!(out, "total_outstanding_satoshis: {}", response.total_outstanding_satoshis)?;
    if let Some(total) = liabilities {
        writeln!(out, "liabilities:")?;
        writeln!(out, "  outstanding_ecash: {} sat", response.total_outstanding_satoshis)?;
        writeln!(out, "  paid_unminted_quotes: {} sat", response.paid_unminted_satoshis)?;
        writeln!(out, "  total: {total} sat")?;
        writeln!(out, "pending melts backed by outstanding ecash:")?;
        writeln!(out, "  pending_melt_amount: {} sat", response.pending_melt_amount_satoshis)?;
        writeln!(
            out,
            "  pending_melt_fee_reserve: {} sat",
            response.pending_melt_fee_reserve_satoshis,
        )?;
    }
    if response.keysets.is_empty() {
        writeln!(out, "keysets: none")?;
    } else {
        writeln!(out, "keysets:")?;
        for keyset in &response.keysets {
            writeln!(
                out,
                "keyset={} unit={} issued={} spent={} outstanding={}",
                keyset.keyset_id,
                keyset.unit,
                keyset.issued_satoshis,
                keyset.spent_satoshis,
                keyset.outstanding_satoshis,
            )?;
        }
    }
    if response.ledger_anomalies.is_empty() {
        writeln!(out, "ledger_anomalies: none")?;
    } else {
        writeln!(out, "ledger_anomalies:")?;
        for anomaly in &response.ledger_anomalies {
            writeln!(
                out,
                "anomaly keyset={} unit={} issued={} spent={} excess_spent={}",
                anomaly.keyset_id,
                anomaly.unit,
                anomaly.issued_satoshis,
                anomaly.spent_satoshis,
                anomaly.excess_spent_satoshis,
            )?;
        }
    }
    out.flush()?;
    Ok(exit_code)
}

#[cfg(test)]
mod tests {
    const ACTIVE_KEYSET_ID: &str =
        "01aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ROTATED_KEYSET_ID: &str =
        "01bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn parse_request(items: &[&str]) -> crate::admin_cli::Request {
        match crate::admin_cli::parse(&words(items)).unwrap() {
            crate::admin_cli::Parsed::Request(request) => *request,
            crate::admin_cli::Parsed::Help(topic) => {
                panic!("expected Request for {items:?}, got Help({topic:?})")
            },
            crate::admin_cli::Parsed::PermissionsMethods => {
                panic!("expected Request for {items:?}, got PermissionsMethods")
            },
        }
    }

    fn authenticated(operation: crate::admin_cli::Operation) -> crate::admin_cli::Action {
        match operation {
            crate::admin_cli::Operation::Authenticated(action) => action,
            crate::admin_cli::Operation::SignIn { email } => {
                panic!("expected an authenticated action, got sign-in for {email}")
            },
        }
    }

    fn parse_authenticated(items: &[&str]) -> crate::admin_cli::Action {
        authenticated(parse_request(items).operation)
    }

    #[test]
    fn reconcile_requires_an_attempt_and_an_explicit_fee_or_inactive_dispatch() {
        let hash = database::queries::mint_quotes::PaymentHash::new([0xaa; 32]);
        let hash_hex = hash.to_hex();
        let args = [
            "melts",
            "reconcile",
            "--id",
            "42",
            "--pay-message-id",
            "17",
            "--payment-hash",
            &hash_hex,
            "--reason",
            "verified on LND",
        ];
        let parse = |args: &[&str]| crate::admin_cli::parse(&words(args));
        for (tail, resolution) in [
            (
                &["--fail", "dead:2"][..],
                crate::admin_cli::MeltReconcileResolution::Fail(
                    features::melt::InactiveDispatch::Dead { revivals: 2 },
                ),
            ),
            (
                &["--fail", "finished"],
                crate::admin_cli::MeltReconcileResolution::Fail(
                    features::melt::InactiveDispatch::Finished,
                ),
            ),
            (
                &["--fail", "expired"],
                crate::admin_cli::MeltReconcileResolution::Fail(
                    features::melt::InactiveDispatch::Expired,
                ),
            ),
            (
                &["--settle", "--fee-paid", "0"],
                crate::admin_cli::MeltReconcileResolution::Settle {
                    fee_paid_satoshis: database::types::NonNegativeBigint::try_from(0).unwrap(),
                },
            ),
        ] {
            assert_eq!(
                parse_authenticated(&[&args[..], tail].concat()),
                crate::admin_cli::Action::MeltsReconcile {
                    attempt: features::melt::MeltAttempt {
                        id: database::types::MeltQuoteId::from_positive(42).unwrap(),
                        expected_pay_message_id: database::queries::outbox::MessageId::parse("17")
                            .unwrap(),
                        expected_payment_hash: hash,
                    },
                    reason: "verified on LND".to_owned(),
                    resolution,
                    yes: false,
                    json: false,
                }
            );
        }
        for bad in [
            &[][..],
            &["--settle"],
            &["--fail"],
            &["--fail", "live"],
            &["--fail", "dead"],
            &["--fail", "dead:-1"],
            &["--fail", "unknown"],
            &["--settle", "--fail", "finished"],
            &["--fail", "finished", "--fee-paid", "1"],
            &["--settle", "--fee-paid", "-1"],
            &["--settle", "--fee-paid", "9223372036854775808"],
            &["--settle", "--fee-paid", "1", "--preimage", "secret"],
            &["--fail", "finished", "--extra"],
            &["--fail", "finished", "--state-version", "1"],
        ] {
            assert!(parse(&[&args[..], bad].concat()).is_err(), "{bad:?}");
        }
        let fail = ["--fail", "finished"];
        for index in [2, 4, 6, 8] {
            let mut missing = args.to_vec();
            drop(missing.drain(index..index + 2));
            assert!(parse(&[&missing[..], &fail].concat()).is_err());
        }
        for (index, value) in
            [(3, "0"), (5, "0"), (7, "not-hex"), (9, "  "), (9, &"a".repeat(1025))]
        {
            let mut invalid = args;
            invalid[index] = value;
            assert!(parse(&[&invalid[..], &fail].concat()).is_err());
        }
        let mut max = args;
        let reason = "a".repeat(1024);
        max[9] = &reason;
        assert!(parse(&[&max[..], &fail].concat()).is_ok());
    }

    #[test]
    fn parses_operator_subcommands_and_global_flags() {
        let parsed = parse_request(&[
            "--endpoint",
            "127.0.0.1:50052",
            "--session-file",
            "/tmp/tok",
            "logs",
            "list",
            "--after",
            "42",
            "--page-size",
            "25",
        ]);
        assert_eq!(
            parsed,
            crate::admin_cli::Request {
                endpoint: Some("127.0.0.1:50052".parse().unwrap()),
                ca_cert: None,
                session_file: Some(std::path::PathBuf::from("/tmp/tok")),
                operation: crate::admin_cli::Operation::Authenticated(
                    crate::admin_cli::Action::LogsList(Box::new(crate::admin_cli::LogsList {
                        order: database::queries::admin_logs::Order::Asc {
                            after: Some(database::types::AdminLogId::from_positive(42).unwrap()),
                        },
                        page_size: Some(database::queries::admin_logs::PageSize::new(25).unwrap()),
                        methods: Vec::new(),
                        admin: None,
                        codes: Vec::new(),
                        since: None,
                        until: None,
                        mutations_only: false,
                        json: false,
                    }))
                ),
            }
        );
        let swapped = parse_request(&[
            "--session-file",
            "/tmp/tok",
            "--endpoint",
            "127.0.0.1:50052",
            "logs",
            "list",
            "--page-size",
            "25",
            "--after",
            "42",
        ]);
        assert_eq!(swapped, parsed);
        let trailing = parse_request(&[
            "logs",
            "list",
            "--after",
            "42",
            "--page-size",
            "25",
            "--endpoint",
            "127.0.0.1:50052",
            "--session-file",
            "/tmp/tok",
        ]);
        assert_eq!(trailing, parsed);

        let with_tls_before = parse_request(&[
            "--endpoint",
            "https://mint.example.com:443",
            "--session-file",
            "/tmp/tok",
            "--ca-cert",
            "/tmp/ca.pem",
            "whoami",
        ]);
        let with_tls_after = parse_request(&[
            "whoami",
            "--ca-cert",
            "/tmp/ca.pem",
            "--endpoint",
            "https://mint.example.com:443",
            "--session-file",
            "/tmp/tok",
        ]);
        assert_eq!(with_tls_before, with_tls_after);
        assert_eq!(
            with_tls_before.endpoint,
            Some(crate::admin_cli::AdminEndpoint::Https {
                authority: "mint.example.com:443".parse().unwrap(),
                ca_cert: None,
            })
        );
        assert_eq!(with_tls_before.ca_cert, Some(std::path::PathBuf::from("/tmp/ca.pem")));
        let ca_only = parse_request(&["whoami", "--ca-cert", "/tmp/ca.pem"]);
        assert_eq!(ca_only.endpoint, None);
        assert_eq!(ca_only.ca_cert, Some(std::path::PathBuf::from("/tmp/ca.pem")));

        assert!(crate::admin_cli::parse(&words(&["--endpoint"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["--endpoint", "bad"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&[
                "--endpoint",
                "127.0.0.1:50052",
                "--endpoint",
                "127.0.0.1:50053",
                "whoami",
            ]))
            .is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["--session-file"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["--session-file", "", "whoami"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&[
                "--session-file",
                "/tmp/a",
                "--session-file",
                "/tmp/b",
                "whoami",
            ]))
            .is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["--ca-cert"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["--ca-cert", "", "whoami"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&[
                "--ca-cert",
                "/tmp/a.pem",
                "--ca-cert",
                "/tmp/b.pem",
                "whoami",
            ]))
            .is_err()
        );
        let unknown = crate::admin_cli::parse(&words(&["unknown"])).unwrap_err();
        assert!(unknown.contains("admin: unknown subcommand 'unknown'"), "{unknown}");
        assert!(unknown.contains("serialmint admin --help"), "{unknown}");
        let empty = crate::admin_cli::parse(&words(&[])).unwrap_err();
        assert!(empty.contains("admin: missing subcommand"), "{empty}");
        assert!(empty.contains("serialmint admin --help"), "{empty}");
        for (local, topic) in [
            ("create", crate::commands::HelpTopic::AdminCreate),
            ("deactivate", crate::commands::HelpTopic::AdminDeactivate),
            ("remove-passkeys", crate::commands::HelpTopic::AdminRemovePasskeys),
            ("sync-permissions", crate::commands::HelpTopic::AdminSyncPermissions),
        ] {
            let error = crate::admin_cli::parse(&words(&["--endpoint", "127.0.0.1:50052", local]))
                .unwrap_err();
            assert!(
                error.contains("direct-database commands do not accept remote gRPC flags"),
                "{local}: {error}"
            );
            assert!(
                error.contains(&format!("serialmint admin {local} --help")),
                "{local}: {error}"
            );
            assert_eq!(
                crate::admin_cli::parse(&words(&[
                    "--endpoint",
                    "127.0.0.1:50052",
                    local,
                    "--help"
                ])),
                Ok(crate::admin_cli::Parsed::Help(topic)),
                "{local}",
            );
        }

        assert_eq!(
            parse_request(&["sign-in", "a@b.c"]).operation,
            crate::admin_cli::Operation::SignIn { email: "a@b.c".to_owned() }
        );
        assert_eq!(
            parse_authenticated(&["list", "--after", "42", "--active-only"]),
            crate::admin_cli::Action::AdminsList {
                after: Some(database::types::AdminUserId::from_positive(42).unwrap()),
                active_only: true,
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["list", "--active-only", "--after", "42"]),
            crate::admin_cli::Action::AdminsList {
                after: Some(database::types::AdminUserId::from_positive(42).unwrap()),
                active_only: true,
                json: false,
            }
        );
        assert!(crate::admin_cli::parse(&words(&["list", "--after"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&["list", "--after", "1", "--after", "2"])).is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["list", "--active-only", "--active-only"])).is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["list", "extra"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["sign-in", "-x"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["sign-in"])).is_err());

        for (cmd, expected) in [
            ("sign-out", crate::admin_cli::Action::SignOut),
            ("change-password", crate::admin_cli::Action::ChangePassword),
            ("whoami", crate::admin_cli::Action::WhoAmI { json: false }),
        ] {
            assert_eq!(parse_authenticated(&[cmd]), expected);
            assert!(crate::admin_cli::parse(&words(&[cmd, "extra"])).is_err());
        }

        assert_eq!(parse_authenticated(&["totp", "enrol"]), crate::admin_cli::Action::TotpEnrol);
        assert_eq!(
            parse_authenticated(&["totp", "confirm"]),
            crate::admin_cli::Action::TotpConfirm
        );
        assert_eq!(parse_authenticated(&["totp", "remove"]), crate::admin_cli::Action::TotpRemove);
        assert!(crate::admin_cli::parse(&words(&["totp", "bad"])).is_err());

        let uid = "01955555-5555-7555-8555-555555555555";
        let uid_v7 =
            database::types::Uuidv7::try_from(uuid::Uuid::try_parse(uid).unwrap()).unwrap();
        let method = "/serialmint.admin.v1.AdminService/ListKeysets";
        let expected_permission = features::admin_permissions::Permission::LIST_KEYSETS;
        assert_eq!(
            parse_authenticated(&["permissions", "list", uid]),
            crate::admin_cli::Action::PermissionsList {
                public_id: uid_v7,
                after: None,
                status: None,
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["permissions", "list", uid, "--after", "9"]),
            crate::admin_cli::Action::PermissionsList {
                public_id: uid_v7,
                after: Some(9),
                status: None,
                json: false,
            }
        );
        assert!(crate::admin_cli::parse(&words(&["permissions"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["permissions", "list"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&["permissions", "list", uid, "--bad", "1"])).is_err()
        );
        assert_eq!(
            parse_authenticated(&["permissions", "grant", uid, method]),
            crate::admin_cli::Action::PermissionsGrant {
                public_id: uid_v7,
                method: expected_permission,
                expires_at: None,
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["permissions", "grant", uid, "ListKeysets"]),
            crate::admin_cli::Action::PermissionsGrant {
                public_id: uid_v7,
                method: expected_permission,
                expires_at: None,
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["permissions", "grant", uid, method, "--never"]),
            crate::admin_cli::Action::PermissionsGrant {
                public_id: uid_v7,
                method: expected_permission,
                expires_at: None,
                json: false,
            }
        );
        let grant = parse_request(&[
            "permissions",
            "grant",
            uid,
            method,
            "--expires-at",
            "2027-01-01T00:00:00Z",
        ]);
        assert_eq!(
            authenticated(grant.operation),
            crate::admin_cli::Action::PermissionsGrant {
                public_id: uid_v7,
                method: expected_permission,
                expires_at: Some(prost_types::Timestamp { seconds: 1_798_761_600, nanos: 0 }),
                json: false,
            }
        );
        let grant_unix =
            parse_request(&["permissions", "grant", uid, method, "--expires-at", "1800000000"]);
        assert_eq!(
            authenticated(grant_unix.operation),
            crate::admin_cli::Action::PermissionsGrant {
                public_id: uid_v7,
                method: expected_permission,
                expires_at: Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 }),
                json: false,
            }
        );
        assert!(crate::admin_cli::parse(&words(&["permissions", "grant", uid])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&["permissions", "grant", uid, method, "--bad"]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "permissions",
                "grant",
                uid,
                method,
                "--bad",
                "1800000000",
            ]))
            .is_err()
        );
        assert_eq!(
            parse_authenticated(&["permissions", "revoke", uid, method]),
            crate::admin_cli::Action::PermissionsRevoke {
                public_id: uid_v7,
                method: expected_permission,
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["permissions", "revoke", uid, "ListKeysets"]),
            crate::admin_cli::Action::PermissionsRevoke {
                public_id: uid_v7,
                method: expected_permission,
                json: false,
            }
        );
        assert!(crate::admin_cli::parse(&words(&["permissions", "revoke", uid])).is_err());
        assert_eq!(
            crate::admin_cli::parse(&words(&["permissions", "methods"])),
            Ok(crate::admin_cli::Parsed::PermissionsMethods)
        );
        assert_eq!(
            crate::admin_cli::parse(&words(&["permissions", "methods", "--help"])),
            Ok(crate::admin_cli::Parsed::Help(crate::commands::HelpTopic::AdminPermissionsMethods))
        );
        assert!(crate::admin_cli::parse(&words(&["permissions", "methods", "extra"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["permissions", "bad"])).is_err());

        assert_eq!(
            parse_authenticated(&["crons", "list"]),
            crate::admin_cli::Action::CronsList { json: false }
        );
        assert_eq!(
            parse_authenticated(&["crons", "enable", "k"]),
            crate::admin_cli::Action::CronsSet {
                key: "k".to_owned(),
                switch: crate::admin_cli::CronSwitch::Enable,
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["crons", "disable", "k"]),
            crate::admin_cli::Action::CronsSet {
                key: "k".to_owned(),
                switch: crate::admin_cli::CronSwitch::Disable { yes: false },
                json: false,
            }
        );
        let longest = "a".repeat(database::queries::cron_runs::KEY_SIZE_MAX);
        for sub in ["enable", "disable"] {
            parse_request(&["crons", sub, &longest]);
            for key in ["", "a\nb", "a\x1b[2J", &format!("{longest}a")] {
                let error = crate::admin_cli::parse(&words(&["crons", sub, key])).unwrap_err();
                let rule = handlers::grpc::admin::NOT_A_CRON_KEY;
                assert!(error.starts_with(&format!("admin crons {sub}: {rule}")), "{error}");
                assert!(error.contains("run `serialmint admin crons list`"), "{error}");
            }
        }
        assert!(crate::admin_cli::parse(&words(&["crons", "bad"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["crons", "bad", "k"])).is_err());

        assert_eq!(
            parse_authenticated(&["keysets", "list"]),
            crate::admin_cli::Action::KeysetsList { json: false }
        );
        let rotate =
            parse_request(&["keysets", "rotate", "--unit", "sat", "--input-fee", "100000"]);
        let rotate_swapped =
            parse_request(&["keysets", "rotate", "--input-fee", "100000", "--unit", "sat"]);
        assert_eq!(rotate_swapped.operation, rotate.operation);
        assert_eq!(
            authenticated(rotate.operation),
            crate::admin_cli::Action::KeysetsRotate {
                input_fee_ppk: database::queries::keysets::InputFeePartsPerThousand::new(100_000)
                    .unwrap(),
                expected_active_keyset_id: None,
                yes: false,
                json: false,
            }
        );
        let rotate_zero = parse_request(&["keysets", "rotate", "--input-fee", "0"]);
        assert_eq!(
            authenticated(rotate_zero.operation),
            crate::admin_cli::Action::KeysetsRotate {
                input_fee_ppk: database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: None,
                yes: false,
                json: false,
            }
        );
        let rotate_expected = parse_request(&[
            "keysets",
            "rotate",
            "--expected-active-keyset-id",
            ACTIVE_KEYSET_ID,
            "--input-fee",
            "25",
        ]);
        assert_eq!(
            authenticated(rotate_expected.operation),
            crate::admin_cli::Action::KeysetsRotate {
                input_fee_ppk: database::queries::keysets::InputFeePartsPerThousand::new(25)
                    .unwrap(),
                expected_active_keyset_id: Some(
                    cashu::KeysetId::from_hex(ACTIVE_KEYSET_ID).unwrap().try_into().unwrap(),
                ),
                yes: false,
                json: false,
            }
        );
        let rotate_args = ["keysets", "rotate", "--input-fee", "0", "--expected-active-keyset-id"];
        for tail in [
            &[][..],
            &[""],
            &["009a1f293253e41e"],
            &["not-hex"],
            &["\x1b[2J"],
            &[ACTIVE_KEYSET_ID, "--expected-active-keyset-id", ROTATED_KEYSET_ID],
        ] {
            let args = [&rotate_args[..], tail].concat();
            let error = crate::admin_cli::parse(&words(&args)).unwrap_err();
            assert!(error.contains("--expected-active-keyset-id"), "{error}");
            assert!(!error.contains('\x1b'));
        }
        let missing_fee = crate::admin_cli::parse(&words(&["keysets", "rotate"])).unwrap_err();
        assert!(missing_fee.contains("--input-fee"), "{missing_fee}");
        assert!(missing_fee.contains("0..=100000"), "{missing_fee}");
        let missing_fee_with_unit =
            crate::admin_cli::parse(&words(&["keysets", "rotate", "--unit", "sat"])).unwrap_err();
        assert!(missing_fee_with_unit.contains("--input-fee"), "{missing_fee_with_unit}");
        assert!(missing_fee_with_unit.contains("0..=100000"), "{missing_fee_with_unit}");
        assert!(crate::admin_cli::parse(&words(&["keysets"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["keysets", "bad"])).is_err());
        for (args, expected) in [
            (&["--input-fee", "0", "--unit", "usd"][..], "only sat is supported"),
            (
                &["--input-fee", "0", "--unit", "sat", "--unit", "sat"],
                "--unit specified more than once",
            ),
            (&["--input-fee", "0", "--unit"], "--unit requires a unit"),
            (&["--input-fee", "0", "--extra"], "unrecognized option '--extra'"),
            (&["--input-fee"], "--input-fee requires parts per thousand"),
            (&["--input-fee", "-1"], "--input-fee -1"),
            (&["--input-fee", "100001"], "exceeds maximum 100000"),
            (&["--input-fee", "10", "--input-fee", "20"], "--input-fee specified more than once"),
        ] {
            let args = [&["keysets", "rotate"][..], args].concat();
            let error = crate::admin_cli::parse(&words(&args)).unwrap_err();
            assert!(error.contains(expected), "{args:?}: {error}");
        }

        assert!(crate::admin_cli::parse(&words(&["logs"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["logs", "bad"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["logs", "list", "--after"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&["logs", "list", "--after", "1", "--after", "2"]))
                .is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["logs", "list", "--page-size"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&[
                "logs",
                "list",
                "--page-size",
                "5",
                "--page-size",
                "6",
            ]))
            .is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["logs", "list", "--bad"])).is_err());

        assert_eq!(
            parse_authenticated(&["melts", "list-pending"]),
            crate::admin_cli::Action::MeltsListPending { after: None, json: false }
        );
        assert_eq!(
            parse_authenticated(&[
                "melts",
                "list-pending",
                "--after-seconds",
                "10",
                "--after-nanos",
                "5",
                "--after-id",
                "3",
            ]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor { seconds: 10, nanos: 5, id: 3 }),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&[
                "melts",
                "list-pending",
                "--after-nanos",
                "5",
                "--after-id",
                "3",
                "--after-seconds",
                "10",
            ]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor { seconds: 10, nanos: 5, id: 3 }),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&[
                "melts",
                "list-pending",
                "--after-id",
                "3",
                "--after-seconds",
                "10"
            ]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor { seconds: 10, nanos: 0, id: 3 }),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&[
                "melts",
                "list-pending",
                "--after-id",
                "3",
                "--after-seconds",
                "0"
            ]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor { seconds: 0, nanos: 0, id: 3 }),
                json: false,
            }
        );
        assert!(crate::admin_cli::parse(&words(&["melts"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["melts", "bad"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-seconds", "-1"]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "melts",
                "list-pending",
                "--after-seconds",
                "1",
                "--after-seconds",
                "2",
                "--after-id",
                "3",
            ]))
            .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-nanos", "-1"]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "melts",
                "list-pending",
                "--after-nanos",
                "1000000000",
            ]))
            .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "melts",
                "list-pending",
                "--after-seconds",
                "1",
                "--after-nanos",
                "1",
                "--after-nanos",
                "2",
                "--after-id",
                "3",
            ]))
            .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-id", "0"])).is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "melts",
                "list-pending",
                "--after-seconds",
                "1",
                "--after-id",
                "2",
                "--after-id",
                "3",
            ]))
            .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-seconds", "10"]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-seconds"])).is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-nanos"])).is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["melts", "list-pending", "--after-id"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["melts", "list-pending", "--extra"])).is_err());

        assert_eq!(
            parse_authenticated(&["solvency"]),
            crate::admin_cli::Action::Solvency { json: false }
        );
        assert!(crate::admin_cli::parse(&words(&["solvency", "extra"])).is_err());

        assert_eq!(
            parse_authenticated(&["messages", "list-dead", "--address", "melt", "--after", "7"]),
            crate::admin_cli::Action::MessagesListDead {
                address: Some("melt".to_owned()),
                after: Some(7),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["messages", "list-dead", "--after", "7", "--address", "melt"]),
            crate::admin_cli::Action::MessagesListDead {
                address: Some("melt".to_owned()),
                after: Some(7),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["messages", "revive", "9"]),
            crate::admin_cli::Action::MessagesRevive { id: 9, yes: false, json: false }
        );
        let nine = database::queries::outbox::MessageId::parse("9").unwrap();
        assert_eq!(
            parse_authenticated(&["messages", "dismiss", "9", "--reason", "OPS-9"]),
            crate::admin_cli::Action::MessagesDismiss {
                id: nine,
                reason: "OPS-9".to_owned(),
                yes: false,
                json: false
            }
        );
        let max_reason = "x".repeat(handlers::grpc::admin::RECONCILE_REASON_BYTES_MAX);
        assert_eq!(
            parse_authenticated(&["messages", "dismiss", "9", "--reason", &max_reason]),
            crate::admin_cli::Action::MessagesDismiss {
                id: nine,
                reason: max_reason,
                yes: false,
                json: false
            }
        );
        assert_eq!(
            crate::admin_cli::parse(&words(&["messages", "dismiss", "--help"])),
            Ok(crate::admin_cli::Parsed::Help(crate::commands::HelpTopic::AdminMessagesDismiss))
        );
        assert!(crate::admin_cli::parse(&words(&["messages"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "bad"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "list-dead", "--address"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "list-dead", "--after"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "list-dead", "--extra"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&[
                "messages",
                "list-dead",
                "--address",
                "a",
                "--address",
                "b",
            ]))
            .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["messages", "list-dead", "--after", "0"])).is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "messages",
                "list-dead",
                "--after",
                "1",
                "--after",
                "2",
            ]))
            .is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["messages", "revive"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "revive", "0"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "revive", "-1"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "dismiss"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["messages", "dismiss", "9"])).is_err());
        assert!(
            crate::admin_cli::parse(&words(&["messages", "dismiss", "0", "--reason", "OPS-1"]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["messages", "dismiss", "-1", "--reason", "OPS-1"]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&["messages", "dismiss", "9", "--reason", "   "]))
                .is_err()
        );
        let too_long = "x".repeat(1025);
        assert!(
            crate::admin_cli::parse(&words(&["messages", "dismiss", "9", "--reason", &too_long]))
                .is_err()
        );
        assert!(
            crate::admin_cli::parse(&words(&[
                "messages", "dismiss", "9", "--reason", "a", "--reason", "b",
            ]))
            .is_err()
        );
    }

    fn refusal(command: &str, reason: &str, help: &str) -> String {
        format!("admin {command}: {reason}\nrun 'serialmint admin {help} --help' for usage")
    }

    #[test]
    fn every_parser_names_its_command_the_bad_argument_and_the_deepest_help() {
        const UID: &str = "01955555-5555-7555-8555-555555555555";
        const SECRET: &str = "unexpected argument (not shown, as secrets are read from a prompt)";
        const PREIMAGE: &str =
            "--preimage is not accepted; enter the payment preimage at the secret prompt";
        let digest = "a".repeat(64);
        for (args, command, reason, help) in [
            ("sign-in", "sign-in", "<email> is required", "sign-in"),
            ("sign-in --bad a@b.c", "sign-in", "unrecognized option '--bad'", "sign-in"),
            ("sign-in a@b.c hunter2", "sign-in", SECRET, "sign-in"),
            (
                "sign-in a@b.c --password=hunter2",
                "sign-in",
                "unrecognized option '--password'",
                "sign-in",
            ),
            ("sign-in a@b.c -hunter2", "sign-in", SECRET, "sign-in"),
            ("sign-in -phunter2 a@b.c", "sign-in", SECRET, "sign-in"),
            ("sign-out now", "sign-out", "unexpected argument 'now'", "sign-out"),
            ("change-password hunter2", "change-password", SECRET, "change-password"),
            ("change-password -hunter2", "change-password", SECRET, "change-password"),
            ("whoami --bad", "whoami", "unrecognized option '--bad'", "whoami"),
            ("solvency bad", "solvency", "unexpected argument 'bad'", "solvency"),
            ("activity bad", "activity", "unexpected argument 'bad'", "activity"),
            ("list bad", "list", "unexpected argument 'bad'", "list"),
            ("list --after", "list", "--after requires a positive admin id", "list"),
            ("list --after 0", "list", "--after 0: must be between 1 and 2147483647", "list"),
            ("totp", "totp", "missing subcommand", "totp"),
            ("totp bad", "totp", "unknown subcommand 'bad'", "totp"),
            ("totp confirm 123456", "totp confirm", SECRET, "totp"),
            ("totp remove -123456", "totp remove", SECRET, "totp"),
            ("permissions", "permissions", "missing subcommand", "permissions"),
            ("permissions bad", "permissions", "unknown subcommand 'bad'", "permissions"),
            ("permissions list", "permissions list", "<public_id> is required", "permissions list"),
            (
                "permissions list 7",
                "permissions list",
                "public_id 7: is not a uuid",
                "permissions list",
            ),
            (
                "permissions grant UID",
                "permissions grant",
                "<method> is required",
                "permissions grant",
            ),
            (
                "permissions grant UID ListKeysets --never --expires-at 1",
                "permissions grant",
                "--never and --expires-at cannot be used together",
                "permissions grant",
            ),
            (
                "permissions grant UID ListKeysets --expires-at 2027-1-01T00:00:00Z",
                "permissions grant",
                "--expires-at 2027-1-01T00:00:00Z: invalid month",
                "permissions grant",
            ),
            (
                "permissions revoke UID ListKeysets --never",
                "permissions revoke",
                "unrecognized option '--never'",
                "permissions revoke",
            ),
            (
                "permissions methods bad",
                "permissions methods",
                "unexpected argument 'bad'",
                "permissions methods",
            ),
            ("crons", "crons", "missing subcommand", "crons"),
            ("crons --json", "crons", "unrecognized option '--json'", "crons"),
            ("crons list bad", "crons list", "unexpected argument 'bad'", "crons"),
            ("crons disable", "crons disable", "<key> is required", "crons"),
            (
                "crons enable BAD_KEY",
                "crons enable",
                "key: a cron's key is lowercase words joined by '-', not 'BAD_KEY'; run \
                 `serialmint admin crons list` to list the keys",
                "crons",
            ),
            ("keysets", "keysets", "missing subcommand", "keysets"),
            ("keysets list bad", "keysets list", "unexpected argument 'bad'", "keysets list"),
            (
                "keysets rotate",
                "keysets rotate",
                "--input-fee is required (0..=100000)",
                "keysets rotate",
            ),
            ("logs", "logs", "missing subcommand", "logs"),
            ("logs bad", "logs", "unknown subcommand 'bad'", "logs"),
            ("logs list --before 0", "logs list", "--before 0: must be positive", "logs list"),
            (
                "logs list --method",
                "logs list",
                "--method requires an RPC name or path",
                "logs list",
            ),
            (
                "logs list --code 17",
                "logs list",
                "--code 17: expected a gRPC status name or 0 to 16",
                "logs list",
            ),
            ("melts", "melts", "missing subcommand", "melts"),
            (
                "melts list-pending --after-id 7",
                "melts list-pending",
                "--after-seconds and --after-id must be given together",
                "melts list-pending",
            ),
            ("melts reconcile", "melts reconcile", "--id is required", "melts reconcile"),
            (
                "melts reconcile --id 0",
                "melts reconcile",
                "--id 0: must be positive",
                "melts reconcile",
            ),
            (
                "melts reconcile --pay-message-id x",
                "melts reconcile",
                "--pay-message-id x: must be a positive id",
                "melts reconcile",
            ),
            (
                "melts reconcile --fail live",
                "melts reconcile",
                "--fail live: expected dead:<revivals>, expired or finished",
                "melts reconcile",
            ),
            ("melts reconcile --preimage 5ec4e7", "melts reconcile", PREIMAGE, "melts reconcile"),
            ("melts reconcile --preimage=5ec4e7", "melts reconcile", PREIMAGE, "melts reconcile"),
            ("melts reconcile --settle 5ec4e7", "melts reconcile", SECRET, "melts reconcile"),
            (
                "melts reconcile --id 7 --pay-message-id 8 --payment-hash DIGEST --reason why \
                 --settle",
                "melts reconcile",
                "--settle requires --fee-paid",
                "melts reconcile",
            ),
            ("melts resolve", "melts", "unknown subcommand 'resolve'", "melts"),
            ("messages", "messages", "missing subcommand", "messages"),
            (
                "messages list-dead --after 0",
                "messages list-dead",
                "--after 0: must be positive",
                "messages list-dead",
            ),
            ("messages revive 0", "messages revive", "id 0: must be positive", "messages revive"),
            ("messages dismiss 7", "messages dismiss", "--reason is required", "messages dismiss"),
            ("controls", "controls", "missing subcommand", "controls"),
            ("controls get bad", "controls get", "unexpected argument 'bad'", "controls get"),
            (
                "controls set --mint-disable true",
                "controls set",
                "unrecognized option '--mint-disable'",
                "controls set",
            ),
            (
                "controls set --mint-disabled yes",
                "controls set",
                "--mint-disabled yes: expected true or false",
                "controls set",
            ),
            (
                "--endpoint ftp://a controls set",
                "controls set",
                "--endpoint: scheme must be http or https",
                "controls set",
            ),
            (
                "crons enable k --endpoint",
                "crons enable",
                "--endpoint requires a URI or host:port address",
                "crons",
            ),
            (
                "--session-file --endpoint a:1 whoami",
                "whoami",
                "--session-file requires a path",
                "whoami",
            ),
            (
                "--ca-cert a --ca-cert b melts reconcile",
                "melts reconcile",
                "--ca-cert specified more than once",
                "melts reconcile",
            ),
            (
                "--endpoint bad create",
                "create",
                "--endpoint bad: expected http:// or https:// URI or host:port",
                "create",
            ),
        ] {
            let args = args.replace("UID", UID).replace("DIGEST", &digest);
            let args: Vec<&str> = args.split(' ').collect();
            let error = crate::admin_cli::parse(&words(&args)).unwrap_err();
            assert_eq!(error, refusal(command, reason, help), "{args:?}");
        }
    }

    #[test]
    fn a_subcommand_named_in_one_word_is_not_taken_for_the_nested_one() {
        assert_eq!(
            crate::admin_cli::parse(&words(&["crons list"])).unwrap_err(),
            "admin: unknown subcommand 'crons list'\nrun 'serialmint admin --help' for usage",
        );
    }

    #[test]
    fn no_parser_prints_a_control_or_bidi_character_it_was_given() {
        const DIRTY: &str = "bad\n\r\x1b[2J\u{2028}\u{202e}\u{2066}\u{2069}x";
        let uid = "01955555-5555-7555-8555-555555555555";
        let dirty_flag = format!("--{DIRTY}");
        let dirty_time = format!("{DIRTY}-01-01T00:00:00Z");
        let dirty_fraction = format!("2027-01-01T00:00:00.{DIRTY}");
        let dirty_cursor = format!("1:2:{DIRTY}");
        let grant = ["permissions", "grant", uid, "ListKeysets"];
        for (command, shows_value) in [
            (&["totp"][..], true),
            (&["permissions"], true),
            (&["crons"], true),
            (&["keysets"], true),
            (&["logs"], true),
            (&["melts"], true),
            (&["messages"], true),
            (&["controls"], true),
            (&["sign-in", "a@b.c"], false),
            (&["sign-out"], true),
            (&["change-password"], false),
            (&["whoami"], true),
            (&["list"], true),
            (&["totp", "enrol"], false),
            (&["permissions", "list"], true),
            (&["permissions", "list", uid], true),
            (&["permissions", "grant"], false),
            (&["permissions", "grant", uid], true),
            (&grant, true),
            (&["permissions", "revoke", uid, "ListKeysets"], true),
            (&["permissions", "methods"], true),
            (&["crons", "list"], true),
            (&["crons", "enable"], true),
            (&["crons", "disable", "k"], true),
            (&["keysets", "list"], true),
            (&["keysets", "rotate"], true),
            (&["logs", "list"], true),
            (&["melts", "list-pending"], true),
            (&["melts", "reconcile"], false),
            (&["messages", "list-dead"], true),
            (&["messages", "revive"], true),
            (&["messages", "revive", "7"], true),
            (&["messages", "dismiss"], true),
            (&["messages", "dismiss", "7"], true),
            (&["controls", "get"], true),
            (&["controls", "set"], true),
            (&["whoami", "--endpoint"], true),
            (&["list", "--after"], true),
            (&["permissions", "list", uid, "--after"], true),
            (&["permissions", "list", uid, "--status"], true),
            (&["controls", "set", "--mint-disabled"], true),
            (&["controls", "set", "--motd"], false),
            (&["keysets", "rotate", "--unit"], true),
            (&["keysets", "rotate", "--input-fee"], true),
            (&["keysets", "rotate", "--expected-active-keyset-id"], false),
            (&["logs", "list", "--after"], true),
            (&["logs", "list", "--order"], true),
            (&["logs", "list", "--page-size"], true),
            (&["logs", "list", "--method"], true),
            (&["logs", "list", "--admin"], true),
            (&["logs", "list", "--code"], true),
            (&["logs", "list", "--since"], true),
            (&["melts", "list-pending", "--after"], true),
            (&["melts", "list-pending", "--after-nanos"], true),
            (&["melts", "reconcile", "--id"], true),
            (&["melts", "reconcile", "--pay-message-id"], true),
            (&["melts", "reconcile", "--payment-hash"], true),
            (&["melts", "reconcile", "--fail"], true),
            (&["melts", "reconcile", "--fee-paid"], true),
            (&["messages", "list-dead", "--after"], true),
        ] {
            let mut cases = vec![(DIRTY, shows_value)];
            if !command.iter().any(|word| word.starts_with("--")) {
                cases.push((&dirty_flag, true));
            }
            for (dirty, shown) in cases {
                assert_clean(&[command, &[dirty]].concat(), shown);
            }
        }
        assert_clean(&["permissions", "grant", DIRTY, "ListKeysets"], true);
        assert_clean(&["permissions", "revoke", DIRTY, "ListKeysets"], true);
        for (command, dirty) in [
            (&[&grant[..], &["--expires-at"]].concat()[..], &dirty_time),
            (&["logs", "list", "--until"], &dirty_time),
            (&["logs", "list", "--until"], &dirty_fraction),
            (&["melts", "list-pending", "--after"], &dirty_cursor),
        ] {
            assert_clean(&[command, &[dirty]].concat(), true);
        }
    }

    fn assert_clean(args: &[&str], shown: bool) {
        let error = crate::admin_cli::parse(&words(args)).unwrap_err();
        assert_eq!(error.lines().count(), 2, "{args:?}: {error:?}");
        for dirty in ['\r', '\x1b', '\u{2028}', '\u{202e}', '\u{2066}', '\u{2069}'] {
            assert!(!error.contains(dirty), "{args:?}: {error:?}");
        }
        let escaped = r"bad\n\r\u{1b}[2J\u{2028}\u{202e}\u{2066}\u{2069}x";
        assert_eq!(error.contains(escaped), shown, "{args:?}: {error:?}");
    }

    #[test]
    fn session_file_requires_a_path_before_another_flag() {
        for flag in ["--session-file", "--endpoint", "--help", "-h", "--expires-at"] {
            let args = words(&["sign-in", "admin@example.com", "--session-file", flag]);
            let error = crate::admin_cli::parse(&args).unwrap_err();
            assert_eq!(error, refusal("sign-in", "--session-file requires a path", "sign-in"));
        }
        let parsed = parse_request(&["whoami", "--session-file", "./--help"]);
        assert_eq!(parsed.session_file.unwrap(), std::path::Path::new("./--help"));
        assert_eq!(
            authenticated(parsed.operation),
            crate::admin_cli::Action::WhoAmI { json: false }
        );
    }

    #[test]
    fn parses_trailing_global_flags_hostnames_and_help() {
        let trailing = parse_request(&[
            "logs",
            "list",
            "--after",
            "42",
            "--mutations-only",
            "--endpoint",
            "mint.internal:50052",
            "--session-file",
            "/tmp/tok",
        ]);
        assert_eq!(
            trailing,
            crate::admin_cli::Request {
                endpoint: Some("mint.internal:50052".parse().unwrap()),
                ca_cert: None,
                session_file: Some(std::path::PathBuf::from("/tmp/tok")),
                operation: crate::admin_cli::Operation::Authenticated(
                    crate::admin_cli::Action::LogsList(Box::new(crate::admin_cli::LogsList {
                        order: database::queries::admin_logs::Order::Asc {
                            after: Some(database::types::AdminLogId::from_positive(42).unwrap()),
                        },
                        page_size: None,
                        methods: Vec::new(),
                        admin: None,
                        codes: Vec::new(),
                        since: None,
                        until: None,
                        mutations_only: true,
                        json: false,
                    }))
                ),
            }
        );
        let interleaved = parse_request(&[
            "logs",
            "--endpoint",
            "[::1]:50052",
            "list",
            "--session-file",
            "/tmp/tok",
            "--mutations-only",
            "--after",
            "42",
        ]);
        assert_eq!(interleaved.endpoint, Some("[::1]:50052".parse().unwrap()));
        assert_eq!(interleaved.session_file, Some(std::path::PathBuf::from("/tmp/tok")));
        assert_eq!(interleaved.operation, trailing.operation);

        assert!(
            crate::admin_cli::parse(&words(&[
                "whoami",
                "--endpoint",
                "localhost:50052",
                "--endpoint",
                "localhost:50053",
            ]))
            .is_err()
        );
        assert!(crate::admin_cli::parse(&words(&["whoami", "--endpoint"])).is_err());
        assert!(crate::admin_cli::parse(&words(&["whoami", "--session-file"])).is_err());

        for valid in [
            "127.0.0.1:50052",
            "localhost:50052",
            "mint.internal:50052",
            "admin-0.serialmint.svc.cluster.local:50052",
            "mint.example.org.:65535",
            "[::1]:50052",
            "[2001:db8::1]:443",
            "[fe80::1%2]:50052",
        ] {
            let parsed = parse_request(&["whoami", "--endpoint", valid]);
            assert_eq!(parsed.endpoint.unwrap().to_string(), format!("http://{valid}/"));
        }
        for invalid in [
            "",
            "localhost",
            "localhost:",
            ":50052",
            "localhost:99999",
            "localhost:+50052",
            "mint..internal:50052",
            "127.1:50052",
            "[localhost]:50052",
            "[::1].example.org:50052",
            "[::1]extra:50052",
            "127.0.0.1:1[::1]:50052",
            "localhost:50052/",
            "localhost:50052/path",
            "localhost:50052?q=1",
            "localhost:50052#frag",
            "user@localhost:50052",
            "user:pass@localhost:50052",
            "::1:50052",
            "local host:50052",
            "localhost:50052\n",
        ] {
            assert!(
                crate::admin_cli::parse(&words(&["whoami", "--endpoint", invalid])).is_err(),
                "should reject endpoint {invalid:?}"
            );
        }

        for flag in ["-h", "--help"] {
            assert_eq!(
                crate::admin_cli::parse(&words(&["permissions", "grant", flag])),
                Ok(crate::admin_cli::Parsed::Help(
                    crate::commands::HelpTopic::AdminPermissionsGrant
                ))
            );
            assert_eq!(
                crate::admin_cli::parse(&words(&[flag])),
                Ok(crate::admin_cli::Parsed::Help(crate::commands::HelpTopic::Admin))
            );
        }
    }

    #[test]
    fn a_cron_with_no_switch_row_uses_the_server_default() {
        use prost::Message as _;

        let cron = crate::proto::admin::Cron {
            key: "prune-cron-runs".to_owned(),
            switch: Some(crate::proto::admin::cron::Switch::NeverChanged(())),
            ..crate::proto::admin::Cron::default()
        };
        let mut legacy = Vec::new();
        prost::encoding::message::encode(1, &cron, &mut legacy);
        let response = crate::proto::admin::ListCronsResponse::decode(&legacy[..]).unwrap();
        let mut cron = response.crons[0].clone();
        assert_eq!(
            crate::admin_cli::format_cron_switch(&cron, response.enabled_by_default),
            "disabled (default)"
        );
        assert_eq!(crate::admin_cli::format_cron_switch(&cron, true), "enabled (default)");
        cron.default_enabled = Some(false);
        let mut encoded = Vec::new();
        cron.encode(&mut encoded).unwrap();
        let mut cron = crate::proto::admin::Cron::decode(&encoded[..]).unwrap();
        assert_eq!(crate::admin_cli::format_cron_switch(&cron, true), "disabled (default)");
        cron.default_enabled = Some(true);
        assert_eq!(crate::admin_cli::format_cron_switch(&cron, false), "enabled (default)");
        cron.switch = None;
        assert_eq!(crate::admin_cli::format_cron_switch(&cron, true), "unknown");
    }

    #[tokio::test]
    async fn helpers_format_parse_and_handle_tokens_correctly() {
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "2027-01-01T00:00:00").is_err());
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "2027-01-01 00:00:00Z").is_err());
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "2027-01T00:00:00Z").is_err());
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "2027-01-01T00:00Z").is_err());
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "2027-13-01T00:00:00Z").is_err());
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "2027-1-1T00:00:00Z").is_err());
        assert!(
            crate::admin_cli::parse_timestamp("--expires-at", "+2027-01-01T00:00:00Z").is_err()
        );
        assert!(crate::admin_cli::parse_timestamp("--expires-at", "999999999999999999").is_err());

        let mut crlf = "hello\r\n".to_owned();
        crate::admin_cli::trim_line_ending(&mut crlf);
        assert_eq!(crlf, "hello");
        let mut lf = "world\n".to_owned();
        crate::admin_cli::trim_line_ending(&mut lf);
        assert_eq!(lf, "world");

        assert_eq!(cashu::hex::encode_lowercase_slice(&[]), "");
        assert_eq!(cashu::hex::encode_lowercase_slice(&[0x00, 0x0a, 0xfe, 0xff]), "000afeff");

        assert_eq!(crate::admin_cli::format_timestamp(None), "-");
        assert_eq!(
            crate::admin_cli::format_timestamp(Some(&prost_types::Timestamp {
                seconds: 1_700_000_000,
                nanos: 500_000_000,
            })),
            "2023-11-14T22:13:20.5Z"
        );
        assert_eq!(crate::admin_cli::format_duration(None), "-");
        assert_eq!(
            crate::admin_cli::format_duration(Some(&prost_types::Duration {
                seconds: 5,
                nanos: 0,
            })),
            "5s"
        );
        assert_eq!(
            crate::admin_cli::format_duration(Some(&prost_types::Duration {
                seconds: 5,
                nanos: 123,
            })),
            "5.000000123s"
        );
        assert_eq!(
            crate::admin_cli::format_duration(Some(&prost_types::Duration {
                seconds: -1,
                nanos: -500_000_000,
            })),
            "-1.500000000s"
        );
        assert_eq!(
            crate::admin_cli::format_duration(Some(&prost_types::Duration {
                seconds: 0,
                nanos: 0,
            })),
            "0s"
        );
        assert_eq!(
            crate::admin_cli::format_duration(Some(&prost_types::Duration {
                seconds: -2,
                nanos: 0,
            })),
            "-2s"
        );
        assert_eq!(
            crate::admin_cli::format_duration(Some(&prost_types::Duration {
                seconds: 0,
                nanos: -500_000_000,
            })),
            "-0.500000000s"
        );
        assert_eq!(
            crate::admin_cli::session_parent_dir(std::path::Path::new("session.token")),
            None
        );
        assert_eq!(
            crate::admin_cli::session_parent_dir(std::path::Path::new("/a/session.token")),
            Some(std::path::Path::new("/a"))
        );
        assert_eq!(
            crate::admin_cli::format_status(
                features::admin_permissions::Rpc::WhoAmI,
                &tonic::Status::invalid_argument("bad\nmessage"),
            ),
            "invalid request: bad\\nmessage"
        );

        let dir = std::env::temp_dir().join("serialmint-cli-helpers-test");
        let nested = dir.join("nested");
        let token_file = nested.join("session.token");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(crate::admin_cli::read_session_token(&token_file).is_err());
        crate::admin_cli::remove_session_token(&token_file).unwrap();
        assert!(crate::admin_cli::write_session_token(&token_file, "").is_err());
        crate::admin_cli::write_session_token(&token_file, "tok-123").unwrap();
        assert_eq!(crate::admin_cli::read_session_token(&token_file).unwrap().as_str(), "tok-123");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let nested_mode = std::fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
            assert_eq!(nested_mode, 0o700);
            let existing = dir.join("existing");
            std::fs::create_dir_all(&existing).unwrap();
            std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o755)).unwrap();
            let existing_token = existing.join("session.token");
            crate::admin_cli::write_session_token(&existing_token, "tok-456").unwrap();
            let existing_mode = std::fs::metadata(&existing).unwrap().permissions().mode() & 0o777;
            assert_eq!(existing_mode, 0o755);
            let file_mode =
                std::fs::metadata(&existing_token).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
            let target = existing.join("victim.txt");
            std::fs::write(&target, "keep").unwrap();
            let link = existing.join("link.token");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(crate::admin_cli::write_session_token(&link, "tok-789").is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        }
        std::fs::write(&token_file, "").unwrap();
        assert!(crate::admin_cli::read_session_token(&token_file).is_err());
        let max_token = "a".repeat(crate::admin_cli::SESSION_TOKEN_FILE_BYTES_MAX);
        std::fs::write(&token_file, &max_token).unwrap();
        assert_eq!(crate::admin_cli::read_session_token(&token_file).unwrap().as_str(), max_token);
        std::fs::write(&token_file, vec![b'a'; crate::admin_cli::SESSION_TOKEN_FILE_BYTES_MAX + 1])
            .unwrap();
        assert!(crate::admin_cli::read_session_token(&token_file).is_err());
        let stat_err =
            crate::admin_cli::write_session_token(&token_file.join("child"), "tok").unwrap_err();
        assert!(stat_err.starts_with("stat "), "{stat_err}");
        let pid = std::process::id();
        let next_seq =
            crate::admin_cli::TEMP_FILE_SEQUENCE.load(std::sync::atomic::Ordering::Relaxed);
        let collider = dir.join(format!(".serialmint-admin-session.{pid}.{next_seq}.tmp"));
        std::fs::write(&collider, "taken").unwrap();
        let (created_tmp, tmp_file) = crate::admin_cli::create_temp_session_file(&dir).unwrap();
        assert_ne!(created_tmp, collider);
        drop(tmp_file);
        let missing_err =
            crate::admin_cli::create_temp_session_file(&dir.join("missing-dir")).unwrap_err();
        assert!(missing_err.starts_with("open "), "{missing_err}");
        assert!(crate::admin_cli::write_session_token(&dir, "tok-dir").is_err());
        crate::admin_cli::remove_session_token(&token_file).unwrap();
        assert!(!token_file.exists());
        assert!(crate::admin_cli::remove_session_token(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);

        let exact_line = vec![b'x'; crate::admin_cli::PROMPT_LINE_BYTES_MAX];
        let mut exact_in = std::io::Cursor::new(exact_line.as_slice());
        assert_eq!(
            crate::admin_cli::read_bounded_line(&mut exact_in, "Password").unwrap().len(),
            crate::admin_cli::PROMPT_LINE_BYTES_MAX
        );
        let oversized = vec![b'x'; crate::admin_cli::PROMPT_LINE_BYTES_MAX + 1];
        let mut oversized_in = std::io::Cursor::new(oversized.as_slice());
        assert!(crate::admin_cli::read_bounded_line(&mut oversized_in, "Password").is_err());

        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            let err = crate::admin_cli::EchoGuard::disable_on(std::os::fd::AsFd::as_fd(
                &std::io::stdin(),
            ))
            .err()
            .unwrap();
            assert!(err.starts_with("tcgetattr: "), "{err}");
        }

        let mut empty_in = std::io::Cursor::new(b"".as_slice());
        let mut out = Vec::new();
        let mut prompt = Vec::new();
        let mut io = crate::admin_cli::Io {
            interactive: true,
            input: crate::admin_cli::Input::Buffered(&mut empty_in),
            out: &mut out,
            prompt: &mut prompt,
        };
        assert!(io.prompt_secret("Password").await.is_err());
        assert!(io.prompt_line("Confirm").await.is_err());

        for (raw, expect_totp) in [
            (&b"123456\n"[..], true),
            (&b"ABCDEF\n"[..], false),
            (&b"12345\n"[..], false),
            (&b"ABCD-EFGH\n"[..], false),
        ] {
            let mut input = std::io::Cursor::new(raw);
            let mut io_factor = crate::admin_cli::Io {
                interactive: true,
                input: crate::admin_cli::Input::Buffered(&mut input),
                out: &mut out,
                prompt: &mut prompt,
            };
            let factor = crate::admin_cli::prompt_second_factor(&mut io_factor).await.unwrap();
            if expect_totp {
                assert!(matches!(factor, crate::admin_cli::SecondFactor::Totp(_)));
            } else {
                assert!(matches!(factor, crate::admin_cli::SecondFactor::Recovery(_)));
            }
        }
    }

    #[test]
    fn a_line_stdout_cannot_write_or_flush_is_an_error() {
        let mut full = <&mut [u8]>::default();
        let mut full_on_flush = std::io::BufWriter::new(<&mut [u8]>::default());
        let outs: [&mut dyn std::io::Write; 2] = [&mut full, &mut full_on_flush];
        for out in outs {
            let mut io = crate::admin_cli::Io {
                interactive: true,
                input: crate::admin_cli::Input::Buffered(&mut std::io::empty()),
                out,
                prompt: &mut std::io::sink(),
            };
            let error = io.write_line("signed out").unwrap_err();
            assert!(error.starts_with("stdout: "), "{error}");
        }
    }

    #[test]
    fn a_refusal_names_what_recovers_from_it() {
        let addresses = ["melt-pay-requested", "a-queue"].map(features::outbox::Address::new);
        let refused = |refusal: handlers::grpc::admin::refusal::Refusal| refusal.status();
        assert_eq!(
            crate::admin_cli::format_status(
                features::admin_permissions::Rpc::ListDeadMessages,
                &handlers::grpc::admin::refusal::not_an_outbox_address(&[]),
            ),
            "--address: not a handled outbox address; this server handles: no outbox addresses"
        );
        for (rpc, status, expected) in [
            (
                features::admin_permissions::Rpc::ListKeysets,
                handlers::grpc::admin::refusal::forbidden(
                    features::admin_permissions::Permission::LIST_KEYSETS,
                ),
                "not allowed: missing permission ListKeysets; ask an admin who holds \
                 GrantPermission to run `serialmint admin permissions grant <public_id> \
                 ListKeysets` with your public_id from `serialmint admin whoami`",
            ),
            (
                features::admin_permissions::Rpc::ListKeysets,
                refused(handlers::grpc::admin::refusal::Refusal::MustChangePassword),
                "not allowed: the password is the one the admin was made with: change it first; \
                 run `serialmint admin change-password`",
            ),
            (
                features::admin_permissions::Rpc::ListDeadMessages,
                handlers::grpc::admin::refusal::not_an_outbox_address(&addresses),
                "--address: not a handled outbox address; this server handles: \
                 melt-pay-requested, a-queue",
            ),
            (
                features::admin_permissions::Rpc::WhoAmI,
                refused(handlers::grpc::admin::refusal::Refusal::NoSession),
                "authentication failed: no session: sign in; run `serialmint admin sign-in \
                 <email>`",
            ),
            (
                features::admin_permissions::Rpc::RotateKeyset,
                refused(handlers::grpc::admin::refusal::Refusal::ActiveKeysetChanged),
                "--expected-active-keyset-id: the active keyset has already changed; run \
                 `serialmint admin keysets list`",
            ),
            (
                features::admin_permissions::Rpc::RotateKeyset,
                refused(handlers::grpc::admin::refusal::Refusal::LockedOut),
                "not allowed: the admin is locked out after failed sign-ins: try again later",
            ),
            (
                features::admin_permissions::Rpc::RotateKeyset,
                refused(handlers::grpc::admin::refusal::Refusal::StepUpExpired),
                "not possible now: passkey: the challenge to step up expired: begin again",
            ),
            (
                features::admin_permissions::Rpc::ReconcileStuckMelt,
                refused(handlers::grpc::admin::refusal::Refusal::MeltPaymentHashMismatch),
                "--payment-hash: does not match the melt quote's payment hash; run `serialmint \
                 admin melts list-pending`",
            ),
            (
                features::admin_permissions::Rpc::ReconcileStuckMelt,
                refused(handlers::grpc::admin::refusal::Refusal::MeltPreimageMismatch),
                "--preimage (secret prompt): SHA-256 does not match the quote payment hash; run \
                 `serialmint admin melts list-pending`",
            ),
            (
                features::admin_permissions::Rpc::ReconcileStuckMelt,
                refused(handlers::grpc::admin::refusal::Refusal::MeltDispatchInProgress),
                "--id: outbox payment delivery is still live; wait or inspect before failing; run \
                 `serialmint admin melts list-pending`",
            ),
            (
                features::admin_permissions::Rpc::DismissMessage,
                refused(handlers::grpc::admin::refusal::Refusal::MessageHasPendingMelt),
                "<id>: message is still referenced by a pending melt quote; run `serialmint \
                 admin melts list-pending`",
            ),
            (
                features::admin_permissions::Rpc::GrantPermission,
                refused(handlers::grpc::admin::refusal::Refusal::NoActiveAdmin),
                "<public_id>: no active admin has it; run `serialmint admin list`",
            ),
            (
                features::admin_permissions::Rpc::GrantPermission,
                refused(handlers::grpc::admin::refusal::Refusal::AlreadyGranted),
                "already exists: the admin holds a live grant of that RPC already; run \
                 `serialmint admin permissions list <public_id>`",
            ),
            (
                features::admin_permissions::Rpc::CreateMcpToken,
                refused(handlers::grpc::admin::refusal::Refusal::McpTokenNameTaken),
                "<name>: an MCP token not revoked yet has it; run `serialmint admin mcp-tokens \
                 list`",
            ),
            (
                features::admin_permissions::Rpc::RevokeMcpToken,
                refused(handlers::grpc::admin::refusal::Refusal::NoMcpToken),
                "<public_id>: no MCP token has it; run `serialmint admin mcp-tokens list`",
            ),
            (
                features::admin_permissions::Rpc::RevokeMcpToken,
                refused(handlers::grpc::admin::refusal::Refusal::McpTokenRevoked),
                "<public_id>: the MCP token is revoked already; run `serialmint admin mcp-tokens \
                 list`",
            ),
            (
                features::admin_permissions::Rpc::ConfirmTotp,
                refused(handlers::grpc::admin::refusal::Refusal::NoTotpEnrolment),
                "not possible now: no TOTP enrolment is pending: enrol first; run `serialmint \
                 admin totp enrol`",
            ),
            (
                features::admin_permissions::Rpc::EnrolTotp,
                refused(handlers::grpc::admin::refusal::Refusal::TotpOn),
                "not possible now: TOTP is on: remove it to enrol again; run `serialmint admin \
                 totp remove`",
            ),
        ] {
            assert_eq!(crate::admin_cli::format_status(rpc, &status), expected);
        }
    }

    #[test]
    fn a_status_is_plain_and_on_one_line_with_or_without_details() {
        for (rpc, status, expected) in [
            (
                features::admin_permissions::Rpc::SignIn,
                tonic::Status::unauthenticated(handlers::grpc::admin::REFUSED),
                "authentication failed: the email, the password or the second factor is wrong, \
                 or the admin can't sign in now",
            ),
            (
                features::admin_permissions::Rpc::ListKeysets,
                tonic::Status::permission_denied(handlers::grpc::admin::FORBIDDEN),
                "not allowed: the admin holds no live grant of this RPC",
            ),
            (
                features::admin_permissions::Rpc::RotateKeyset,
                tonic::Status::failed_precondition(handlers::grpc::admin::ACTIVE_KEYSET_CHANGED),
                "--expected-active-keyset-id: the active keyset has already changed; run \
                 `serialmint admin keysets list`",
            ),
            (
                features::admin_permissions::Rpc::ReconcileStuckMelt,
                tonic::Status::invalid_argument("resolution.settle.fee_paid_satoshis: too much"),
                "--fee-paid: too much; run `serialmint admin melts list-pending`",
            ),
            (
                features::admin_permissions::Rpc::ListKeysets,
                tonic::Status::failed_precondition(handlers::grpc::admin::ACTIVE_KEYSET_CHANGED),
                "not possible now: expected_active_keyset_id: the active keyset has already \
                 changed",
            ),
            (
                features::admin_permissions::Rpc::GetSolvency,
                tonic::Status::unimplemented(""),
                "not supported by this server",
            ),
            (
                features::admin_permissions::Rpc::WhoAmI,
                tonic::Status::unknown("transport error"),
                "result unknown: transport error",
            ),
            (
                features::admin_permissions::Rpc::WhoAmI,
                tonic::Status::internal("a\r\n\x1b[2Jb\u{202e}c"),
                "server error: a\\r\\n\\u{1b}[2Jb\\u{202e}c",
            ),
            (
                features::admin_permissions::Rpc::GrantPermission,
                handlers::grpc::admin::refusal::invalid_field(
                    "public_id",
                    "public_id is not a uuid",
                ),
                "<public_id>: is not a uuid",
            ),
            (
                features::admin_permissions::Rpc::GrantPermission,
                handlers::grpc::admin::refusal::invalid_field(
                    "public_id",
                    "public_id has the wrong version: 4",
                ),
                "<public_id>: has the wrong version: 4",
            ),
            (
                features::admin_permissions::Rpc::SetControls,
                handlers::grpc::admin::refusal::invalid_field("set", "set: bad\n\x1b[2J"),
                "--motd: bad\\n\\u{1b}[2J",
            ),
        ] {
            assert_eq!(crate::admin_cli::format_status(rpc, &status), expected);
        }
        for (number, name) in (0..).zip(crate::admin_cli::GRPC_CODE_NAMES) {
            let label = crate::admin_cli::status_label(tonic::Code::from(number));
            assert!(!label.contains(name), "{label}");
        }
    }

    #[tokio::test]
    async fn each_command_shows_a_refused_field_as_its_own_argument() {
        type Case<'a> = (&'a [&'a str], &'a str, &'a [(&'static str, &'a str)], &'a str);

        #[derive(Clone)]
        struct RefusingMock(std::sync::Arc<std::sync::Mutex<&'static str>>);

        impl tonic::server::NamedService for RefusingMock {
            const NAME: &'static str = "serialmint.admin.v1.AdminService";
        }

        impl tower::Service<tonic::codegen::http::Request<tonic::body::Body>> for RefusingMock {
            type Response = tonic::codegen::http::Response<tonic::body::Body>;
            type Error = std::convert::Infallible;
            type Future = std::future::Ready<Result<Self::Response, Self::Error>>;

            fn poll_ready(
                &mut self,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Result<(), Self::Error>> {
                std::task::Poll::Ready(Ok(()))
            }

            fn call(
                &mut self,
                _req: tonic::codegen::http::Request<tonic::body::Body>,
            ) -> Self::Future {
                let field = *self.0.lock().unwrap();
                let status = handlers::grpc::admin::refusal::invalid_field(
                    field,
                    &format!("{field}: refused"),
                );
                std::future::ready(Ok(status.into_http()))
            }
        }

        let dir = test_directory("refusing-mock");
        let token_path = dir.join("session.token");
        crate::admin_cli::write_session_token(&token_path, "test-token").unwrap();
        let refused_field = std::sync::Arc::new(std::sync::Mutex::new(""));
        let mock = RefusingMock(std::sync::Arc::clone(&refused_field));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(mock)
                .serve_with_incoming_shutdown(incoming, async { stopped.await.unwrap() })
                .await
        });
        let endpoint: crate::admin_cli::AdminEndpoint = addr.to_string().parse().unwrap();

        let uid = "01955555-5555-7555-8555-555555555555";
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x42; 32]);
        let hash = preimage.payment_hash().to_hex();
        let keyset_id = format!("01{}", "a".repeat(64));
        let rotate =
            ["keysets", "rotate", "--input-fee", "5", "--expected-active-keyset-id", &keyset_id];
        let settle = ["--settle", "--fee-paid", "1", "--reason", "why"];
        let reconcile =
            ["melts", "reconcile", "--id", "7", "--pay-message-id", "8", "--payment-hash", &hash];
        let reconcile = [&reconcile[..], &settle[..]].concat();
        let settle_input = format!("yes\n{}\npw\n\n", preimage.to_hex());
        let settle_input = settle_input.as_str();
        let credentials = [
            ("password", "password"),
            ("totp_code", "TOTP code"),
            ("recovery_code", "recovery code"),
        ];
        let grant = ["permissions", "grant", uid, "ListKeysets"];
        let revoke = ["permissions", "revoke", uid, "ListKeysets"];
        let dismiss = ["messages", "dismiss", "7", "--reason", "why"];
        let keysets = "; run `serialmint admin keysets list`";
        let melts = "; run `serialmint admin melts list-pending`";
        let dead = "; run `serialmint admin messages list-dead`";
        let crons = "; run `serialmint admin crons list`";
        let cases: &[Case<'_>] = &[
            (
                &["sign-in", "a@example.com"],
                "pw\n\n",
                &[
                    ("email", "<email>"),
                    ("password", "password"),
                    ("totp_code", "TOTP code"),
                    ("recovery_code", "recovery code"),
                ],
                "",
            ),
            (
                &["change-password"],
                "old\nnew\nnew\n\n",
                &[("current_password", "current password"), ("new_password", "new password")],
                "",
            ),
            (&["totp", "confirm"], "pw\n123456\n", &[("totp_code", "TOTP code")], ""),
            (&["totp", "remove"], "pw\n\n", &credentials, ""),
            (&["list"], "", &[("after", "--after")], ""),
            (
                &["permissions", "list", uid],
                "",
                &[
                    ("public_id", "<public_id>"),
                    ("after", "--after"),
                    ("status", "--status"),
                    ("status.kind", "--status"),
                ],
                "",
            ),
            (
                &grant,
                "pw\n\n",
                &[
                    ("public_id", "<public_id>"),
                    ("method", "<method>"),
                    ("expires_at", "--expires-at"),
                ],
                "",
            ),
            (&revoke, "pw\n\n", &[("public_id", "<public_id>"), ("method", "<method>")], ""),
            (&["mcp-tokens", "list"], "", &[("after", "--after")], ""),
            (
                &["mcp-tokens", "create", "laptop", "--expires-at", "1800000000"],
                "pw\n\n",
                &[("name", "<name>"), ("expires_at", "--expires-at")],
                "",
            ),
            (&["mcp-tokens", "revoke", uid], "yes\n", &[("public_id", "<public_id>")], ""),
            (
                &["mcp-calls", "list"],
                "",
                &[
                    ("after", "--after"),
                    ("before", "--before"),
                    ("page_size", "--page-size"),
                    ("token_public_id", "--token-id"),
                    ("tools", "--tool"),
                    ("outcomes", "--outcome"),
                    ("from", "--since"),
                    ("to", "--until"),
                ],
                "",
            ),
            (&["crons", "enable", "a-cron"], "", &[("key", "<key>")], crons),
            (
                &rotate,
                "yes\npw\n\n",
                &[
                    ("unit", "--unit"),
                    ("input_fee.parts_per_thousand", "--input-fee"),
                    ("expected_active_keyset_id", "--expected-active-keyset-id"),
                ],
                keysets,
            ),
            (&rotate, "yes\npw\n\n", &credentials, ""),
            (
                &["logs", "list"],
                "",
                &[
                    ("after", "--after"),
                    ("before", "--before"),
                    ("page_size", "--page-size"),
                    ("methods", "--method"),
                    ("admin_public_id", "--admin"),
                    ("response_codes", "--code"),
                    ("from", "--since"),
                    ("to", "--until"),
                ],
                "",
            ),
            (
                &["melts", "list-pending"],
                "",
                &[("after.id", "--after"), ("after.pending_at", "--after")],
                "",
            ),
            (
                &reconcile,
                settle_input,
                &[
                    ("id", "--id"),
                    ("expected_pay_message_id", "--pay-message-id"),
                    ("expected_payment_hash", "--payment-hash"),
                    ("resolution.settle.preimage", "--preimage (secret prompt)"),
                    ("resolution.settle.fee_paid_satoshis", "--fee-paid"),
                ],
                melts,
            ),
            (&reconcile, settle_input, &credentials, ""),
            (&reconcile, settle_input, &[("reason", "--reason")], ""),
            (&["messages", "list-dead"], "", &[("address", "--address"), ("after", "--after")], ""),
            (&["messages", "revive", "7"], "yes\n", &[("id", "<id>")], dead),
            (&dismiss, "yes\n", &[("id", "<id>")], dead),
            (&dismiss, "yes\n", &[("reason", "--reason")], ""),
            (&["controls", "set", "--motd", "hi"], "pw\n\n", &[("set", "--motd")], ""),
            (&["controls", "set", "--motd", "hi"], "pw\n\n", &credentials, ""),
        ];
        for (args, input, fields, next_step) in cases {
            for (field, argument) in *fields {
                *refused_field.lock().unwrap() = field;
                let shown = run_cli(&endpoint, &token_path, args, input).await.unwrap_err();
                assert_eq!(shown, format!("{argument}: refused{next_step}"), "{args:?} {field}");
            }
        }

        shutdown.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn second_factor_preserves_the_variant_and_code_for_each_request() {
        type SignIn = crate::proto::admin::sign_in_request::SecondFactor;
        type ChangePassword = crate::proto::admin::change_password_request::SecondFactor;
        type PasswordProof = crate::proto::admin::password_proof::SecondFactor;

        let totp =
            || crate::admin_cli::SecondFactor::Totp(zeroize::Zeroizing::new("123456".to_owned()));
        let recovery = || {
            crate::admin_cli::SecondFactor::Recovery(zeroize::Zeroizing::new(
                "ABCD-EFGH".to_owned(),
            ))
        };
        let none = || crate::admin_cli::SecondFactor::None;

        assert!(matches!(SignIn::from(totp()), SignIn::TotpCode(code) if code == "123456"));
        assert!(matches!(
            SignIn::from(recovery()),
            SignIn::RecoveryCode(code) if code == "ABCD-EFGH"
        ));
        assert!(matches!(SignIn::from(none()), SignIn::None(())));

        assert!(matches!(
            ChangePassword::from(totp()),
            ChangePassword::TotpCode(code) if code == "123456"
        ));
        assert!(matches!(
            ChangePassword::from(recovery()),
            ChangePassword::RecoveryCode(code) if code == "ABCD-EFGH"
        ));
        assert!(matches!(ChangePassword::from(none()), ChangePassword::None(())));

        assert!(matches!(
            PasswordProof::from(totp()),
            PasswordProof::TotpCode(code) if code == "123456"
        ));
        assert!(matches!(
            PasswordProof::from(recovery()),
            PasswordProof::RecoveryCode(code) if code == "ABCD-EFGH"
        ));
        assert!(matches!(PasswordProof::from(none()), PasswordProof::None(())));
    }

    #[tokio::test]
    async fn run_fails_when_endpoint_is_unreachable() {
        let missing = std::env::temp_dir().join("serialmint-cli-run-missing.token");
        let _ = std::fs::remove_file(&missing);
        let request = crate::admin_cli::Request {
            endpoint: Some("127.0.0.1:1".parse().unwrap()),
            ca_cert: None,
            session_file: Some(missing),
            operation: crate::admin_cli::Operation::Authenticated(
                crate::admin_cli::Action::WhoAmI { json: false },
            ),
        };
        let error = crate::admin_cli::run(request).await.unwrap_err();
        assert!(error.contains("serialmint admin sign-in <email>"), "{error}");
    }

    #[test]
    fn admin_endpoint_and_wildcard_dialing_work_for_uris_and_sockets() {
        let bare_v4: crate::admin_cli::AdminEndpoint = "127.0.0.1:50052".parse().unwrap();
        assert_eq!(bare_v4.uri().scheme_str(), Some("http"));
        assert_eq!(bare_v4.to_string(), "http://127.0.0.1:50052/");

        let bare_v6: crate::admin_cli::AdminEndpoint = "[::1]:50052".parse().unwrap();
        assert_eq!(bare_v6.uri().scheme_str(), Some("http"));
        assert_eq!(bare_v6.to_string(), "http://[::1]:50052/");

        let plain_host: crate::admin_cli::AdminEndpoint =
            "http://mint.internal:50052".parse().unwrap();
        assert_eq!(plain_host.uri().scheme_str(), Some("http"));
        assert_eq!(plain_host.uri().host(), Some("mint.internal"));

        let tls_host: crate::admin_cli::AdminEndpoint =
            "https://mint.example.com:443".parse().unwrap();
        assert_eq!(tls_host.uri().scheme_str(), Some("https"));
        assert_eq!(tls_host.uri().host(), Some("mint.example.com"));

        let https_default_port: crate::admin_cli::AdminEndpoint =
            "https://mint.example.com".parse().unwrap();
        assert_eq!(https_default_port.uri().scheme_str(), Some("https"));

        for bad in [
            "",
            "bad",
            "ftp://mint.example.com:443",
            "https://user:pass@mint.example.com:443",
            "https://mint.example.com:443/v1",
            "https://mint.example.com:443?a=1",
            "https://",
            "https://:443",
            "http://mint..internal",
            "http://127.1",
            "http://localhost:",
            "https://localhost:65536",
            "https://localhost:+443",
            "https://localhost:abc",
            "https://localhost:443#fragment",
            "https://localhost/#",
            "https://[localhost]",
            "https://[::1].example.org:443",
            "https://[::1]extra",
            "https://[::1]:invalid",
            "https://[::1]:99999",
            "http://127.0.0.1:1[::1]:50052",
        ] {
            assert!(bad.parse::<crate::admin_cli::AdminEndpoint>().is_err(), "{bad}");
        }

        assert_eq!(
            crate::admin_cli::dial_socket_addr("0.0.0.0:50052".parse().unwrap()),
            "127.0.0.1:50052".parse().unwrap()
        );
        assert_eq!(
            crate::admin_cli::dial_socket_addr("[::]:50052".parse().unwrap()),
            "[::1]:50052".parse().unwrap()
        );
        assert_eq!(
            crate::admin_cli::dial_socket_addr("10.0.0.5:50052".parse().unwrap()),
            "10.0.0.5:50052".parse().unwrap()
        );
        assert_eq!(
            crate::admin_cli::dial_socket_addr("[2001:db8::1]:50052".parse().unwrap()),
            "[2001:db8::1]:50052".parse().unwrap()
        );

        for address in
            ["https://[::1]", "https://[::1]:443", "https://127.0.0.1:65535", "http://localhost"]
        {
            let endpoint =
                format!("{address}/").parse::<crate::admin_cli::AdminEndpoint>().unwrap();
            assert_eq!(endpoint.to_string(), format!("{address}/"));
        }
        for args in [
            &["whoami", "--ca-cert", "ca.pem"][..],
            &["whoami", "--ca-cert", "ca.pem", "--endpoint", "http://localhost"],
            &["--endpoint", "localhost:443", "whoami", "--ca-cert", "ca.pem"],
        ] {
            let parsed = parse_request(args);
            let error = crate::admin_cli::resolve_endpoint_with(
                parsed.endpoint,
                parsed.ca_cert,
                || Ok(None),
                || Ok(None),
                || Ok("127.0.0.1:50052".parse().unwrap()),
            )
            .unwrap_err();
            assert!(error.contains("https://"), "{error}");
            assert!(error.contains("--ca-cert"), "{error}");
        }
    }

    fn resolve_cli_endpoint(request: crate::admin_cli::Request) -> crate::admin_cli::AdminEndpoint {
        crate::admin_cli::resolve_endpoint_with(
            request.endpoint,
            request.ca_cert,
            || Ok(None),
            || Ok(None),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap()
    }

    #[test]
    fn resolve_endpoint_enforces_precedence_and_ca_cert_scheme_validation() {
        let cli_https = "https://cli.example.com:443".parse().unwrap();
        let resolved = crate::admin_cli::resolve_endpoint_with(
            Some(cli_https),
            Some(std::path::PathBuf::from("/cli/ca.pem")),
            || panic!("SERIALMINT_ADMIN_ENDPOINT should not be read when --endpoint is set"),
            || panic!("SERIALMINT_ADMIN_CA_CERT should not be read when --ca-cert is set"),
            || panic!("ADMIN_GRPC_SOCKET should not be read when --endpoint is set"),
        )
        .unwrap();
        assert_eq!(
            resolved,
            crate::admin_cli::AdminEndpoint::Https {
                authority: "cli.example.com:443".parse().unwrap(),
                ca_cert: Some(std::path::PathBuf::from("/cli/ca.pem")),
            }
        );

        let from_env = crate::admin_cli::resolve_endpoint_with(
            None,
            None,
            || Ok(Some("https://env.example.com:443".to_owned())),
            || Ok(Some(std::path::PathBuf::from("/env/ca.pem"))),
            || panic!("ADMIN_GRPC_SOCKET should not be read when SERIALMINT_ADMIN_ENDPOINT is set"),
        )
        .unwrap();
        assert_eq!(
            from_env,
            crate::admin_cli::AdminEndpoint::Https {
                authority: "env.example.com:443".parse().unwrap(),
                ca_cert: Some(std::path::PathBuf::from("/env/ca.pem")),
            }
        );

        let cli_ca_with_env_endpoint = crate::admin_cli::resolve_endpoint_with(
            None,
            Some(std::path::PathBuf::from("/cli/ca.pem")),
            || Ok(Some("https://env.example.com:443".to_owned())),
            || panic!("SERIALMINT_ADMIN_CA_CERT should not be read when --ca-cert is set"),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap();
        assert_eq!(
            cli_ca_with_env_endpoint,
            crate::admin_cli::AdminEndpoint::Https {
                authority: "env.example.com:443".parse().unwrap(),
                ca_cert: Some(std::path::PathBuf::from("/cli/ca.pem")),
            }
        );

        let env_ca_with_cli_endpoint = crate::admin_cli::resolve_endpoint_with(
            Some("https://cli.example.com:443".parse().unwrap()),
            None,
            || panic!("SERIALMINT_ADMIN_ENDPOINT should not be read"),
            || Ok(Some(std::path::PathBuf::from("/env/ca.pem"))),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap();
        assert_eq!(
            env_ca_with_cli_endpoint,
            crate::admin_cli::AdminEndpoint::Https {
                authority: "cli.example.com:443".parse().unwrap(),
                ca_cert: Some(std::path::PathBuf::from("/env/ca.pem")),
            }
        );

        let env_https_system_roots = crate::admin_cli::resolve_endpoint_with(
            None,
            None,
            || Ok(Some("https://env.example.com:443".to_owned())),
            || Ok(None),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap();
        assert_eq!(
            env_https_system_roots,
            crate::admin_cli::AdminEndpoint::Https {
                authority: "env.example.com:443".parse().unwrap(),
                ca_cert: None,
            }
        );

        let fallback_socket = crate::admin_cli::resolve_endpoint_with(
            None,
            None,
            || Ok(None),
            || Ok(None),
            || Ok("0.0.0.0:50052".parse().unwrap()),
        )
        .unwrap();
        assert_eq!(fallback_socket.to_string(), "http://127.0.0.1:50052/");

        let env_ca_on_socket = crate::admin_cli::resolve_endpoint_with(
            None,
            None,
            || Ok(None),
            || Ok(Some(std::path::PathBuf::from("/env/ca.pem"))),
            || Ok("127.0.0.1:50052".parse().unwrap()),
        )
        .unwrap_err();
        assert!(env_ca_on_socket.contains("SERIALMINT_ADMIN_CA_CERT"), "{env_ca_on_socket}");
        assert!(env_ca_on_socket.contains("ADMIN_GRPC_SOCKET"), "{env_ca_on_socket}");
        assert!(env_ca_on_socket.contains("https://"), "{env_ca_on_socket}");

        let cli_ca_on_env_http = crate::admin_cli::resolve_endpoint_with(
            None,
            Some(std::path::PathBuf::from("/cli/ca.pem")),
            || Ok(Some("http://mint.internal:50052".to_owned())),
            || Ok(None),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap_err();
        assert!(cli_ca_on_env_http.contains("--ca-cert"), "{cli_ca_on_env_http}");
        assert!(cli_ca_on_env_http.contains("SERIALMINT_ADMIN_ENDPOINT"), "{cli_ca_on_env_http}");

        let env_ca_on_cli_http = crate::admin_cli::resolve_endpoint_with(
            Some("http://127.0.0.1:50052".parse().unwrap()),
            None,
            || Ok(None),
            || Ok(Some(std::path::PathBuf::from("/env/ca.pem"))),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap_err();
        assert!(env_ca_on_cli_http.contains("SERIALMINT_ADMIN_CA_CERT"), "{env_ca_on_cli_http}");
        assert!(env_ca_on_cli_http.contains("--endpoint"), "{env_ca_on_cli_http}");

        let bad_env_endpoint = crate::admin_cli::resolve_endpoint_with(
            None,
            None,
            || Ok(Some("ftp://mint.example.com".to_owned())),
            || Ok(None),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap_err();
        assert!(bad_env_endpoint.contains("SERIALMINT_ADMIN_ENDPOINT"), "{bad_env_endpoint}");
    }

    #[test]
    fn ca_cert_must_contain_valid_certificates_and_fit_within_one_mib() {
        let dir = test_directory("ca-cert");
        let path = dir.join("ca.pem");
        let endpoint = resolve_cli_endpoint(parse_request(&[
            "whoami",
            "--endpoint",
            "https://localhost",
            "--ca-cert",
            path.to_str().unwrap(),
        ]));
        let missing_ca = crate::admin_cli::build_endpoint(&endpoint).unwrap_err();
        assert!(missing_ca.contains("ca-cert"), "{missing_ca}");
        for invalid in [
            "",
            "no certificate",
            "-----BEGIN CERTIFICATE-----\nYQ==\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\n??\n-----END CERTIFICATE-----",
        ] {
            std::fs::write(&path, invalid).unwrap();
            let error = crate::admin_cli::build_endpoint(&endpoint).unwrap_err();
            assert!(error.contains("ca-cert"), "{error}");
        }

        let exact_path = dir.join("exact.pem");
        let exact_bytes = vec![b'a'; 1_048_576];
        std::fs::write(&exact_path, &exact_bytes).unwrap();
        assert_eq!(crate::admin_cli::read_ca_cert_pem(&exact_path).unwrap(), exact_bytes);

        let oversized_path = dir.join("oversized.pem");
        std::fs::write(&oversized_path, vec![b'a'; 1_048_577]).unwrap();
        let oversized_err = crate::admin_cli::read_ca_cert_pem(&oversized_path).unwrap_err();
        assert!(oversized_err.contains("exceeds"), "{oversized_err}");

        let empty_path = dir.join("empty.pem");
        std::fs::write(&empty_path, b"").unwrap();
        let empty_err = crate::admin_cli::read_ca_cert_pem(&empty_path).unwrap_err();
        assert!(empty_err.contains("empty"), "{empty_err}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn test_directory(name: &str) -> std::path::PathBuf {
        let directory =
            std::env::temp_dir().join(format!("serialmint-cli-{name}-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        directory
    }

    const TEST_CA_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBbzCCARSgAwIBAgICEAAwCgYIKoZIzj0EAwIwHTEbMBkGA1UEAwwSc2VyaWFs
bWludC10ZXN0LWNhMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAwMTAxMDAwMDAwWjAd
MRswGQYDVQQDDBJzZXJpYWxtaW50LXRlc3QtY2EwWTATBgcqhkjOPQIBBggqhkjO
PQMBBwNCAATymXM+YS9fCjoTI7TlrT5htkrlcwU+NMqzmCu2PtPZsIPhKKTVz0/E
/VaeOBDe3vM9PQpLBb1Bg4Gfz5DP6606o0IwQDAPBgNVHRMBAf8EBTADAQH/MA4G
A1UdDwEB/wQEAwIBBjAdBgNVHQ4EFgQUP4Lr+pTURUFjUejbsm3aJU9HDYwwCgYI
KoZIzj0EAwIDSQAwRgIhAKdmKQY6Bswe9/WgZiLZa2qUjxkqFghrda4VEE6xQTOh
AiEAwS7008ic4Mh8ZhT5Adu0xhAY8KpMUfQog4fLxDUkwrM=
-----END CERTIFICATE-----
";

    const TEST_SERVER_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBtTCCAVygAwIBAgICEAEwCgYIKoZIzj0EAwIwHTEbMBkGA1UEAwwSc2VyaWFs
bWludC10ZXN0LWNhMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAwMTAxMDAwMDAwWjAU
MRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAASR
0Oe2TEauN9sEPq/cg/30q0G4KR6bsMsB2ScrMXtLNHSawQEybR1P+2b1do0hq7fQ
h7LnB5QL3f3Mz9au0AMWo4GSMIGPMAwGA1UdEwEB/wQCMAAwDgYDVR0PAQH/BAQD
AgeAMBMGA1UdJQQMMAoGCCsGAQUFBwMBMBoGA1UdEQQTMBGCCWxvY2FsaG9zdIcE
fwAAATAdBgNVHQ4EFgQURaKpzsXLWk/qN8EuBO0+3t3DgoIwHwYDVR0jBBgwFoAU
P4Lr+pTURUFjUejbsm3aJU9HDYwwCgYIKoZIzj0EAwIDRwAwRAIgWQY2cSPr6qiz
anD1pQU+/A9AoCzjg4Lr+y+CGmT+88ECIHducG0raOFb9zoW0LAI6cFtpK2qcQtZ
OthjmdhAeBY1
-----END CERTIFICATE-----
";

    const TEST_SERVER_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIHW4KrEtBK3ExM2qs4LWXyPvhVmOtUREkFTxHiqQsK7IoAoGCCqGSM49
AwEHoUQDQgAEkdDntkxGrjfbBD6v3IP99KtBuCkem7DLAdknKzF7SzR0msEBMm0d
T/tm9XaNIau30Iey5weUC939zM/WrtADFg==
-----END EC PRIVATE KEY-----
";

    #[derive(Clone, Default)]
    struct MockAdminGrpc {
        list_keysets_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        rotated_expected_ids: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        cron_switches: std::sync::Arc<std::sync::Mutex<Vec<(String, bool)>>>,
        revived_ids: std::sync::Arc<std::sync::Mutex<Vec<i64>>>,
        dismissed: std::sync::Arc<std::sync::Mutex<Vec<(i64, String)>>>,
        mutations: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl tonic::server::NamedService for MockAdminGrpc {
        const NAME: &'static str = "serialmint.admin.v1.AdminService";
    }

    impl tower::Service<tonic::codegen::http::Request<tonic::body::Body>> for MockAdminGrpc {
        type Response = tonic::codegen::http::Response<tonic::body::Body>;
        type Error = std::convert::Infallible;
        type Future = std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
        >;

        fn poll_ready(
            &mut self,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn call(&mut self, req: tonic::codegen::http::Request<tonic::body::Body>) -> Self::Future {
            let list_calls = std::sync::Arc::clone(&self.list_keysets_calls);
            let rotated_ids = std::sync::Arc::clone(&self.rotated_expected_ids);
            let cron_switches = std::sync::Arc::clone(&self.cron_switches);
            let revived_ids = std::sync::Arc::clone(&self.revived_ids);
            let dismissed = std::sync::Arc::clone(&self.dismissed);
            let mutations = std::sync::Arc::clone(&self.mutations);
            Box::pin(async move {
                let path = req.uri().path().to_owned();
                let body_bytes =
                    axum::body::to_bytes(axum::body::Body::new(req.into_body()), 64 * 1024)
                        .await
                        .unwrap();
                let payload = if body_bytes.len() >= 5 { &body_bytes[5..] } else { &[] };
                if !path.ends_with("/WhoAmI")
                    && !path.ends_with("/ListKeysets")
                    && !path.ends_with("/GetControls")
                {
                    mutations.lock().unwrap().push(path.clone());
                }
                let reply_bytes = match path.as_str() {
                    "/serialmint.admin.v1.AdminService/GrantPermission"
                    | "/serialmint.admin.v1.AdminService/RevokePermission" => Vec::new(),
                    "/serialmint.admin.v1.AdminService/ReconcileStuckMelt" => {
                        type Resolution =
                            crate::proto::admin::reconcile_stuck_melt_request::Resolution;
                        type Outcome = crate::proto::admin::reconcile_stuck_melt_response::Outcome;
                        let decoded: crate::proto::admin::ReconcileStuckMeltRequest =
                            prost::Message::decode(payload).unwrap();
                        let outcome = match decoded.resolution.unwrap() {
                            Resolution::Settle(_) => {
                                Outcome::Settled(crate::proto::admin::ReconcileStuckMeltSettled {
                                    change_count: 3,
                                })
                            },
                            Resolution::FailDeadRevivals(_)
                            | Resolution::FailExpired(())
                            | Resolution::FailFinished(()) => Outcome::Failed(()),
                        };
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::ReconcileStuckMeltResponse {
                                outcome: Some(outcome),
                            },
                        )
                    },
                    "/serialmint.admin.v1.AdminService/RevokeMcpToken" => {
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::RevokeMcpTokenResponse {},
                        )
                    },
                    "/serialmint.admin.v1.AdminService/CreateMcpToken" => {
                        let decoded: crate::proto::admin::CreateMcpTokenRequest =
                            prost::Message::decode(payload).unwrap();
                        assert_eq!(decoded.name, "laptop");
                        assert_eq!(decoded.expires_at.unwrap().seconds, 1_800_000_000);
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::CreateMcpTokenResponse {
                                public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                                token: "serialmint_mcp_shown_once".to_owned(),
                            },
                        )
                    },
                    "/serialmint.admin.v1.AdminService/WhoAmI" => {
                        let msg = crate::proto::admin::WhoAmIResponse {
                            public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                            password_must_change: false,
                            permissions: vec![
                                "/serialmint.admin.v1.AdminService/GetActivity".to_owned(),
                                "/serialmint.admin.v1.AdminService/GetSolvency".to_owned(),
                            ],
                            totp_on: true,
                        };
                        prost::Message::encode_to_vec(&msg)
                    },
                    "/serialmint.admin.v1.AdminService/ListKeysets" => {
                        list_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let response =
                            tonic::Status::permission_denied("missing ListKeysets").into_http();
                        return Ok(response);
                    },
                    "/serialmint.admin.v1.AdminService/RotateKeyset" => {
                        let decoded: crate::proto::admin::RotateKeysetRequest =
                            prost::Message::decode(payload).unwrap();
                        rotated_ids.lock().unwrap().push(decoded.expected_active_keyset_id);
                        let msg = crate::proto::admin::RotateKeysetResponse {
                            keyset_id: ROTATED_KEYSET_ID.to_owned(),
                            unit: Some(crate::proto::admin::rotate_keyset_response::Unit::Sat(())),
                            derivation_index: 2,
                            input_fee_parts_per_thousand: 75,
                        };
                        prost::Message::encode_to_vec(&msg)
                    },
                    "/serialmint.admin.v1.AdminService/SetCronEnabled" => {
                        let decoded: crate::proto::admin::SetCronEnabledRequest =
                            prost::Message::decode(payload).unwrap();
                        let enabled = match decoded.switch.unwrap() {
                            crate::proto::admin::set_cron_enabled_request::Switch::On(()) => true,
                            crate::proto::admin::set_cron_enabled_request::Switch::Off(()) => false,
                        };
                        cron_switches.lock().unwrap().push((decoded.key, enabled));
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::SetCronEnabledResponse {},
                        )
                    },
                    "/serialmint.admin.v1.AdminService/ReviveMessage" => {
                        let decoded: crate::proto::admin::ReviveMessageRequest =
                            prost::Message::decode(payload).unwrap();
                        revived_ids.lock().unwrap().push(decoded.id);
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::ReviveMessageResponse {},
                        )
                    },
                    "/serialmint.admin.v1.AdminService/DismissMessage" => {
                        let decoded: crate::proto::admin::DismissMessageRequest =
                            prost::Message::decode(payload).unwrap();
                        dismissed.lock().unwrap().push((decoded.id, decoded.reason));
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::DismissMessageResponse {},
                        )
                    },
                    "/serialmint.admin.v1.AdminService/GetControls" => {
                        prost::Message::encode_to_vec(
                            &crate::proto::admin::GetControlsResponse::default(),
                        )
                    },
                    "/serialmint.admin.v1.AdminService/SetControls" => {
                        let decoded: crate::proto::admin::SetControlsRequest =
                            prost::Message::decode(payload).unwrap();
                        let motd = match decoded.motd_update {
                            Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                                text,
                            )) => Some(text),
                            _ => None,
                        };
                        prost::Message::encode_to_vec(&crate::proto::admin::SetControlsResponse {
                            mint_disabled: decoded.mint_disabled.unwrap_or(false),
                            melt_disabled: decoded.melt_disabled.unwrap_or(false),
                            motd: motd.clone(),
                            effective_motd: motd,
                        })
                    },
                    other => {
                        let response = tonic::Status::unimplemented(other).into_http();
                        return Ok(response);
                    },
                };
                let mut framed = Vec::with_capacity(5 + reply_bytes.len());
                framed.push(0);
                framed.extend_from_slice(&u32::try_from(reply_bytes.len()).unwrap().to_be_bytes());
                framed.extend_from_slice(&reply_bytes);
                let response = tonic::codegen::http::Response::builder()
                    .status(200)
                    .header("content-type", "application/grpc")
                    .header("grpc-status", "0")
                    .body(tonic::body::Body::new(axum::body::Body::from(framed)))
                    .unwrap();
                Ok(response)
            })
        }
    }

    #[tokio::test]
    async fn tls_ca_cert_and_rotate_with_expected_active_keyset_id_work() {
        let dir = test_directory("tls-mock");
        let ca_path = dir.join("ca.pem");
        std::fs::write(&ca_path, TEST_CA_PEM).unwrap();
        let token_path = dir.join("session.token");
        crate::admin_cli::write_session_token(&token_path, "test-token").unwrap();

        let list_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rotated_ids = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let cron_switches = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let revived_ids = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let dismissed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockAdminGrpc {
            list_keysets_calls: std::sync::Arc::clone(&list_calls),
            rotated_expected_ids: std::sync::Arc::clone(&rotated_ids),
            cron_switches: std::sync::Arc::clone(&cron_switches),
            revived_ids: std::sync::Arc::clone(&revived_ids),
            dismissed: std::sync::Arc::clone(&dismissed),
            mutations: std::sync::Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let identity =
            tonic::transport::Identity::from_pem(TEST_SERVER_CERT_PEM, TEST_SERVER_KEY_PEM);
        let server_tls = tonic::transport::ServerTlsConfig::new().identity(identity);
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .tls_config(server_tls)
                .unwrap()
                .add_service(mock)
                .serve_with_incoming_shutdown(incoming, async { stopped.await.unwrap() })
                .await
        });

        let url = format!("https://{addr}");
        let untrusted = url.parse().unwrap();
        assert!(run_cli(&untrusted, &token_path, &["whoami"], "").await.is_err());
        let trusted = resolve_cli_endpoint(parse_request(&[
            "whoami",
            "--endpoint",
            &url,
            "--ca-cert",
            ca_path.to_str().unwrap(),
        ]));
        let (whoami, _) = run_cli(&trusted, &token_path, &["whoami"], "").await.unwrap();
        assert!(whoami.contains("01955555-5555-7555-8555-555555555555"), "{whoami}");

        let from_env = crate::admin_cli::resolve_endpoint_with(
            None,
            None,
            || Ok(Some(url.clone())),
            || Ok(Some(ca_path.clone())),
            || panic!("ADMIN_GRPC_SOCKET should not be read"),
        )
        .unwrap();
        let (env_whoami, _) = run_cli(&from_env, &token_path, &["whoami"], "").await.unwrap();
        assert!(env_whoami.contains("01955555-5555-7555-8555-555555555555"), "{env_whoami}");

        let rotate = [
            "keysets",
            "rotate",
            "--expected-active-keyset-id",
            ACTIVE_KEYSET_ID,
            "--input-fee",
            "75",
        ];
        let aborted = run_cli(&trusted, &token_path, &rotate, "no\n").await.unwrap_err();
        assert!(aborted.contains("aborted"), "{aborted}");
        assert!(rotated_ids.lock().unwrap().is_empty());
        let (output, prompt) =
            run_cli(&trusted, &token_path, &rotate, "yes\nsecret-pass\n\n").await.unwrap();
        assert_eq!(list_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(*rotated_ids.lock().unwrap(), [ACTIVE_KEYSET_ID]);
        assert!(prompt.contains(ACTIVE_KEYSET_ID), "{prompt}");
        assert!(prompt.contains("  new_input_fee_ppk: 75\n"), "{prompt}");
        assert!(output.contains(&format!("rotated to {ROTATED_KEYSET_ID}")), "{output}");

        let disable_args = ["crons", "disable", "settle-pending-melts"];
        for bad in ["no\n", "YES\n", "y\n"] {
            let aborted = run_cli(&trusted, &token_path, &disable_args, bad).await.unwrap_err();
            assert_eq!(aborted, "cron disable aborted", "{bad:?}");
        }
        assert!(cron_switches.lock().unwrap().is_empty());
        let (out, prompt) = run_cli(&trusted, &token_path, &disable_args, "yes\n").await.unwrap();
        assert!(prompt.contains("settle-pending-melts"), "{prompt}");
        assert!(prompt.contains("until re-enabled"), "{prompt}");
        assert!(prompt.contains("Type yes to confirm"), "{prompt}");
        assert_eq!(out, "cron settle-pending-melts: disabled\n");

        let (out, prompt) =
            run_cli(&trusted, &token_path, &["crons", "enable", "settle-pending-melts"], "")
                .await
                .unwrap();
        assert_eq!(prompt, "");
        assert_eq!(out, "cron settle-pending-melts: enabled\n");
        assert_eq!(
            *cron_switches.lock().unwrap(),
            [("settle-pending-melts".to_owned(), false), ("settle-pending-melts".to_owned(), true),]
        );

        let revive_args = ["messages", "revive", "42"];
        for bad in ["no\n", "YES\n", "y\n"] {
            let aborted = run_cli(&trusted, &token_path, &revive_args, bad).await.unwrap_err();
            assert_eq!(aborted, "message revival aborted", "{bad:?}");
        }
        assert!(revived_ids.lock().unwrap().is_empty());
        let (out, prompt) = run_cli(&trusted, &token_path, &revive_args, "yes\n").await.unwrap();
        assert!(prompt.contains("42"), "{prompt}");
        assert!(prompt.contains("payment attempt"), "{prompt}");
        assert!(prompt.contains("Type yes to confirm"), "{prompt}");
        assert_eq!(out, "message 42 revived\n");
        assert_eq!(*revived_ids.lock().unwrap(), [42]);

        let dismiss_args = ["messages", "dismiss", "42", "--reason", "OPS-42"];
        for bad in ["no\n", "YES\n", "y\n"] {
            let aborted = run_cli(&trusted, &token_path, &dismiss_args, bad).await.unwrap_err();
            assert_eq!(aborted, "message dismissal aborted", "{bad:?}");
        }
        assert!(dismissed.lock().unwrap().is_empty());
        let (out, prompt) = run_cli(&trusted, &token_path, &dismiss_args, "yes\n").await.unwrap();
        assert!(prompt.contains("42"), "{prompt}");
        assert!(prompt.contains("permanently deletes"), "{prompt}");
        assert!(prompt.contains("Type yes to confirm"), "{prompt}");
        assert_eq!(out, "message 42 dismissed\n");
        assert_eq!(*dismissed.lock().unwrap(), [(42, "OPS-42".to_owned())]);

        shutdown.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn tls_handshake_times_out_when_the_peer_stays_silent() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let dir = test_directory("tls-timeout");
        let path = dir.join("ca.pem");
        std::fs::write(&path, TEST_CA_PEM).unwrap();
        let endpoint = resolve_cli_endpoint(parse_request(&[
            "whoami",
            "--endpoint",
            &url,
            "--ca-cert",
            path.to_str().unwrap(),
        ]));
        let builder = crate::admin_cli::build_endpoint(&endpoint).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let client = tokio::spawn(async move { builder.connect().await });
        let peer = tokio::time::timeout(crate::admin_cli::CONNECT_TIMEOUT, async {
            let (peer, _) = listener.accept().await.unwrap();
            peer.readable().await.unwrap();
            peer
        })
        .await
        .unwrap();
        assert!(!client.is_finished());
        tokio::time::pause();
        let result = tokio::time::timeout(crate::admin_cli::REQUEST_TIMEOUT, client).await;
        assert!(result.unwrap().unwrap().is_err());
        drop(peer);
    }

    #[tokio::test]
    async fn authenticated_actions_fail_session_preflight_before_dialing_while_sign_in_connects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let dir = test_directory("session-preflight");
        let ca_path = dir.join("ca.pem");
        std::fs::write(&ca_path, TEST_CA_PEM).unwrap();
        let endpoint = resolve_cli_endpoint(parse_request(&[
            "whoami",
            "--endpoint",
            &url,
            "--ca-cert",
            ca_path.to_str().unwrap(),
        ]));
        let missing = dir.join("missing.token");
        let empty = dir.join("empty.token");
        std::fs::write(&empty, "\n").unwrap();
        let invalid_metadata = dir.join("invalid-metadata.token");
        std::fs::write(&invalid_metadata, "tok-\x07\n").unwrap();

        let authenticated_commands: &[&[&str]] = &[
            &["sign-out"],
            &["change-password"],
            &["whoami"],
            &["list"],
            &["totp", "enrol"],
            &["totp", "confirm"],
            &["totp", "remove"],
            &["permissions", "list", "01955555-5555-7555-8555-555555555555"],
            &[
                "permissions",
                "grant",
                "01955555-5555-7555-8555-555555555555",
                "/serialmint.admin.v1.AdminService/ListKeysets",
            ],
            &[
                "permissions",
                "revoke",
                "01955555-5555-7555-8555-555555555555",
                "/serialmint.admin.v1.AdminService/ListKeysets",
            ],
            &["crons", "list"],
            &["crons", "enable", "settle-pending-melts"],
            &["keysets", "list"],
            &["keysets", "rotate", "--input-fee", "0"],
            &["logs", "list"],
            &["melts", "list-pending"],
            &[
                "melts",
                "reconcile",
                "--id",
                "1",
                "--pay-message-id",
                "2",
                "--payment-hash",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "--fail",
                "expired",
                "--reason",
                "OPS-1",
            ],
            &["messages", "list-dead"],
            &["messages", "revive", "1"],
            &["messages", "dismiss", "1", "--reason", "OPS-1"],
            &["solvency"],
            &["controls", "get"],
            &["controls", "set", "--mint-disabled", "true"],
        ];

        for args in authenticated_commands {
            let error = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                run_cli(&endpoint, &missing, args, ""),
            )
            .await
            .expect("session preflight must fail immediately without waiting for CONNECT_TIMEOUT")
            .unwrap_err();
            assert!(error.contains("serialmint admin sign-in <email>"), "{args:?}: {error}");
        }

        let empty_err = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            run_cli(&endpoint, &empty, &["solvency"], ""),
        )
        .await
        .expect("empty session file must fail immediately")
        .unwrap_err();
        assert!(empty_err.contains("is empty"), "{empty_err}");

        let invalid_metadata_err = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            run_cli(&endpoint, &invalid_metadata, &["solvency"], ""),
        )
        .await
        .expect("invalid metadata session token must fail immediately")
        .unwrap_err();
        assert!(
            invalid_metadata_err.contains("stored session token is not valid ASCII metadata"),
            "{invalid_metadata_err}",
        );

        let no_dial =
            tokio::time::timeout(std::time::Duration::from_millis(50), listener.accept()).await;
        assert!(no_dial.is_err(), "authenticated preflight failures must not dial");

        let accept_task = tokio::spawn(async move {
            let (peer, _) =
                tokio::time::timeout(std::time::Duration::from_secs(1), listener.accept())
                    .await
                    .expect("sign-in must bypass session preflight and dial the endpoint")
                    .unwrap();
            drop(peer);
        });
        let sign_in_err =
            run_cli(&endpoint, &missing, &["sign-in", "admin@example.com"], "").await.unwrap_err();
        accept_task.await.unwrap();
        assert!(sign_in_err.contains("connect"), "{sign_in_err}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    async fn run_cli_with_exit_code(
        endpoint: &crate::admin_cli::AdminEndpoint,
        session_file: &std::path::Path,
        args: &[&str],
        stdin_text: &str,
    ) -> Result<(String, String, std::process::ExitCode), String> {
        run_cli_on(endpoint, session_file, args, stdin_text, true).await
    }

    async fn run_cli_on(
        endpoint: &crate::admin_cli::AdminEndpoint,
        session_file: &std::path::Path,
        args: &[&str],
        stdin_text: &str,
        interactive: bool,
    ) -> Result<(String, String, std::process::ExitCode), String> {
        let parsed = match crate::admin_cli::parse(&words(args))? {
            crate::admin_cli::Parsed::Request(request) => request,
            crate::admin_cli::Parsed::Help(topic) => {
                return Err(format!("unexpected help topic: {topic:?}"));
            },
            crate::admin_cli::Parsed::PermissionsMethods => {
                return Err("unexpected offline permissions methods command".to_owned());
            },
        };
        let mut input = std::io::Cursor::new(stdin_text.as_bytes());
        let mut out = Vec::new();
        let mut prompt = Vec::new();
        let mut io = crate::admin_cli::Io {
            interactive,
            input: crate::admin_cli::Input::Buffered(&mut input),
            out: &mut out,
            prompt: &mut prompt,
        };
        let exit_code =
            crate::admin_cli::run_with_io(endpoint, session_file, parsed.operation, &mut io)
                .await?;
        Ok((String::from_utf8(out).unwrap(), String::from_utf8(prompt).unwrap(), exit_code))
    }

    async fn run_cli(
        endpoint: &crate::admin_cli::AdminEndpoint,
        session_file: &std::path::Path,
        args: &[&str],
        stdin_text: &str,
    ) -> Result<(String, String), String> {
        let (out, prompt, _) =
            run_cli_with_exit_code(endpoint, session_file, args, stdin_text).await?;
        Ok((out, prompt))
    }

    async fn add_admin_page(pool: &database::Pool) {
        use seal::Seal as _;

        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let hash = hasher.slot().unwrap().hash(&password::Password::generate().unwrap()).unwrap();
        let host = database::queries::admin_users::Host::try_from("test".to_owned()).unwrap();
        let page = pool.write(async move |connection| {
            for index in 1..=database::queries::admin_users::PAGE_ROWS.get() {
                let email = format!("admin{index}@example.com");
                let tag =
                    database::queries::admin_users::EmailBlindIndex::generate(&indexes, &email);
                let sealed = cipher.seal(email.as_str()).unwrap();
                let made =
                    database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host)
                        .await?;
                if index == 1 {
                    database::queries::admin_users::deactivate(connection, made.id).await?;
                }
            }
            Ok(())
        });
        database::within(database::Budget::of(1), page).await.unwrap();
    }

    #[tokio::test]
    async fn end_to_end_solo_bootstrap_cli_workflow_and_secret_safety() {
        let served = crate::testing::Served::start().await.unwrap();
        let endpoint: crate::admin_cli::AdminEndpoint = served.admin_url.parse().unwrap();
        let (database, close_pool) = database_runtime::Database::build(
            served.test_database.database_url(),
            crate::databases::COMMAND,
        );
        let pool = database.pool();
        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let host =
            database::queries::admin_users::Host::try_from("serialmint-e2e-0".to_owned()).unwrap();
        let email = features::admins::Email::try_from("solo@example.com".to_owned()).unwrap();

        let features::admins::PrepareSoloOutcome::Prepared(prepared) = database::within(
            database::Budget::of(1),
            features::admins::prepare_solo(&pool, &hasher, &cipher, &indexes, &email),
        )
        .await
        .unwrap() else {
            panic!("expected Prepared");
        };
        let initial_password = prepared.password().expose().to_owned();
        let features::admins::CreateSoloOutcome::Created(created) = database::within(
            database::Budget::of(1),
            features::admins::create_solo(&pool, prepared, &host),
        )
        .await
        .unwrap() else {
            panic!("expected Created");
        };
        let expected_public_id = (*created.public_id).to_string();
        add_admin_page(&pool).await;
        close_pool.close();

        let session_path =
            std::env::temp_dir().join(format!("serialmint-cli-e2e-{}.token", *created.public_id));
        let _ = std::fs::remove_file(&session_path);

        let (out, _) = run_cli(
            &endpoint,
            &session_path,
            &["sign-in", "solo@example.com"],
            &format!("{initial_password}\n\n"),
        )
        .await
        .unwrap();
        assert!(out.contains("signed in"), "{out}");
        assert!(out.contains("password_must_change: true"), "{out}");
        assert!(!out.contains(&initial_password), "{out}");
        let (early_whoami, _) = run_cli(&endpoint, &session_path, &["whoami"], "").await.unwrap();
        assert!(
            early_whoami.contains(&format!("public_id: {expected_public_id}")),
            "{early_whoami}"
        );
        assert!(early_whoami.contains("password_must_change: true"), "{early_whoami}");
        let saved_token = std::fs::read_to_string(&session_path).unwrap().trim().to_owned();
        assert_ne!(saved_token, "");
        assert!(!out.contains(&saved_token), "{out}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&session_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let new_password = "correct horse battery staple 42!";
        let mismatch = run_cli(
            &endpoint,
            &session_path,
            &["change-password"],
            &format!("{initial_password}\n{new_password}\ndifferent\n"),
        )
        .await
        .unwrap_err();
        assert!(mismatch.contains("did not match"), "{mismatch}");

        let (out, _) = run_cli(
            &endpoint,
            &session_path,
            &["change-password"],
            &format!("{initial_password}\n{new_password}\n{new_password}\n\n"),
        )
        .await
        .unwrap();
        assert!(out.contains("password changed"), "{out}");
        assert!(!out.contains(&initial_password), "{out}");
        assert!(!out.contains(new_password), "{out}");

        let (out, _) = run_cli(&endpoint, &session_path, &["whoami"], "").await.unwrap();
        assert!(out.contains(&expected_public_id), "{out}");

        let (out, _) =
            run_cli(&endpoint, &session_path, &["permissions", "list", &expected_public_id], "")
                .await
                .unwrap();
        assert!(out.contains("ListKeysets"), "{out}");
        assert!(out.contains("ListAdminLogs"), "{out}");
        assert!(out.contains(" at_creation"), "{out}");

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x42; 32]);
        let hash = preimage.payment_hash().to_hex();
        let settle = [
            "melts",
            "reconcile",
            "--id",
            "7",
            "--pay-message-id",
            "17",
            "--payment-hash",
            &hash,
            "--reason",
            "verified on LND",
            "--settle",
            "--fee-paid",
            "0",
        ];
        let wrong = "ab".repeat(32);
        let mismatch = run_cli(&endpoint, &session_path, &settle, &format!("yes\n{wrong}\n"))
            .await
            .unwrap_err();
        assert!(mismatch.contains("does not match --payment-hash"), "{mismatch}");
        assert!(!mismatch.contains(&wrong));
        let missing = run_cli(
            &endpoint,
            &session_path,
            &settle,
            &format!("yes\n{}\n{new_password}\n\n", preimage.to_hex()),
        )
        .await
        .unwrap_err();
        assert!(missing.contains(handlers::grpc::admin::NO_MELT_QUOTE), "{missing}");
        assert!(!missing.contains(&preimage.to_hex()));
        let fail = [&settle[..10], &["--fail", "dead:0"]].concat();
        let missing = run_cli(&endpoint, &session_path, &fail, &format!("yes\n{new_password}\n\n"))
            .await
            .unwrap_err();
        assert!(missing.contains(handlers::grpc::admin::NO_MELT_QUOTE), "{missing}");
        let (out, _) = run_cli(&endpoint, &session_path, &["totp", "enrol"], "").await.unwrap();
        let uri = out.trim().strip_prefix("otpauth_uri: ").unwrap().to_owned();
        let totp_secret = totp::testing::secret_of_uri(&uri);
        let now_step =
            totp::Step::at(i64::try_from(serialmint::clock::unix_seconds()).unwrap()).unwrap();
        let confirm_code = totp::testing::code_text(&totp_secret, now_step);

        let (out, _) = run_cli(
            &endpoint,
            &session_path,
            &["totp", "confirm"],
            &format!("{new_password}\n{confirm_code}\n"),
        )
        .await
        .unwrap();
        assert!(out.contains("totp confirmed"), "{out}");
        assert!(!out.contains(new_password), "{out}");
        assert!(!out.contains(&confirm_code), "{out}");
        let mut codes = out.lines().skip(1).filter_map(|line| line.strip_prefix("  "));
        let recovery_code = codes.next().unwrap().to_owned();
        let retry_code = codes.next().unwrap().to_owned();

        let (out, _) = run_cli(&endpoint, &session_path, &["crons", "list"], "").await.unwrap();
        assert!(out.contains("enabled (default)"), "{out}");
        assert!(out.contains("last_run=none"), "{out}");
        assert!(!out.contains("disabled (default)"), "{out}");
        let first_cron_key =
            out.lines().next().unwrap().split_whitespace().next().unwrap().to_owned();
        let (out, _) = run_cli(&endpoint, &session_path, &["crons", "enable", &first_cron_key], "")
            .await
            .unwrap();
        assert!(out.contains("enabled"), "{out}");
        let (out, _) = run_cli(&endpoint, &session_path, &["crons", "list"], "").await.unwrap();
        assert!(out.lines().next().unwrap().contains("enabled (default)"), "{out}");
        let aborted =
            run_cli(&endpoint, &session_path, &["crons", "disable", &first_cron_key], "no\n")
                .await
                .unwrap_err();
        assert_eq!(aborted, "cron disable aborted");
        let (out, prompt) =
            run_cli(&endpoint, &session_path, &["crons", "disable", &first_cron_key], "yes\n")
                .await
                .unwrap();
        assert!(prompt.contains(&first_cron_key), "{prompt}");
        assert!(out.contains("disabled"), "{out}");
        let (out, _) = run_cli(&endpoint, &session_path, &["crons", "list"], "").await.unwrap();
        assert!(out.contains("disabled at="), "{out}");
        let (out, _) = run_cli(&endpoint, &session_path, &["crons", "enable", &first_cron_key], "")
            .await
            .unwrap();
        assert!(out.contains("enabled"), "{out}");
        let (out, _) = run_cli(&endpoint, &session_path, &["crons", "list"], "").await.unwrap();
        assert!(out.contains("enabled at="), "{out}");

        let (out, _) = run_cli(&endpoint, &session_path, &["keysets", "list"], "").await.unwrap();
        assert!(out.contains("unit=sat"), "{out}");
        assert!(out.contains("state=active"), "{out}");
        let initial_keyset_id =
            out.lines().next().unwrap().split_whitespace().next().unwrap().to_owned();

        let missing_fee =
            run_cli(&endpoint, &session_path, &["keysets", "rotate"], "no\n").await.unwrap_err();
        assert!(missing_fee.contains("--input-fee"), "{missing_fee}");
        assert!(missing_fee.contains("0..=100000"), "{missing_fee}");

        let aborted =
            run_cli(&endpoint, &session_path, &["keysets", "rotate", "--input-fee", "0"], "no\n")
                .await
                .unwrap_err();
        assert!(aborted.contains("aborted"), "{aborted}");

        let next_step = totp::Step::new(now_step.get() + 1);
        let rotate_code = totp::testing::code_text(&totp_secret, next_step);
        let (out, prompt) = run_cli(
            &endpoint,
            &session_path,
            &["keysets", "rotate", "--input-fee", "50"],
            &format!("yes\n{new_password}\n{rotate_code}\n"),
        )
        .await
        .unwrap();
        assert!(
            prompt.starts_with(&format!(
                "Requested changes at {endpoint}\n  active_keyset_id: {initial_keyset_id}\n  \
                 active_derivation_index: 0\n  active_input_fee_ppk: 0\n  \
                 new_input_fee_ppk: 50\n\
                 Rotate the active sat keyset? Type yes to confirm: "
            )),
            "{prompt}",
        );
        assert!(out.contains("rotated to "), "{out}");
        assert!(out.contains("index=1 fee_ppk=50"), "{out}");
        assert!(!out.contains(new_password), "{out}");
        assert!(!out.contains(&rotate_code), "{out}");

        let active_id = out.split_whitespace().nth(2).unwrap();
        let rotate =
            ["keysets", "rotate", "--input-fee", "0", "--expected-active-keyset-id", active_id];
        let (out, prompt) = run_cli(
            &endpoint,
            &session_path,
            &rotate,
            &format!("yes\n{new_password}\n{recovery_code}\n"),
        )
        .await
        .unwrap();
        let summary = format!("  active_keyset_id: {active_id}\n  new_input_fee_ppk: 0\n");
        assert!(prompt.contains(&summary), "{prompt}");
        assert!(out.contains("rotated to "), "{out}");
        assert!(out.contains("index=2 fee_ppk=0"), "{out}");
        assert!(!out.contains(new_password), "{out}");
        assert!(!out.contains(&recovery_code), "{out}");

        let stale = run_cli(
            &endpoint,
            &session_path,
            &rotate,
            &format!("yes\n{new_password}\n{retry_code}\n"),
        )
        .await
        .unwrap_err();
        assert_eq!(
            stale,
            "--expected-active-keyset-id: the active keyset has already changed; run \
             `serialmint admin keysets list`"
        );

        let (out, _) = run_cli(&endpoint, &session_path, &["keysets", "list"], "").await.unwrap();
        assert!(out.contains("index=2 fee_ppk=0 state=active"), "{out}");
        assert!(out.contains("index=1 fee_ppk=50 state=inactive"), "{out}");
        assert!(out.contains("deactivated_at="), "{out}");
        let rotated_keyset_id = out
            .lines()
            .find(|line| line.contains("state=active"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        assert_ne!(rotated_keyset_id, initial_keyset_id);
        let parsed = parse_request(&["keysets", "rotate", "--input-fee", "0"]);
        let mut abort_stdin = std::io::Cursor::new(b"no\n".as_slice());
        let mut abort_out = Vec::new();
        let mut abort_prompt = Vec::new();
        let mut abort_io = crate::admin_cli::Io {
            interactive: true,
            input: crate::admin_cli::Input::Buffered(&mut abort_stdin),
            out: &mut abort_out,
            prompt: &mut abort_prompt,
        };
        assert!(
            crate::admin_cli::run_with_io(
                &endpoint,
                &session_path,
                parsed.operation,
                &mut abort_io
            )
            .await
            .is_err()
        );
        let abort_prompt = String::from_utf8(abort_prompt).unwrap();
        assert!(abort_prompt.contains(&rotated_keyset_id), "{abort_prompt}");

        let zero_page =
            run_cli(&endpoint, &session_path, &["logs", "list", "--page-size", "0"], "")
                .await
                .unwrap_err();
        assert!(zero_page.contains("--page-size"), "{zero_page}");
        let over_page =
            run_cli(&endpoint, &session_path, &["logs", "list", "--page-size", "101"], "")
                .await
                .unwrap_err();
        assert!(over_page.contains("--page-size"), "{over_page}");
        let zero_after = run_cli(&endpoint, &session_path, &["logs", "list", "--after", "0"], "")
            .await
            .unwrap_err();
        assert!(zero_after.contains("after"), "{zero_after}");
        let neg_after = run_cli(&endpoint, &session_path, &["logs", "list", "--after", "-1"], "")
            .await
            .unwrap_err();
        assert!(neg_after.contains("after"), "{neg_after}");

        let raw_channel = tonic::transport::Endpoint::from(endpoint.uri()).connect().await.unwrap();
        let mut raw_client =
            crate::proto::admin::admin_service_client::AdminServiceClient::new(raw_channel);
        let raw_token = zeroize::Zeroizing::new(saved_token.clone());
        for (after, page_size, expected_field) in [
            (None, Some(0), "page_size"),
            (None, Some(101), "page_size"),
            (Some(0), None, "after"),
            (Some(-1), None, "after"),
        ] {
            let req = crate::admin_cli::authorized(
                crate::proto::admin::ListAdminLogsRequest {
                    after,
                    page_size,
                    before: None,
                    order: None,
                    methods: Vec::new(),
                    admin_public_id: None,
                    response_codes: Vec::new(),
                    from: None,
                    to: None,
                    mutations_only: None,
                    redact_personal_data: None,
                },
                &crate::admin_cli::bearer_metadata(&raw_token).unwrap(),
            );
            let err = raw_client.list_admin_logs(req).await.map(drop).unwrap_err();
            assert_eq!(err.code(), tonic::Code::InvalidArgument);
            assert!(err.message().contains(expected_field), "{}", err.message());
        }

        let (max_page, _) =
            run_cli(&endpoint, &session_path, &["logs", "list", "--page-size", "100"], "")
                .await
                .unwrap();
        assert!(max_page.contains("method=/serialmint.admin.v1.AdminService/"), "{max_page}");
        let (default_page, _) =
            run_cli(&endpoint, &session_path, &["logs", "list"], "").await.unwrap();
        assert!(
            default_page.contains("method=/serialmint.admin.v1.AdminService/"),
            "{default_page}"
        );
        assert!(default_page.contains("code=OK"), "{default_page}");

        let (out, _) = run_cli(&endpoint, &session_path, &["logs", "list", "--page-size", "3"], "")
            .await
            .unwrap();
        assert!(out.contains("method=/serialmint.admin.v1.AdminService/"), "{out}");
        let next_before =
            out.lines().find_map(|line| line.strip_prefix("next_before: ")).unwrap().to_owned();
        assert!(!out.contains(new_password), "{out}");
        assert!(!out.contains(&saved_token), "{out}");

        let (page_two, _) = run_cli(
            &endpoint,
            &session_path,
            &["logs", "list", "--before", &next_before, "--page-size", "10"],
            "",
        )
        .await
        .unwrap();
        assert!(page_two.contains("method=/serialmint.admin.v1.AdminService/"), "{page_two}");

        let (asc_page, _) = run_cli(
            &endpoint,
            &session_path,
            &["logs", "list", "--order", "asc", "--page-size", "3"],
            "",
        )
        .await
        .unwrap();
        let next_after =
            asc_page.lines().find_map(|line| line.strip_prefix("next_after: ")).unwrap().to_owned();
        let (asc_two, _) = run_cli(
            &endpoint,
            &session_path,
            &["logs", "list", "--after", &next_after, "--page-size", "10"],
            "",
        )
        .await
        .unwrap();
        assert!(asc_two.contains("method=/serialmint.admin.v1.AdminService/"), "{asc_two}");

        let invalid_requests = [
            (
                crate::proto::admin::ListAdminLogsRequest {
                    page_size: Some(0),
                    ..Default::default()
                },
                "page_size",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    after: Some(1),
                    before: Some(2),
                    ..Default::default()
                },
                "before",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    after: Some(1),
                    order: Some(crate::proto::admin::AdminLogOrder {
                        direction: Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
                    }),
                    ..Default::default()
                },
                "after",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest { before: Some(2), ..Default::default() },
                "before",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    before: Some(2),
                    order: Some(crate::proto::admin::AdminLogOrder {
                        direction: Some(crate::proto::admin::admin_log_order::Direction::Asc(())),
                    }),
                    ..Default::default()
                },
                "before",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    before: Some(0),
                    order: Some(crate::proto::admin::AdminLogOrder {
                        direction: Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
                    }),
                    ..Default::default()
                },
                "before",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    methods: vec!["/other.Service/Bad".to_owned()],
                    ..Default::default()
                },
                "methods",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    admin_public_id: Some("not-a-uuid".to_owned()),
                    ..Default::default()
                },
                "admin_public_id",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    response_codes: vec![99],
                    ..Default::default()
                },
                "response_codes",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    from: Some(prost_types::Timestamp { seconds: 200, nanos: 0 }),
                    to: Some(prost_types::Timestamp { seconds: 100, nanos: 0 }),
                    ..Default::default()
                },
                "from",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    from: Some(prost_types::Timestamp { seconds: 100, nanos: 2 }),
                    to: Some(prost_types::Timestamp { seconds: 100, nanos: 1 }),
                    ..Default::default()
                },
                "from",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    to: Some(prost_types::Timestamp { seconds: -62_135_596_801, nanos: 0 }),
                    ..Default::default()
                },
                "to",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    from: Some(prost_types::Timestamp { seconds: 100, nanos: -1 }),
                    ..Default::default()
                },
                "from",
            ),
            (
                crate::proto::admin::ListAdminLogsRequest {
                    to: Some(prost_types::Timestamp { seconds: 100, nanos: 1_000_000_000 }),
                    ..Default::default()
                },
                "to",
            ),
        ];
        for (request, expected) in invalid_requests {
            let req = crate::admin_cli::authorized(
                request,
                &crate::admin_cli::bearer_metadata(&raw_token).unwrap(),
            );
            let err = raw_client.list_admin_logs(req).await.map(drop).unwrap_err();
            assert_eq!(err.code(), tonic::Code::InvalidArgument);
            assert!(err.message().contains(expected), "{}", err.message());
        }

        let equal_bounds_req = crate::admin_cli::authorized(
            crate::proto::admin::ListAdminLogsRequest {
                from: Some(prost_types::Timestamp { seconds: -62_135_596_800, nanos: 0 }),
                to: Some(prost_types::Timestamp { seconds: -62_135_596_800, nanos: 0 }),
                ..Default::default()
            },
            &crate::admin_cli::bearer_metadata(&raw_token).unwrap(),
        );
        assert!(raw_client.list_admin_logs(equal_bounds_req).await.is_ok());

        let (filtered_rotate, _) = run_cli(
            &endpoint,
            &session_path,
            &["logs", "list", "--mutations-only", "--method", "RotateKeyset", "--code", "OK"],
            "",
        )
        .await
        .unwrap();
        assert!(filtered_rotate.contains("RotateKeyset"), "{filtered_rotate}");
        assert!(filtered_rotate.contains("code=OK"), "{filtered_rotate}");
        assert!(filtered_rotate.contains("unit=sat fee_ppk=50"), "{filtered_rotate}");
        assert!(!filtered_rotate.contains(new_password), "{filtered_rotate}");

        let (no_denied_rotate, _) = run_cli(
            &endpoint,
            &session_path,
            &["logs", "list", "--method", "RotateKeyset", "--code", "PERMISSION_DENIED"],
            "",
        )
        .await
        .unwrap();
        assert!(!no_denied_rotate.contains("RotateKeyset"), "{no_denied_rotate}");

        let (unknown_admin_out, _) = run_cli(
            &endpoint,
            &session_path,
            &["logs", "list", "--admin", "01900000-0000-7000-8000-000000000099"],
            "",
        )
        .await
        .unwrap();
        assert_eq!(unknown_admin_out, "logs: none\n");

        let (out, _) =
            run_cli(&endpoint, &session_path, &["melts", "list-pending"], "").await.unwrap();
        assert_eq!(out, "pending_melts: none\n");
        let aborted_reconcile = run_cli(
            &endpoint,
            &session_path,
            &[
                "melts",
                "reconcile",
                "--id",
                "7",
                "--pay-message-id",
                "17",
                "--payment-hash",
                &"aa".repeat(32),
                "--reason",
                "verified on LND",
                "--fail",
                "finished",
            ],
            "no\n",
        )
        .await
        .unwrap_err();
        assert!(aborted_reconcile.contains("aborted"), "{aborted_reconcile}");
        let (out, _) =
            run_cli(&endpoint, &session_path, &["messages", "list-dead"], "").await.unwrap();
        assert_eq!(out, "dead_messages: none\n");
        let unknown = ["messages", "list-dead", "--address", "no-such-queue"];
        let unknown = run_cli(&endpoint, &session_path, &unknown, "").await.unwrap_err();
        assert_eq!(
            unknown,
            "--address: not a handled outbox address; this server handles: mint-invoice-requested, \
             melt-pay-requested"
        );
        let aborted = run_cli(&endpoint, &session_path, &["messages", "revive", "999999"], "no\n")
            .await
            .unwrap_err();
        assert_eq!(aborted, "message revival aborted");
        assert!(
            run_cli(&endpoint, &session_path, &["messages", "revive", "999999"], "yes\n")
                .await
                .is_err()
        );

        let (out, _) = run_cli(&endpoint, &session_path, &["solvency"], "").await.unwrap();
        assert!(out.contains("total_outstanding_satoshis: 0"), "{out}");
        assert!(out.contains("channel_balance_satoshis: "), "{out}");
        assert!(out.contains(&rotated_keyset_id), "{out}");

        let (out, _) = run_cli(&endpoint, &session_path, &["list"], "").await.unwrap();
        assert!(out.contains(&expected_public_id), "{out}");
        assert!(out.contains("email=solo@example.com"), "{out}");
        assert!(out.contains("email=admin1@example.com"), "{out}");
        assert!(out.contains("deactivated at="), "{out}");
        let page_size = database::queries::admin_users::PAGE_ROWS.get();
        assert_eq!(out.lines().count(), usize::from(page_size) + 1);
        let cursor = out.lines().last().unwrap().strip_prefix("next_after: ").unwrap();
        let (last, _) =
            run_cli(&endpoint, &session_path, &["list", "--after", cursor], "").await.unwrap();
        assert_eq!(last.lines().count(), 1);
        let last_email = format!("email=admin{page_size}@example.com");
        assert!(last.contains(&last_email));
        assert!(!out.contains(&last_email));
        let (active_out, _) =
            run_cli(&endpoint, &session_path, &["list", "--active-only"], "").await.unwrap();
        assert!(active_out.contains("email=solo@example.com"), "{active_out}");
        assert_eq!(active_out.lines().count(), usize::from(page_size));
        assert!(active_out.contains(&last_email));
        assert!(!active_out.contains("deactivated"));
        assert!(!active_out.contains("next_after:"));
        let bad_after =
            run_cli(&endpoint, &session_path, &["list", "--after", "0"], "").await.unwrap_err();
        assert!(bad_after.contains("after"), "{bad_after}");

        let (out, _) = run_cli(&endpoint, &session_path, &["sign-out"], "").await.unwrap();
        assert!(out.contains("signed out"), "{out}");
        assert!(!session_path.exists());

        let after_sign_out = run_cli(&endpoint, &session_path, &["whoami"], "").await;
        assert!(after_sign_out.is_err());
        assert!(run_cli(&endpoint, &session_path, &["keysets", "list"], "").await.is_err());
        assert!(run_cli(&endpoint, &session_path, &["logs", "list"], "").await.is_err());
    }

    #[test]
    fn format_latest_run_renders_none_running_finished_and_truncated_error() {
        let mut cron = crate::proto::admin::Cron::default();
        assert_eq!(crate::admin_cli::format_latest_run(&cron), "last_run=unknown");
        cron.default_enabled = Some(false);
        assert_eq!(crate::admin_cli::format_latest_run(&cron), "last_run=none");
        let started = prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 };
        let deadline = prost_types::Timestamp { seconds: 1_700_000_060, nanos: 0 };
        let finished = prost_types::Timestamp { seconds: 1_700_000_005, nanos: 0 };
        let running = crate::proto::admin::CronRun {
            slot: Some(started),
            started_at: Some(started),
            deadline: Some(deadline),
            finished_at: None,
            outcome: crate::proto::admin::CronRunOutcome::Running.into(),
            error: None,
        };
        cron.latest_run = Some(running.clone());
        assert_eq!(
            crate::admin_cli::format_latest_run(&cron),
            "last_run=running started_at=2023-11-14T22:13:20Z deadline=2023-11-14T22:14:20Z"
        );
        let long_error = format!("first line\n{}", "x".repeat(130));
        let failed = crate::proto::admin::CronRun {
            slot: Some(started),
            started_at: Some(started),
            deadline: Some(deadline),
            finished_at: Some(finished),
            outcome: crate::proto::admin::CronRunOutcome::Failure.into(),
            error: Some(long_error),
        };
        cron.latest_run = Some(failed);
        let rendered = crate::admin_cli::format_latest_run(&cron);
        assert!(
            rendered.starts_with(
                "last_run=failure started_at=2023-11-14T22:13:20Z \
                 finished_at=2023-11-14T22:13:25Z error=first line "
            ),
            "{rendered}"
        );
        assert!(rendered.ends_with("..."), "{rendered}");
        assert!(!rendered.contains('\n'), "{rendered}");

        for (outcome, label) in [
            (crate::proto::admin::CronRunOutcome::Success, "success"),
            (crate::proto::admin::CronRunOutcome::Interrupted, "interrupted"),
            (crate::proto::admin::CronRunOutcome::Abandoned, "abandoned"),
        ] {
            cron.latest_run = Some(crate::proto::admin::CronRun {
                outcome: outcome.into(),
                finished_at: Some(finished),
                ..running.clone()
            });
            assert_eq!(
                crate::admin_cli::format_latest_run(&cron),
                format!(
                    "last_run={label} started_at=2023-11-14T22:13:20Z \
                     finished_at=2023-11-14T22:13:25Z"
                )
            );
        }

        let failure = crate::proto::admin::CronRunOutcome::Failure.into();
        let ended = crate::proto::admin::CronRun { finished_at: Some(finished), ..running.clone() };
        for invalid in [
            crate::proto::admin::CronRun { outcome: 99, ..running.clone() },
            crate::proto::admin::CronRun { slot: None, ..running.clone() },
            crate::proto::admin::CronRun { error: Some("bad".to_owned()), ..running },
            crate::proto::admin::CronRun { outcome: failure, ..ended.clone() },
            crate::proto::admin::CronRun {
                outcome: failure,
                error: Some(String::new()),
                ..ended.clone()
            },
            ended,
        ] {
            cron.latest_run = Some(invalid);
            assert_eq!(crate::admin_cli::format_latest_run(&cron), "last_run=unknown");
        }
    }

    #[test]
    fn cron_error_preview_is_bounded_and_safe_for_a_terminal() {
        let text = "a\r\nb\tc\x1b[2J\u{9b}\u{2028}\u{202e}\u{2066}\u{2069}d";
        assert_eq!(crate::admin_cli::cron_error_preview(text), "a  b c [2J     d");
        let exact = "é".repeat(120);
        assert_eq!(crate::admin_cli::cron_error_preview(&exact), exact);
        assert_eq!(
            crate::admin_cli::cron_error_preview(&format!("{exact}x")),
            format!("{exact}...")
        );
    }

    #[test]
    fn solvency_does_not_invent_a_verdict_for_a_legacy_or_incomplete_report() {
        let mut out = Vec::new();
        let mut response = crate::proto::admin::GetSolvencyResponse::default();
        assert!(crate::admin_cli::write_solvency(&mut out, &response, false).is_err());
        assert_eq!(out, Vec::<u8>::new());
        response.total_outstanding_satoshis = 16;
        response.channel_balance =
            Some(crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(20));
        let exit = crate::admin_cli::write_solvency(&mut out, &response, false).unwrap();
        assert_eq!(exit, std::process::ExitCode::FAILURE);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("status: unknown"), "{text}");
        assert!(text.contains("channel_balance_satoshis: 20"), "{text}");
        assert!(text.contains("total_outstanding_satoshis: 16"), "{text}");
        assert!(!text.contains("deficit="), "{text}");

        response.total_liabilities_satoshis = Some(16);
        let mut partial = Vec::new();
        let partial_exit =
            crate::admin_cli::write_solvency(&mut partial, &response, false).unwrap();
        assert_eq!(partial_exit, std::process::ExitCode::FAILURE);
        let text = String::from_utf8(partial).unwrap();
        assert!(text.contains("status: unknown"), "{text}");
        assert!(text.contains("channel_balance_satoshis: 20"), "{text}");
        assert!(text.contains("reserves: unavailable"), "{text}");

        let rejected = |report: &crate::proto::admin::GetSolvencyResponse| {
            let mut out = Vec::new();
            let error = crate::admin_cli::write_solvency(&mut out, report, false).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
            assert_eq!(out, Vec::<u8>::new());
        };
        response.total_liabilities_satoshis = Some(15);
        rejected(&response);
        response.total_liabilities_satoshis = Some(16);
        response.evaluation = Some(crate::proto::admin::SolvencyEvaluation::default());
        rejected(&response);
        let evaluation = crate::proto::admin::SolvencyEvaluation {
            total_reserves_satoshis: 20,
            ..Default::default()
        };
        response.evaluation = Some(evaluation);
        rejected(&response);
        response.evaluation = Some(crate::proto::admin::SolvencyEvaluation {
            solvent: true,
            deficit_satoshis: 1,
            ..evaluation
        });
        rejected(&response);
        response.evaluation = Some(crate::proto::admin::SolvencyEvaluation {
            solvent: true,
            limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                channel_limbo_satoshis: 0,
                uncovered_deficit_satoshis: 1,
            }),
            ..evaluation
        });
        rejected(&response);
        response.channel_balance =
            Some(crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(()));
        rejected(&response);
        response.evaluation = None;
        let limit = database::queries::keysets::KEYSET_COUNT_MAX_USIZE;
        response.keysets = vec![crate::proto::admin::KeysetSolvency::default(); limit];
        response.ledger_anomalies =
            vec![crate::proto::admin::KeysetLedgerAnomaly::default(); limit];
        let limit_exit =
            crate::admin_cli::write_solvency(&mut std::io::sink(), &response, false).unwrap();
        assert_eq!(limit_exit, std::process::ExitCode::FAILURE);
        response.keysets.push(crate::proto::admin::KeysetSolvency::default());
        rejected(&response);
        response.keysets.truncate(limit);
        response.ledger_anomalies.push(crate::proto::admin::KeysetLedgerAnomaly::default());
        rejected(&response);
    }

    #[test]
    fn parses_and_formats_solvency_subcommand() {
        let parsed = parse_request(&["solvency"]);
        assert_eq!(
            authenticated(parsed.operation),
            crate::admin_cli::Action::Solvency { json: false }
        );
        assert!(crate::admin_cli::parse(&words(&["solvency", "extra"])).is_err());

        let response = crate::proto::admin::GetSolvencyResponse {
            keysets: vec![crate::proto::admin::KeysetSolvency {
                keyset_id: "01abcd".to_owned(),
                unit: "sat".to_owned(),
                issued_satoshis: 300,
                spent_satoshis: 100,
                outstanding_satoshis: 200,
            }],
            ledger_anomalies: vec![crate::proto::admin::KeysetLedgerAnomaly {
                keyset_id: "01ef01".to_owned(),
                unit: "sat".to_owned(),
                issued_satoshis: 10,
                spent_satoshis: 15,
                excess_spent_satoshis: 5,
            }],
            total_outstanding_satoshis: 200,
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(100),
            ),
            paid_unminted_satoshis: 50,
            pending_melt_amount_satoshis: 40,
            pending_melt_fee_reserve_satoshis: 10,
            total_liabilities_satoshis: Some(250),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                channel_pending_open_satoshis: Some(20),
                channel_unsettled_satoshis: Some(5),
                onchain_confirmed_satoshis: 80,
                onchain_unconfirmed_satoshis: 15,
                total_reserves_satoshis: 180,
                solvent: false,
                deficit_satoshis: 70,
                limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                    channel_limbo_satoshis: 0,
                    uncovered_deficit_satoshis: 70,
                }),
            }),
            liabilities_max_satoshis: None,
            paying_account: Some(
                crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnset(()),
            ),
        };
        let mut out = Vec::new();
        let insolvent_exit = crate::admin_cli::write_solvency(&mut out, &response, false).unwrap();
        assert_eq!(insolvent_exit, std::process::ExitCode::FAILURE);
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains(
                "status: insolvent (reserves=180 sat, liabilities=250 sat, deficit=70 sat)"
            ),
            "{text}"
        );
        assert!(text.contains("paid_unminted_quotes: 50 sat"), "{text}");
        assert!(text.contains("pending_melt_amount: 40 sat"), "{text}");
        assert!(text.contains("pending_melt_fee_reserve: 10 sat"), "{text}");
        assert!(text.contains("channel_local: 100 sat"), "{text}");
        assert!(text.contains("channel_pending_open: 20 sat"), "{text}");
        assert!(text.contains("channel_unsettled: 5 sat"), "{text}");
        assert!(text.contains("channel_limbo: 0 sat"), "{text}");
        assert!(text.contains("onchain_confirmed: 80 sat"), "{text}");
        assert!(text.contains("onchain_unconfirmed: 15 sat"), "{text}");
        assert!(text.contains("01abcd unit=sat issued=300 spent=100 outstanding=200"), "{text}");
        assert!(text.contains("01ef01 unit=sat issued=10 spent=15 excess_spent=5"), "{text}");

        let limbo_covered_response = crate::proto::admin::GetSolvencyResponse {
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(100),
            ),
            total_outstanding_satoshis: 200,
            total_liabilities_satoshis: Some(200),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                onchain_confirmed_satoshis: 50,
                total_reserves_satoshis: 150,
                solvent: true,
                deficit_satoshis: 50,
                limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                    channel_limbo_satoshis: 60,
                    uncovered_deficit_satoshis: 0,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut limbo_out = Vec::new();
        let limbo_exit =
            crate::admin_cli::write_solvency(&mut limbo_out, &limbo_covered_response, false)
                .unwrap();
        assert_eq!(limbo_exit, std::process::ExitCode::SUCCESS);
        let limbo_text = String::from_utf8(limbo_out).unwrap();
        assert!(
            limbo_text.contains(
                "status: solvent (limbo-covered; reserves=150 sat, limbo=60 sat, \
                 liabilities=200 sat, deficit=50 sat, uncovered_deficit=0 sat)"
            ),
            "{limbo_text}"
        );
        assert!(limbo_text.contains("channel_limbo: 60 sat"), "{limbo_text}");

        let mut limbo_json_out = Vec::new();
        let limbo_json_exit =
            crate::admin_cli::write_solvency(&mut limbo_json_out, &limbo_covered_response, true)
                .unwrap();
        assert_eq!(limbo_json_exit, std::process::ExitCode::SUCCESS);
        let limbo_json: serde_json::Value = serde_json::from_slice(&limbo_json_out).unwrap();
        assert_eq!(limbo_json["ok"], true);
        assert_eq!(limbo_json["status"], "solvent");
        assert_eq!(limbo_json["deficit_satoshis"], 50);
        assert_eq!(limbo_json["uncovered_deficit_satoshis"], 0);
        assert_eq!(limbo_json["limbo_covered"], true);
        assert_eq!(limbo_json["reserves"]["excluded"]["channel_limbo_satoshis"], 60);

        let partial_limbo_response = crate::proto::admin::GetSolvencyResponse {
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(100),
            ),
            total_outstanding_satoshis: 200,
            total_liabilities_satoshis: Some(200),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                onchain_confirmed_satoshis: 50,
                total_reserves_satoshis: 150,
                solvent: false,
                deficit_satoshis: 50,
                limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                    channel_limbo_satoshis: 20,
                    uncovered_deficit_satoshis: 30,
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut partial_out = Vec::new();
        let partial_exit =
            crate::admin_cli::write_solvency(&mut partial_out, &partial_limbo_response, false)
                .unwrap();
        assert_eq!(partial_exit, std::process::ExitCode::FAILURE);
        let partial_text = String::from_utf8(partial_out).unwrap();
        assert!(
            partial_text.contains(
                "status: insolvent (reserves=150 sat, limbo=20 sat, \
                 liabilities=200 sat, deficit=50 sat, uncovered_deficit=30 sat)"
            ),
            "{partial_text}"
        );
        assert!(partial_text.contains("channel_limbo: 20 sat"), "{partial_text}");

        let mut partial_json_out = Vec::new();
        let partial_json_exit =
            crate::admin_cli::write_solvency(&mut partial_json_out, &partial_limbo_response, true)
                .unwrap();
        assert_eq!(partial_json_exit, std::process::ExitCode::FAILURE);
        let partial_json: serde_json::Value = serde_json::from_slice(&partial_json_out).unwrap();
        assert_eq!(partial_json["ok"], false);
        assert_eq!(partial_json["status"], "insolvent");
        assert_eq!(partial_json["deficit_satoshis"], 50);
        assert_eq!(partial_json["uncovered_deficit_satoshis"], 30);
        assert_eq!(partial_json["limbo_covered"], false);
        assert_eq!(partial_json["reserves"]["excluded"]["channel_limbo_satoshis"], 20);

        let anomalous_limbo_response = crate::proto::admin::GetSolvencyResponse {
            ledger_anomalies: vec![crate::proto::admin::KeysetLedgerAnomaly {
                keyset_id: "01ef01".to_owned(),
                unit: "sat".to_owned(),
                issued_satoshis: 10,
                spent_satoshis: 15,
                excess_spent_satoshis: 5,
            }],
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                solvent: false,
                ..limbo_covered_response.evaluation.unwrap()
            }),
            ..limbo_covered_response.clone()
        };
        let mut anomalous_out = Vec::new();
        let anomalous_exit =
            crate::admin_cli::write_solvency(&mut anomalous_out, &anomalous_limbo_response, false)
                .unwrap();
        assert_eq!(anomalous_exit, std::process::ExitCode::FAILURE);
        let anomalous_text = String::from_utf8(anomalous_out).unwrap();
        assert!(
            anomalous_text.contains(
                "status: insolvent (reserves=150 sat, limbo=60 sat, \
                 liabilities=200 sat, deficit=50 sat, uncovered_deficit=0 sat)"
            ),
            "{anomalous_text}"
        );
        assert!(!anomalous_text.contains("limbo-covered"), "{anomalous_text}");

        let mut anomalous_json_out = Vec::new();
        let anomalous_json_exit = crate::admin_cli::write_solvency(
            &mut anomalous_json_out,
            &anomalous_limbo_response,
            true,
        )
        .unwrap();
        assert_eq!(anomalous_json_exit, std::process::ExitCode::FAILURE);
        let anomalous_json: serde_json::Value =
            serde_json::from_slice(&anomalous_json_out).unwrap();
        assert_eq!(anomalous_json["ok"], false);
        assert_eq!(anomalous_json["status"], "insolvent");
        assert_eq!(anomalous_json["deficit_satoshis"], 50);
        assert_eq!(anomalous_json["uncovered_deficit_satoshis"], 0);
        assert_eq!(anomalous_json["limbo_covered"], false);

        let legacy_insolvent = crate::proto::admin::GetSolvencyResponse {
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(100),
            ),
            total_outstanding_satoshis: 200,
            total_liabilities_satoshis: Some(200),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                onchain_confirmed_satoshis: 50,
                total_reserves_satoshis: 150,
                solvent: false,
                deficit_satoshis: 50,
                limbo: None,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut legacy_out = Vec::new();
        let legacy_exit =
            crate::admin_cli::write_solvency(&mut legacy_out, &legacy_insolvent, false).unwrap();
        assert_eq!(legacy_exit, std::process::ExitCode::FAILURE);
        let legacy_text = String::from_utf8(legacy_out).unwrap();
        assert!(
            legacy_text.contains(
                "status: insolvent (reserves=150 sat, liabilities=200 sat, deficit=50 sat)"
            ),
            "{legacy_text}"
        );
        assert!(legacy_text.contains("channel_limbo: unavailable"), "{legacy_text}");

        let mut legacy_json_out = Vec::new();
        let legacy_json_exit =
            crate::admin_cli::write_solvency(&mut legacy_json_out, &legacy_insolvent, true)
                .unwrap();
        assert_eq!(legacy_json_exit, std::process::ExitCode::FAILURE);
        let legacy_json: serde_json::Value = serde_json::from_slice(&legacy_json_out).unwrap();
        assert_eq!(legacy_json["ok"], false);
        assert_eq!(legacy_json["status"], "insolvent");
        assert_eq!(legacy_json["deficit_satoshis"], 50);
        assert!(legacy_json["uncovered_deficit_satoshis"].is_null());
        assert!(legacy_json["limbo_covered"].is_null());
        assert!(legacy_json["reserves"]["excluded"]["channel_limbo_satoshis"].is_null());

        let empty_response = crate::proto::admin::GetSolvencyResponse {
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(0),
            ),
            total_liabilities_satoshis: Some(0),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                solvent: true,
                ..Default::default()
            }),
            ..crate::proto::admin::GetSolvencyResponse::default()
        };
        let mut empty_out = Vec::new();
        let empty_exit =
            crate::admin_cli::write_solvency(&mut empty_out, &empty_response, false).unwrap();
        assert_eq!(empty_exit, std::process::ExitCode::SUCCESS);
        let empty_text = String::from_utf8(empty_out).unwrap();
        assert!(
            empty_text
                .contains("status: solvent (reserves=0 sat, liabilities=0 sat, deficit=0 sat)"),
            "{empty_text}"
        );
        assert!(empty_text.contains("channel_limbo: unavailable"), "{empty_text}");
        assert!(empty_text.contains("keysets: none"), "{empty_text}");
        assert!(empty_text.contains("ledger_anomalies: none"), "{empty_text}");
    }

    #[tokio::test]
    async fn solvency_rpc_and_cli_enforce_permissions_audit_logs_and_match_cron() {
        let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
        let served =
            crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
                .await
                .unwrap();
        let endpoint: crate::admin_cli::AdminEndpoint = served.admin_url.parse().unwrap();
        let pool = served.database_pool();
        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
        let host =
            database::queries::admin_users::Host::try_from("serialmint-solv-0".to_owned()).unwrap();

        let solo_email =
            features::admins::Email::try_from("solo-solv@example.com".to_owned()).unwrap();
        let features::admins::PrepareSoloOutcome::Prepared(prepared_solo) = database::within(
            database::Budget::of(1),
            features::admins::prepare_solo(&pool, &hasher, &cipher, &indexes, &solo_email),
        )
        .await
        .unwrap() else {
            panic!("expected Prepared");
        };
        let solo_initial_pw = prepared_solo.password().expose().to_owned();
        let features::admins::CreateSoloOutcome::Created(created_solo) = database::within(
            database::Budget::of(1),
            features::admins::create_solo(&pool, prepared_solo, &host),
        )
        .await
        .unwrap() else {
            panic!("expected Created");
        };

        let unpriv_email =
            features::admins::Email::try_from("unpriv-solv@example.com".to_owned()).unwrap();
        let features::admins::PrepareOutcome::Prepared(prepared_unpriv) = database::within(
            database::Budget::of(1),
            features::admins::prepare(&pool, &hasher, &cipher, &indexes, &unpriv_email),
        )
        .await
        .unwrap() else {
            panic!("expected Prepared");
        };
        let unpriv_initial_pw = prepared_unpriv.password().expose().to_owned();
        let features::admins::CreateOutcome::Created(created_unpriv) = database::within(
            database::Budget::of(1),
            features::admins::create(&pool, prepared_unpriv, &host),
        )
        .await
        .unwrap() else {
            panic!("expected Created");
        };

        let solo_session = std::env::temp_dir()
            .join(format!("serialmint-solv-solo-{}.token", *created_solo.public_id));
        let unpriv_session = std::env::temp_dir()
            .join(format!("serialmint-solv-unpriv-{}.token", *created_unpriv.public_id));

        run_cli(
            &endpoint,
            &solo_session,
            &["sign-in", "solo-solv@example.com"],
            &format!("{solo_initial_pw}\n\n"),
        )
        .await
        .unwrap();
        let solo_pw = "solvency-solo-passphrase-123";
        run_cli(
            &endpoint,
            &solo_session,
            &["change-password"],
            &format!("{solo_initial_pw}\n{solo_pw}\n{solo_pw}\n\n"),
        )
        .await
        .unwrap();

        run_cli(
            &endpoint,
            &unpriv_session,
            &["sign-in", "unpriv-solv@example.com"],
            &format!("{unpriv_initial_pw}\n\n"),
        )
        .await
        .unwrap();
        let unpriv_pw = "solvency-unpriv-passphrase-123";
        run_cli(
            &endpoint,
            &unpriv_session,
            &["change-password"],
            &format!("{unpriv_initial_pw}\n{unpriv_pw}\n{unpriv_pw}\n\n"),
        )
        .await
        .unwrap();

        let mut raw_client =
            crate::proto::admin::admin_service_client::AdminServiceClient::connect(
                served.admin_url.clone(),
            )
            .await
            .unwrap();

        let unauth_err = raw_client
            .get_solvency(crate::proto::admin::GetSolvencyRequest {})
            .await
            .map(drop)
            .unwrap_err();
        assert_eq!(unauth_err.code(), tonic::Code::Unauthenticated);

        let unpriv_token = crate::admin_cli::read_session_token(&unpriv_session).unwrap();
        let unpriv_req = crate::admin_cli::authorized(
            crate::proto::admin::GetSolvencyRequest {},
            &crate::admin_cli::bearer_metadata(&unpriv_token).unwrap(),
        );
        let forbidden_err = raw_client.get_solvency(unpriv_req).await.map(drop).unwrap_err();
        assert_eq!(forbidden_err.code(), tonic::Code::PermissionDenied);

        let pg_client = served.look().await.unwrap();
        let inserted = pg_client
            .execute(
                "INSERT INTO keyset_balance_deltas (keyset_id, issued_satoshis, spent_satoshis)
                 SELECT id, 64, 0 FROM keysets",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(inserted, 1);
        pg_client
            .execute(
                "INSERT INTO mint_quotes (
                    quote_sha256, unit, amount, created_at, expires_at, updated_at,
                    request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
                ) VALUES (
                    decode(repeat('aa', 32), 'hex'), 'sat', 120, now(), now() + interval '1 hour',
                    now(), 'lnbcrt120n1p000000q', decode(repeat('bb', 32), 'hex'),
                    120, 20, now(), NULL
                )",
                &[],
            )
            .await
            .unwrap();
        pg_client
            .execute(
                "INSERT INTO melt_quotes (
                    quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                    created_at, expires_at, pending_at, pay_message_id, paid_at, fee_paid,
                    preimage, state_version
                ) VALUES (
                    decode(repeat('cc', 32), 'hex'), 'sat', 50, 7, 'lnbcrt50n1p000000q',
                    decode(repeat('dd', 32), 'hex'), now(), now() + interval '1 hour',
                    now(), 1, NULL, NULL, NULL, 1
                )",
                &[],
            )
            .await
            .unwrap();
        drop(pg_client);

        let balances = features::solvency::LndBalances {
            channel_local_satoshis: 120,
            channel_pending_open_satoshis: Some(30),
            channel_unsettled_satoshis: Some(10),
            channel_limbo_satoshis: 0,
            onchain_confirmed_satoshis: 50,
            onchain_unconfirmed_satoshis: 10,
        };
        lightning.set_reserve_balances(balances);

        let solo_token = crate::admin_cli::read_session_token(&solo_session).unwrap();
        let req = crate::admin_cli::authorized(
            crate::proto::admin::GetSolvencyRequest {},
            &crate::admin_cli::bearer_metadata(&solo_token).unwrap(),
        );
        let rpc_response = raw_client.get_solvency(req).await.unwrap().into_inner();
        let cron_checked = served.check_solvency().await.unwrap();

        assert_eq!(rpc_response.total_outstanding_satoshis, 64);
        assert_eq!(rpc_response.paid_unminted_satoshis, 100);
        assert_eq!(rpc_response.pending_melt_amount_satoshis, 50);
        assert_eq!(rpc_response.pending_melt_fee_reserve_satoshis, 7);
        let evaluation = rpc_response.evaluation.unwrap();
        assert_eq!(rpc_response.total_liabilities_satoshis, Some(164));
        assert_eq!(evaluation.total_reserves_satoshis, 170);
        assert!(evaluation.solvent);
        assert_eq!(evaluation.deficit_satoshis, 0);
        let limbo = evaluation.limbo.unwrap();
        assert_eq!(limbo.channel_limbo_satoshis, 0);
        assert_eq!(limbo.uncovered_deficit_satoshis, 0);
        assert_eq!(
            rpc_response.total_liabilities_satoshis,
            Some(cron_checked.total_liabilities_satoshis)
        );
        assert_eq!(evaluation.total_reserves_satoshis, cron_checked.total_reserves_satoshis);
        assert_eq!(evaluation.solvent, cron_checked.solvent);

        let (cli_out, _, cli_exit) =
            run_cli_with_exit_code(&endpoint, &solo_session, &["solvency"], "").await.unwrap();
        assert_eq!(cli_exit, std::process::ExitCode::SUCCESS);
        assert!(
            cli_out
                .contains("status: solvent (reserves=170 sat, liabilities=164 sat, deficit=0 sat)"),
            "{cli_out}"
        );
        assert!(cli_out.contains("paid_unminted_quotes: 100 sat"), "{cli_out}");
        assert!(cli_out.contains("pending_melt_amount: 50 sat"), "{cli_out}");
        assert!(cli_out.contains("pending_melt_fee_reserve: 7 sat"), "{cli_out}");
        assert!(cli_out.contains("onchain_confirmed: 50 sat"), "{cli_out}");
        assert!(cli_out.contains("channel_limbo: 0 sat"), "{cli_out}");
        assert!(cli_out.contains("ledger_anomalies: none"), "{cli_out}");

        lightning.set_reserve_balances(features::solvency::LndBalances {
            channel_local_satoshis: 100,
            channel_limbo_satoshis: 70,
            onchain_confirmed_satoshis: 0,
            ..features::solvency::LndBalances::default()
        });
        let limbo_req = crate::admin_cli::authorized(
            crate::proto::admin::GetSolvencyRequest {},
            &crate::admin_cli::bearer_metadata(&solo_token).unwrap(),
        );
        let limbo_rpc = raw_client.get_solvency(limbo_req).await.unwrap().into_inner();
        let limbo_eval = limbo_rpc.evaluation.unwrap();
        assert!(limbo_eval.solvent);
        assert_eq!(limbo_eval.deficit_satoshis, 64);
        let limbo_coverage = limbo_eval.limbo.unwrap();
        assert_eq!(limbo_coverage.channel_limbo_satoshis, 70);
        assert_eq!(limbo_coverage.uncovered_deficit_satoshis, 0);

        lightning.set_reserve_balances(features::solvency::LndBalances {
            channel_local_satoshis: 50,
            onchain_confirmed_satoshis: 0,
            ..features::solvency::LndBalances::default()
        });
        let ended = served.run_check_solvency_cron().await;
        assert!(matches!(ended, database::queries::cron_runs::Ended::Failure(_)));

        let (crons_out, _) =
            run_cli(&endpoint, &solo_session, &["crons", "list"], "").await.unwrap();
        let solvency_line =
            crons_out.lines().find(|line| line.starts_with("check-solvency ")).unwrap();
        assert!(solvency_line.contains("last_run=failure"), "{solvency_line}");
        assert!(
            solvency_line
                .contains("error=mint is insolvent: deficit_satoshis=114, ledger_anomalies=0"),
            "{solvency_line}"
        );

        lightning.set_failure("lnd down");
        let fail_req = crate::admin_cli::authorized(
            crate::proto::admin::GetSolvencyRequest {},
            &crate::admin_cli::bearer_metadata(&solo_token).unwrap(),
        );
        let degraded = raw_client.get_solvency(fail_req).await.unwrap().into_inner();
        assert!(matches!(
            degraded.channel_balance,
            Some(crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(())),
        ));
        assert!(degraded.evaluation.is_none());
        assert_eq!(degraded.total_liabilities_satoshis, Some(164));
        let (degraded_out, _, degraded_exit) =
            run_cli_with_exit_code(&endpoint, &solo_session, &["solvency"], "").await.unwrap();
        assert_eq!(degraded_exit, std::process::ExitCode::FAILURE);
        assert!(degraded_out.contains("channel_balance: unavailable"), "{degraded_out}");
        assert!(degraded_out.contains("reserves: unavailable"), "{degraded_out}");

        let (logs_out, _) =
            run_cli(&endpoint, &solo_session, &["logs", "list", "--page-size", "20"], "")
                .await
                .unwrap();
        let method = "method=/serialmint.admin.v1.AdminService/GetSolvency";
        assert_eq!(logs_out.matches(&format!("{method} code=OK")).count(), 5, "{logs_out}");
        assert!(logs_out.contains(&format!("{method} code=PERMISSION_DENIED")), "{logs_out}");
        assert!(logs_out.contains(&format!("{method} code=UNAUTHENTICATED")), "{logs_out}");

        std::fs::remove_file(&solo_session).unwrap();
        std::fs::remove_file(&unpriv_session).unwrap();
    }

    #[test]
    fn log_flags_report_missing_values_and_reject_duplicates_before_reading_again() {
        for (flag, value, expected) in [
            ("--after", "1", "a positive log id"),
            ("--before", "1", "a positive log id"),
            ("--order", "asc", "asc or desc"),
            ("--page-size", "1", "a number between 1 and 100"),
            ("--admin", "01955555-5555-7555-8555-555555555555", "an admin public id"),
            ("--since", "0", "a UTC timestamp or unix seconds"),
            ("--until", "0", "a UTC timestamp or unix seconds"),
        ] {
            let missing = words(&["logs", "list", flag]);
            assert_eq!(
                crate::admin_cli::parse(&missing).unwrap_err(),
                refusal("logs list", &format!("{flag} requires {expected}"), "logs list")
            );
            let duplicate = words(&["logs", "list", flag, value, flag]);
            assert_eq!(
                crate::admin_cli::parse(&duplicate).unwrap_err(),
                refusal("logs list", &format!("{flag} specified more than once"), "logs list")
            );
        }
    }

    #[test]
    fn parses_logs_list_filters_order_and_rejects_contradictions() {
        let default_req = parse_request(&["logs", "list"]);
        assert_eq!(
            authenticated(default_req.operation),
            crate::admin_cli::Action::LogsList(Box::new(crate::admin_cli::LogsList {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: None,
                methods: Vec::new(),
                admin: None,
                codes: Vec::new(),
                since: None,
                until: None,
                mutations_only: false,
                json: false,
            }))
        );

        let uid = "01955555-5555-7555-8555-555555555555";
        let full = parse_request(&[
            "logs",
            "list",
            "--before",
            "99",
            "--order",
            "desc",
            "--page-size",
            "20",
            "--method",
            "SetCronEnabled",
            "--method",
            "/cashu_mint.admin.v1.AdminService/RotateKeyset",
            "--admin",
            uid,
            "--code",
            "PERMISSION_DENIED",
            "--code",
            "0",
            "--since",
            "2026-01-01T00:00:00Z",
            "--until",
            "2026-01-02T00:00:00Z",
            "--mutations-only",
        ]);
        assert_eq!(
            authenticated(full.operation),
            crate::admin_cli::Action::LogsList(Box::new(crate::admin_cli::LogsList {
                order: database::queries::admin_logs::Order::Desc {
                    before: Some(database::types::AdminLogId::from_positive(99).unwrap()),
                },
                page_size: Some(database::queries::admin_logs::PageSize::new(20).unwrap()),
                methods: vec![
                    database::queries::admin_logs::MethodName::parse("SetCronEnabled").unwrap(),
                    database::queries::admin_logs::MethodName::parse("RotateKeyset").unwrap(),
                ],
                admin: Some(
                    database::types::Uuidv7::try_from(uuid::Uuid::try_parse(uid).unwrap()).unwrap()
                ),
                codes: vec![
                    database::queries::admin_logs::Code::PermissionDenied,
                    database::queries::admin_logs::Code::Ok,
                ],
                since: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                until: Some(prost_types::Timestamp { seconds: 1_767_312_000, nanos: 0 }),
                mutations_only: true,
                json: false,
            }))
        );

        let equal_window = parse_request(&[
            "logs",
            "list",
            "--since",
            "2026-01-01T00:00:00Z",
            "--until",
            "2026-01-01T00:00:00Z",
        ]);
        assert_eq!(
            authenticated(equal_window.operation),
            crate::admin_cli::Action::LogsList(Box::new(crate::admin_cli::LogsList {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: None,
                methods: Vec::new(),
                admin: None,
                codes: Vec::new(),
                since: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                until: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                mutations_only: false,
                json: false,
            }))
        );

        for bad in [
            &["logs", "list", "--after", "1", "--before", "2"][..],
            &["logs", "list", "--after", "1", "--order", "desc"][..],
            &["logs", "list", "--before", "2", "--order", "asc"][..],
            &["logs", "list", "--before", "0"][..],
            &["logs", "list", "--order", "sideways"][..],
            &["logs", "list", "--method", "bad_method"][..],
            &["logs", "list", "--admin", "not-a-uuid"][..],
            &["logs", "list", "--code", "NO_SUCH_CODE"][..],
            &["logs", "list", "--code", "17"][..],
            &["logs", "list", "--since", "200", "--until", "100"][..],
            &["logs", "list", "--mutations-only", "--mutations-only"][..],
        ] {
            assert!(crate::admin_cli::parse(&words(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn log_time_filters_accept_displayed_timestamps_without_losing_precision() {
        for nanos in [0, 1, 1000, 123_456_000, 999_999_999] {
            let at = prost_types::Timestamp { seconds: -1, nanos };
            let displayed = crate::admin_cli::format_timestamp(Some(&at));
            assert_eq!(crate::admin_cli::parse_log_timestamp("--since", &displayed), Ok(at));
        }
        let earliest = prost_types::Timestamp { seconds: -62_135_596_800, nanos: 0 };
        assert_eq!(
            crate::admin_cli::parse_log_timestamp("--until", "0001-01-01T00:00:00Z"),
            Ok(earliest),
        );
        for value in [
            "-62135596801",
            "2026-01-01T00:00:00.Z",
            "2026-01-01T00:00:00.1",
            "2026-01-01T00:00:00.1234567890Z",
            "2026-01-01T00:00:00.1aZ",
            "2026-01-01T00:00:00.+1Z",
        ] {
            assert!(crate::admin_cli::parse_log_timestamp("--until", value).is_err());
        }
    }

    #[test]
    fn decoded_sign_ins_and_password_changes_name_the_factor_given_and_never_its_code() {
        use prost::Message as _;

        type SignIn = crate::proto::admin::sign_in_request::SecondFactor;
        type ChangePassword = crate::proto::admin::change_password_request::SecondFactor;

        let code = || "123456".to_owned();
        for (sign_in, change_password, summary) in [
            (SignIn::TotpCode(code()), ChangePassword::TotpCode(code()), "second_factor=totp"),
            (
                SignIn::RecoveryCode(code()),
                ChangePassword::RecoveryCode(code()),
                "second_factor=recovery",
            ),
            (SignIn::None(()), ChangePassword::None(()), "second_factor=none"),
        ] {
            let sign_in = crate::proto::admin::SignInRequest {
                second_factor: Some(sign_in),
                ..Default::default()
            };
            assert_eq!(
                crate::admin_cli::decode_request_body(
                    "/serialmint.admin.v1.AdminService/SignIn",
                    &sign_in.encode_to_vec(),
                ),
                summary,
            );
            let change_password = crate::proto::admin::ChangePasswordRequest {
                second_factor: Some(change_password),
                ..Default::default()
            };
            assert_eq!(
                crate::admin_cli::decode_request_body(
                    "/serialmint.admin.v1.AdminService/ChangePassword",
                    &change_password.encode_to_vec(),
                ),
                summary,
            );
        }
    }

    #[test]
    fn decoded_audit_values_cannot_add_fields_lines_or_terminal_commands() {
        use prost::Message as _;

        let sign_in = crate::proto::admin::SignInRequest {
            email: "ops\r\nid=1 \x1b[2J\u{202e}\\".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/SignIn",
                &sign_in.encode_to_vec(),
            ),
            r"email=ops\u{d}\u{a}id\u{3d}1\u{20}\u{1b}[2J\u{202e}\u{5c}",
        );
        let list = crate::proto::admin::ListAdminLogsRequest {
            methods: vec!["A,B".into(), "C".into()],
            admin_public_id: Some("\tcode=OK".into()),
            ..Default::default()
        };
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListAdminLogs",
                &list.encode_to_vec(),
            ),
            r"methods=A\u{2c}B,C filter_admin=\u{9}code\u{3d}OK",
        );
        let path = "/serialmint.admin.v1.AdminService/SignIn";
        let limit = crate::admin_cli::LOG_SUMMARY_BYTES_MAX - "email=".len();
        let mut sign_in =
            crate::proto::admin::SignInRequest { email: "a".repeat(limit), ..Default::default() };
        assert_eq!(
            crate::admin_cli::decode_request_body(path, &sign_in.encode_to_vec()),
            format!("email={}", sign_in.email),
        );
        sign_in.email.push('a');
        let bytes = sign_in.encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(path, &bytes),
            format!("body_bytes={}", bytes.len()),
        );
    }

    #[test]
    fn decode_only_nonempty_bodies_within_the_request_limit() {
        use prost::Message as _;

        let limit = features::admin_logs::BODY_BYTES_MAX;
        let mut sign_in = crate::proto::admin::SignInRequest {
            email: "a".into(),
            password: "x".repeat(limit - 7),
            ..Default::default()
        };
        let path = "/serialmint.admin.v1.AdminService/SignIn";
        assert_eq!(sign_in.encoded_len(), limit);
        assert_eq!(
            crate::admin_cli::decode_request_body(path, &sign_in.encode_to_vec()),
            "email=a",
        );
        sign_in.password.push('x');
        assert_eq!(
            crate::admin_cli::decode_request_body(path, &sign_in.encode_to_vec()),
            format!("body_bytes={}", limit + 1),
        );
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ReviveMessage",
                &[]
            ),
            "body_bytes=0",
        );
    }

    #[test]
    fn formats_grpc_codes_and_decodes_request_bodies_safely() {
        use prost::Message as _;

        assert_eq!(crate::admin_cli::format_grpc_code(None), "UNANSWERED");
        let all_codes = [
            (0, "OK"),
            (1, "CANCELLED"),
            (2, "UNKNOWN"),
            (3, "INVALID_ARGUMENT"),
            (4, "DEADLINE_EXCEEDED"),
            (5, "NOT_FOUND"),
            (6, "ALREADY_EXISTS"),
            (7, "PERMISSION_DENIED"),
            (8, "RESOURCE_EXHAUSTED"),
            (9, "FAILED_PRECONDITION"),
            (10, "ABORTED"),
            (11, "OUT_OF_RANGE"),
            (12, "UNIMPLEMENTED"),
            (13, "INTERNAL"),
            (14, "UNAVAILABLE"),
            (15, "DATA_LOSS"),
            (16, "UNAUTHENTICATED"),
        ];
        for (num, name) in all_codes {
            let code = database::queries::admin_logs::Code::try_from(num).unwrap();
            assert_eq!(crate::admin_cli::parse_grpc_code(name), Ok(code));
            assert_eq!(crate::admin_cli::parse_grpc_code(&name.to_ascii_lowercase()), Ok(code));
            assert_eq!(crate::admin_cli::parse_grpc_code(&num.to_string()), Ok(code));
            assert_eq!(crate::admin_cli::format_grpc_code(Some(i32::from(num))), name);
        }
        assert_eq!(crate::admin_cli::format_grpc_code(Some(99)), "UNKNOWN(99)");

        let cron_bytes = crate::proto::admin::SetCronEnabledRequest {
            key: "melt-reaper".to_owned(),
            switch: Some(crate::proto::admin::set_cron_enabled_request::Switch::Off(())),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/cashu_mint.admin.v1.AdminService/SetCronEnabled",
                &cron_bytes,
            ),
            "key=melt-reaper switch=off",
        );

        let grant_bytes = crate::proto::admin::GrantPermissionRequest {
            public_id: "01900000-0000-7000-8000-000000000001".to_owned(),
            method: "/serialmint.admin.v1.AdminService/ListKeysets".to_owned(),
            expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(())),
            proof: Some(crate::proto::admin::StepUpProof {
                by: Some(crate::proto::admin::step_up_proof::By::Password(
                    crate::proto::admin::PasswordProof {
                        password: "super-secret-password".to_owned(),
                        second_factor: Some(
                            crate::proto::admin::password_proof::SecondFactor::TotpCode(
                                "987654".to_owned(),
                            ),
                        ),
                    },
                )),
            }),
        }
        .encode_to_vec();
        let decoded_grant = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/GrantPermission",
            &grant_bytes,
        );
        assert!(decoded_grant.contains("public_id=01900000-0000-7000-8000-000000000001"));
        assert!(
            decoded_grant.contains("target_method=/serialmint.admin.v1.AdminService/ListKeysets")
        );
        assert!(decoded_grant.contains("expires_at=never"));
        assert!(!decoded_grant.contains("super-secret-password"));
        assert!(!decoded_grant.contains("987654"));

        let revoke_bytes = crate::proto::admin::RevokePermissionRequest {
            public_id: "01900000-0000-7000-8000-000000000001".to_owned(),
            method: "/serialmint.admin.v1.AdminService/ListKeysets".to_owned(),
            proof: None,
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/RevokePermission",
                &revoke_bytes,
            ),
            "public_id=01900000-0000-7000-8000-000000000001 \
             target_method=/serialmint.admin.v1.AdminService/ListKeysets",
        );

        let rotate_bytes = crate::proto::admin::RotateKeysetRequest {
            unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
            input_fee: Some(
                crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(25),
            ),
            expected_active_keyset_id: "01abcd".to_owned(),
            proof: None,
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/RotateKeyset",
                &rotate_bytes,
            ),
            "unit=sat fee_ppk=25 expected_active=01abcd",
        );

        let revive_bytes = crate::proto::admin::ReviveMessageRequest { id: 77 }.encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ReviveMessage",
                &revive_bytes,
            ),
            "message_id=77",
        );

        let dismiss_bytes = crate::proto::admin::DismissMessageRequest {
            id: 88,
            reason: "OPS-88 orphaned dead row".to_owned(),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/DismissMessage",
                &dismiss_bytes,
            ),
            "message_id=88 reason=OPS-88\\u{20}orphaned\\u{20}dead\\u{20}row",
        );

        let sign_in_bytes = crate::proto::admin::SignInRequest {
            email: "ops@example.com".to_owned(),
            password: "never-print-this-password".to_owned(),
            second_factor: Some(crate::proto::admin::sign_in_request::SecondFactor::TotpCode(
                "112233".to_owned(),
            )),
        }
        .encode_to_vec();
        let decoded_sign_in = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/SignIn",
            &sign_in_bytes,
        );
        assert_eq!(decoded_sign_in, "email=ops@example.com second_factor=totp");
        assert!(!decoded_sign_in.contains("never-print-this-password"));
        assert!(!decoded_sign_in.contains("112233"));

        let password_proof = crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(
                crate::proto::admin::PasswordProof {
                    password: "step-up-secret".to_owned(),
                    second_factor: None,
                },
            )),
        };
        let passkey_proof = crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Passkey(
                crate::proto::admin::PasskeyAssertion {
                    challenge: vec![1],
                    credential_id: vec![2],
                    authenticator_data: vec![3],
                    client_data_json: vec![4],
                    signature: vec![5],
                    user_handle: None,
                },
            )),
        };
        assert_eq!(crate::admin_cli::step_up_kind(None), None);
        assert_eq!(
            crate::admin_cli::step_up_kind(Some(&crate::proto::admin::StepUpProof { by: None })),
            None,
        );
        assert_eq!(crate::admin_cli::step_up_kind(Some(&password_proof)), Some("password"));
        assert_eq!(crate::admin_cli::step_up_kind(Some(&passkey_proof)), Some("passkey"));

        let change_pw_bytes = crate::proto::admin::ChangePasswordRequest {
            current_password: "old-secret".to_owned(),
            new_password: "new-secret".to_owned(),
            second_factor: Some(
                crate::proto::admin::change_password_request::SecondFactor::RecoveryCode(
                    "rec-123".to_owned(),
                ),
            ),
        }
        .encode_to_vec();
        let decoded_change_pw = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ChangePassword",
            &change_pw_bytes,
        );
        assert_eq!(decoded_change_pw, "second_factor=recovery");
        assert!(!decoded_change_pw.contains("old-secret"));
        assert!(!decoded_change_pw.contains("new-secret"));
        assert!(!decoded_change_pw.contains("rec-123"));

        let remove_totp_bytes =
            crate::proto::admin::RemoveTotpRequest { proof: Some(password_proof.clone()) }
                .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/RemoveTotp",
                &remove_totp_bytes,
            ),
            "proof=password",
        );

        let finish_add_passkey_bytes = crate::proto::admin::FinishAddPasskeyRequest {
            challenge: vec![1],
            name: "yubikey".to_owned(),
            attestation_object: vec![2],
            client_data_json: vec![3],
            proof: Some(password_proof),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/FinishAddPasskey",
                &finish_add_passkey_bytes,
            ),
            "name=yubikey proof=password",
        );

        let remove_passkey_bytes = crate::proto::admin::RemovePasskeyRequest {
            credential_id: vec![0xab, 0xcd],
            proof: Some(passkey_proof),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/RemovePasskey",
                &remove_passkey_bytes,
            ),
            "credential_id=abcd proof=passkey",
        );

        let finish_passkey_sign_in_bytes = crate::proto::admin::FinishPasskeySignInRequest {
            assertion: Some(crate::proto::admin::PasskeyAssertion {
                challenge: vec![1],
                credential_id: vec![0x01, 0xef],
                authenticator_data: vec![2],
                client_data_json: vec![3],
                signature: vec![4],
                user_handle: None,
            }),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/FinishPasskeySignIn",
                &finish_passkey_sign_in_bytes,
            ),
            "credential_id=01ef",
        );

        let empty_cred_sign_in_bytes = crate::proto::admin::FinishPasskeySignInRequest {
            assertion: Some(crate::proto::admin::PasskeyAssertion {
                challenge: vec![1],
                credential_id: Vec::new(),
                authenticator_data: Vec::new(),
                client_data_json: Vec::new(),
                signature: Vec::new(),
                user_handle: None,
            }),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/FinishPasskeySignIn",
                &empty_cred_sign_in_bytes,
            ),
            format!("body_bytes={}", empty_cred_sign_in_bytes.len()),
        );

        let list_perms_bytes = crate::proto::admin::ListPermissionsRequest {
            public_id: "01900000-0000-7000-8000-000000000001".to_owned(),
            after: Some(5),
            status: None,
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListPermissions",
                &list_perms_bytes,
            ),
            "public_id=01900000-0000-7000-8000-000000000001 after=5",
        );

        let list_live_perms_bytes = crate::proto::admin::ListPermissionsRequest {
            public_id: "01900000-0000-7000-8000-000000000001".to_owned(),
            after: None,
            status: Some(crate::proto::admin::PermissionStatus {
                kind: Some(crate::proto::admin::permission_status::Kind::Live(())),
            }),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListPermissions",
                &list_live_perms_bytes,
            ),
            "public_id=01900000-0000-7000-8000-000000000001 status=live",
        );

        let create_token_bytes = crate::proto::admin::CreateMcpTokenRequest {
            name: "a laptop".to_owned(),
            expires_at: Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 }),
            proof: None,
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/CreateMcpToken",
                &create_token_bytes,
            ),
            "name=a\\u{20}laptop expires_at=2027-01-15T08:00:00Z",
        );
        let uid = "01900000-0000-7000-8000-000000000001";
        let list_tokens_bytes =
            crate::proto::admin::ListMcpTokensRequest { after: Some(uid.to_owned()) }
                .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListMcpTokens",
                &list_tokens_bytes,
            ),
            format!("after={uid}"),
        );
        let revoke_token_bytes =
            crate::proto::admin::RevokeMcpTokenRequest { public_id: uid.to_owned() }
                .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/RevokeMcpToken",
                &revoke_token_bytes,
            ),
            format!("public_id={uid}"),
        );

        let list_melts_bytes = crate::proto::admin::ListPendingMeltsRequest {
            after: Some(crate::proto::admin::PendingMeltCursor { pending_at: None, id: 42 }),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListPendingMelts",
                &list_melts_bytes,
            ),
            "after_id=42",
        );

        let list_dead_bytes = crate::proto::admin::ListDeadMessagesRequest {
            address: Some("mint".to_owned()),
            after: Some(9),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListDeadMessages",
                &list_dead_bytes,
            ),
            "address=mint after=9",
        );

        let list_logs_full_bytes = crate::proto::admin::ListAdminLogsRequest {
            after: Some(1),
            before: Some(2),
            order: Some(crate::proto::admin::AdminLogOrder {
                direction: Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
            }),
            page_size: Some(10),
            methods: vec!["WhoAmI".to_owned()],
            admin_public_id: Some("01900000-0000-7000-8000-000000000001".to_owned()),
            response_codes: vec![0, 7],
            from: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
            to: Some(prost_types::Timestamp { seconds: 1_767_312_000, nanos: 0 }),
            mutations_only: Some(true),
            redact_personal_data: Some(true),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListAdminLogs",
                &list_logs_full_bytes,
            ),
            "order=desc after=1 before=2 page_size=10 methods=WhoAmI \
             filter_admin=01900000-0000-7000-8000-000000000001 codes=OK,PERMISSION_DENIED \
             from=2026-01-01T00:00:00Z to=2026-01-02T00:00:00Z mutations_only=true \
             redact_personal_data=true",
        );

        let list_logs_minimal_bytes = crate::proto::admin::ListAdminLogsRequest {
            page_size: Some(5),
            order: Some(crate::proto::admin::AdminLogOrder { direction: None }),
            mutations_only: None,
            ..Default::default()
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListAdminLogs",
                &list_logs_minimal_bytes,
            ),
            "page_size=5",
        );

        assert_eq!(
            crate::admin_cli::decode_request_body("/serialmint.admin.v1.AdminService/WhoAmI", &[]),
            "body_bytes=0",
        );
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/UnknownRpc",
                b"abc",
            ),
            "body_bytes=3",
        );
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/SetCronEnabled",
                &[0xff, 0xff, 0xff],
            ),
            "body_bytes=3",
        );
    }

    #[test]
    fn parses_json_flag_for_read_subcommands_and_rejects_duplicates_and_account_mutations() {
        let uid = "01955555-5555-7555-8555-555555555555";
        let uid_v7 =
            database::types::Uuidv7::try_from(uuid::Uuid::try_parse(uid).unwrap()).unwrap();

        assert_eq!(
            parse_authenticated(&["whoami", "--json"]),
            crate::admin_cli::Action::WhoAmI { json: true }
        );
        assert_eq!(
            parse_authenticated(&["list", "--json", "--active-only", "--after", "5"]),
            crate::admin_cli::Action::AdminsList {
                after: Some(database::types::AdminUserId::from_positive(5).unwrap()),
                active_only: true,
                json: true,
            }
        );
        assert_eq!(
            parse_authenticated(&["permissions", "list", uid, "--json", "--after", "9"]),
            crate::admin_cli::Action::PermissionsList {
                public_id: uid_v7,
                after: Some(9),
                status: None,
                json: true,
            }
        );
        assert_eq!(
            parse_authenticated(&["crons", "list", "--json"]),
            crate::admin_cli::Action::CronsList { json: true }
        );
        assert_eq!(
            parse_authenticated(&["keysets", "list", "--json"]),
            crate::admin_cli::Action::KeysetsList { json: true }
        );
        assert_eq!(
            parse_authenticated(&["logs", "list", "--json", "--page-size", "10"]),
            crate::admin_cli::Action::LogsList(Box::new(crate::admin_cli::LogsList {
                order: database::queries::admin_logs::Order::Desc { before: None },
                page_size: Some(database::queries::admin_logs::PageSize::new(10).unwrap()),
                methods: Vec::new(),
                admin: None,
                codes: Vec::new(),
                since: None,
                until: None,
                mutations_only: false,
                json: true,
            }))
        );
        assert_eq!(
            parse_authenticated(&["melts", "list-pending", "--json", "--after", "10:5:3"]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor { seconds: 10, nanos: 5, id: 3 }),
                json: true,
            }
        );
        assert_eq!(
            parse_authenticated(&[
                "messages",
                "list-dead",
                "--json",
                "--address",
                "melt",
                "--after",
                "7"
            ]),
            crate::admin_cli::Action::MessagesListDead {
                address: Some("melt".to_owned()),
                after: Some(7),
                json: true,
            }
        );
        assert_eq!(
            parse_authenticated(&["solvency", "--json"]),
            crate::admin_cli::Action::Solvency { json: true }
        );

        for duplicate in [
            &["whoami", "--json", "--json"][..],
            &["list", "--json", "--json"],
            &["permissions", "list", uid, "--json", "--json"],
            &["crons", "list", "--json", "--json"],
            &["keysets", "list", "--json", "--json"],
            &["logs", "list", "--json", "--json"],
            &["melts", "list-pending", "--json", "--json"],
            &["messages", "list-dead", "--json", "--json"],
            &["solvency", "--json", "--json"],
            &["mcp-tokens", "list", "--json", "--json"],
        ] {
            let error = crate::admin_cli::parse(&words(duplicate)).unwrap_err();
            assert!(
                error.contains(": --json specified more than once\n"),
                "{duplicate:?}: {error}"
            );
        }

        for mutation in [
            &["sign-in", "a@b.c", "--json"][..],
            &["sign-out", "--json"],
            &["change-password", "--json"],
            &["totp", "enrol", "--json"],
            &["totp", "confirm", "--json"],
            &["totp", "remove", "--json"],
        ] {
            assert!(crate::admin_cli::parse(&words(mutation)).is_err(), "{mutation:?}");
        }
    }

    fn remote_mutations() -> Vec<(Vec<&'static str>, bool)> {
        let uid = "01955555-5555-7555-8555-555555555555";
        let digest = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
        let reconcile =
            ["melts", "reconcile", "--id", "7", "--pay-message-id", "8", "--payment-hash", digest];
        let fail = ["--fail", "finished", "--reason", "why"];
        vec![
            (vec!["permissions", "grant", uid, "ListKeysets"], false),
            (vec!["permissions", "revoke", uid, "ListKeysets"], false),
            (vec!["mcp-tokens", "create", "laptop", "--expires-at", "1800000000"], false),
            (vec!["mcp-tokens", "revoke", uid], true),
            (vec!["crons", "enable", "a-cron"], false),
            (vec!["crons", "disable", "a-cron"], true),
            (vec!["keysets", "rotate", "--input-fee", "5"], true),
            ([&reconcile[..], &fail].concat(), true),
            (vec!["messages", "revive", "7"], true),
            (vec!["messages", "dismiss", "7", "--reason", "why"], true),
        ]
    }

    fn mutation_flags(action: &crate::admin_cli::Action) -> (bool, bool) {
        match action {
            crate::admin_cli::Action::PermissionsGrant { json, .. }
            | crate::admin_cli::Action::PermissionsRevoke { json, .. }
            | crate::admin_cli::Action::McpTokensCreate { json, .. }
            | crate::admin_cli::Action::CronsSet {
                switch: crate::admin_cli::CronSwitch::Enable,
                json,
                ..
            } => (false, *json),
            crate::admin_cli::Action::CronsSet {
                switch: crate::admin_cli::CronSwitch::Disable { yes },
                json,
                ..
            }
            | crate::admin_cli::Action::KeysetsRotate { yes, json, .. }
            | crate::admin_cli::Action::MeltsReconcile { yes, json, .. }
            | crate::admin_cli::Action::MessagesRevive { yes, json, .. }
            | crate::admin_cli::Action::McpTokensRevoke { yes, json, .. }
            | crate::admin_cli::Action::MessagesDismiss { yes, json, .. } => (*yes, *json),
            other => panic!("not a mutation with flags: {other:?}"),
        }
    }

    #[test]
    fn remote_mutations_take_json_and_only_those_that_ask_take_yes() {
        for (args, asks) in remote_mutations() {
            let with = |flags: &[&str]| crate::admin_cli::parse(&words(&[&args, flags].concat()));
            let flags =
                |flags: &[&str]| mutation_flags(&parse_authenticated(&[&args, flags].concat()));
            assert_eq!(flags(&[]), (false, false), "{args:?}");
            assert_eq!(flags(&["--json"]), (false, true), "{args:?}");
            let repeated = with(&["--json", "--json"]).unwrap_err();
            assert!(
                repeated.contains(": --json specified more than once\n"),
                "{args:?}: {repeated}"
            );
            with(&["--bad"]).unwrap_err();
            if asks {
                assert_eq!(flags(&["--yes"]), (true, false), "{args:?}");
                assert_eq!(flags(&["--json", "--yes"]), (true, true), "{args:?}");
                let repeated = with(&["--yes", "--yes"]).unwrap_err();
                assert!(
                    repeated.contains(": --yes specified more than once\n"),
                    "{args:?}: {repeated}"
                );
            } else {
                with(&["--yes"]).unwrap_err();
            }
        }
        for reads in [
            &["crons", "list", "--yes"][..],
            &["keysets", "list", "--yes"],
            &["melts", "list-pending", "--yes"],
            &["messages", "list-dead", "--yes"],
            &["mcp-tokens", "list", "--yes"],
            &["whoami", "--yes"],
        ] {
            crate::admin_cli::parse(&words(reads)).unwrap_err();
        }
        for (flag_first, reason) in [
            (
                &["crons", "enable", "--json", "k"][..],
                "admin crons enable: expected <key> before '--json'",
            ),
            (
                &["crons", "disable", "--yes", "k"],
                "admin crons disable: expected <key> before '--yes'",
            ),
            (
                &["messages", "revive", "--yes", "7"],
                "admin messages revive: expected <id> before '--yes'",
            ),
            (
                &["messages", "dismiss", "--yes", "7", "--reason", "why"],
                "admin messages dismiss: expected <id> before '--yes'",
            ),
        ] {
            let error = crate::admin_cli::parse(&words(flag_first)).unwrap_err();
            assert!(error.starts_with(reason), "{flag_first:?}: {error}");
        }
    }

    #[test]
    fn switch_parsers_handle_valid_repeated_disallowed_and_unknown_arguments() {
        assert_eq!(crate::admin_cli::parse_json_switch(&words(&[])), Ok(false));
        assert_eq!(crate::admin_cli::parse_json_switch(&words(&["--json"])), Ok(true));
        assert_eq!(
            crate::admin_cli::parse_json_switch(&words(&["--yes"])),
            Err(crate::admin_cli::AdminParseError::UnrecognizedOption("--yes".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_json_switch(&words(&["--yes", "--yes"])),
            Err(crate::admin_cli::AdminParseError::UnrecognizedOption("--yes".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_json_switch(&words(&["--json", "--json"])),
            Err(crate::admin_cli::AdminParseError::Repeated("--json".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_json_switch(&words(&["--json", "--bad", "--json"])),
            Err(crate::admin_cli::AdminParseError::UnrecognizedOption("--bad".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_json_switch(&words(&["--json", "--json", "--bad"])),
            Err(crate::admin_cli::AdminParseError::Repeated("--json".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_json_switch(&words(&["extra"])),
            Err(crate::admin_cli::AdminParseError::UnexpectedArgument("extra".to_owned()))
        );

        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&[])),
            Ok(crate::admin_cli::ConfirmationSwitches { yes: false, json: false })
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--json"])),
            Ok(crate::admin_cli::ConfirmationSwitches { yes: false, json: true })
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--yes"])),
            Ok(crate::admin_cli::ConfirmationSwitches { yes: true, json: false })
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--yes", "--json"])),
            Ok(crate::admin_cli::ConfirmationSwitches { yes: true, json: true })
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--json", "--yes"])),
            Ok(crate::admin_cli::ConfirmationSwitches { yes: true, json: true })
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--yes", "--yes"])),
            Err(crate::admin_cli::AdminParseError::Repeated("--yes".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--json", "--json"])),
            Err(crate::admin_cli::AdminParseError::Repeated("--json".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--json", "--bad", "--json"])),
            Err(crate::admin_cli::AdminParseError::UnrecognizedOption("--bad".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["--json", "--json", "--bad"])),
            Err(crate::admin_cli::AdminParseError::Repeated("--json".to_owned()))
        );
        assert_eq!(
            crate::admin_cli::parse_confirmation_switches(&words(&["extra"])),
            Err(crate::admin_cli::AdminParseError::UnexpectedArgument("extra".to_owned()))
        );
    }

    #[test]
    fn a_grant_takes_one_expiry_and_json_in_any_order() {
        let grant = ["permissions", "grant", "01955555-5555-7555-8555-555555555555", "ListKeysets"];
        let expiry = ["--expires-at", "1800000000"];
        for flags in [[&expiry[..], &["--json"]].concat(), [&["--json"][..], &expiry].concat()] {
            let crate::admin_cli::Action::PermissionsGrant { expires_at, json, .. } =
                parse_authenticated(&[&grant[..], &flags].concat())
            else {
                panic!("{flags:?} is not a grant");
            };
            assert_eq!(
                expires_at,
                Some(prost_types::Timestamp { seconds: 1_800_000_000, nanos: 0 })
            );
            assert!(json);
        }
        for bad in [
            [&expiry[..], &["--never"]].concat(),
            [&["--never"][..], &expiry].concat(),
            [&expiry[..], &expiry].concat(),
            vec!["--never", "--never"],
            vec!["--expires-at"],
        ] {
            crate::admin_cli::parse(&words(&[&grant[..], &bad].concat())).unwrap_err();
        }
    }

    #[tokio::test]
    async fn without_a_terminal_a_mutation_that_asks_needs_yes_and_json_is_all_of_stdout() {
        const STEP_UP: &str = "Password: TOTP or recovery code (leave blank if not enrolled): ";
        const PREIMAGE: &str = "Payment preimage (64 lowercase hex digits): ";

        let dir = test_directory("json-mutations");
        let token_path = dir.join("session.token");
        crate::admin_cli::write_session_token(&token_path, "test-token").unwrap();
        let mock = MockAdminGrpc::default();
        let list_calls = std::sync::Arc::clone(&mock.list_keysets_calls);
        let mutations = std::sync::Arc::clone(&mock.mutations);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint: crate::admin_cli::AdminEndpoint =
            listener.local_addr().unwrap().to_string().parse().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(mock)
                .serve_with_incoming_shutdown(incoming, async { stopped.await.unwrap() })
                .await
        });

        let uid = "01955555-5555-7555-8555-555555555555";
        let method = "/serialmint.admin.v1.AdminService/ListKeysets";
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x42; 32]);
        let hash = preimage.payment_hash().to_hex();
        let settle_input = format!("{}\npw\n\n", preimage.to_hex());
        let settle_prompt = format!("{PREIMAGE}{STEP_UP}");
        let settle = ["--settle", "--fee-paid", "1", "--reason", "why"];
        let fail = ["--fail", "finished", "--reason", "why"];
        let reconcile =
            ["melts", "reconcile", "--id", "7", "--pay-message-id", "8", "--payment-hash", &hash];
        let rotate = [
            "keysets",
            "rotate",
            "--input-fee",
            "75",
            "--expected-active-keyset-id",
            ACTIVE_KEYSET_ID,
        ];
        let expiry = ["--expires-at", "2027-01-01T00:00:00Z"];
        let grant = ["permissions", "grant", uid, "ListKeysets"];
        let cases = [
            (
                grant.to_vec(),
                false,
                "pw\n\n",
                STEP_UP,
                serde_json::json!({
                    "public_id": uid, "method": method, "outcome": "granted", "expires_at": null,
                }),
                "permission granted\n".to_owned(),
            ),
            (
                [&grant[..], &expiry].concat(),
                false,
                "pw\n\n",
                STEP_UP,
                serde_json::json!({
                    "public_id": uid,
                    "method": method,
                    "outcome": "granted",
                    "expires_at": "2027-01-01T00:00:00Z",
                }),
                "permission granted\n".to_owned(),
            ),
            (
                vec!["permissions", "revoke", uid, "ListKeysets"],
                false,
                "pw\n\n",
                STEP_UP,
                serde_json::json!({ "public_id": uid, "method": method, "outcome": "revoked" }),
                "permission revoked\n".to_owned(),
            ),
            (
                vec!["mcp-tokens", "create", "laptop", "--expires-at", "1800000000"],
                false,
                "pw\n\n",
                STEP_UP,
                serde_json::json!({
                    "public_id": uid,
                    "name": "laptop",
                    "expires_at": "2027-01-15T08:00:00Z",
                    "token": "serialmint_mcp_shown_once",
                }),
                format!(
                    "MCP token {uid} created; it is shown only now:\nserialmint_mcp_shown_once\n"
                ),
            ),
            (
                vec!["mcp-tokens", "revoke", uid],
                true,
                "",
                "",
                serde_json::json!({ "public_id": uid, "outcome": "revoked" }),
                format!("MCP token {uid} revoked\n"),
            ),
            (
                vec!["crons", "enable", "a-cron"],
                false,
                "",
                "",
                serde_json::json!({ "key": "a-cron", "enabled": true }),
                "cron a-cron: enabled\n".to_owned(),
            ),
            (
                vec!["crons", "disable", "a-cron"],
                true,
                "",
                "",
                serde_json::json!({ "key": "a-cron", "enabled": false }),
                "cron a-cron: disabled\n".to_owned(),
            ),
            (
                rotate.to_vec(),
                true,
                "pw\n\n",
                STEP_UP,
                serde_json::json!({
                    "keyset_id": ROTATED_KEYSET_ID,
                    "unit": "sat",
                    "derivation_index": 2,
                    "input_fee_parts_per_thousand": 75,
                }),
                format!("rotated to {ROTATED_KEYSET_ID} index=2 fee_ppk=75\n"),
            ),
            (
                [&reconcile[..], &settle].concat(),
                true,
                &settle_input,
                &settle_prompt,
                serde_json::json!({ "id": 7, "outcome": "settled", "change_count": 3 }),
                "melt 7 settled (change_count=3)\n".to_owned(),
            ),
            (
                [&reconcile[..], &fail].concat(),
                true,
                "pw\n\n",
                STEP_UP,
                serde_json::json!({ "id": 7, "outcome": "failed", "change_count": null }),
                "melt 7 failed\n".to_owned(),
            ),
            (
                vec!["messages", "revive", "7"],
                true,
                "",
                "",
                serde_json::json!({ "id": 7, "outcome": "revived" }),
                "message 7 revived\n".to_owned(),
            ),
            (
                vec!["messages", "dismiss", "7", "--reason", "why"],
                true,
                "",
                "",
                serde_json::json!({ "id": 7, "outcome": "dismissed" }),
                "message 7 dismissed\n".to_owned(),
            ),
        ];
        let needs_yes =
            "confirmation requires terminal stdin and stderr; pass --yes for non-interactive use";
        let sent = || std::mem::take(&mut *mutations.lock().unwrap()).len();
        for (args, asks, answers, secrets, json, text) in &cases {
            let piped = async |flags: &[&str], input: &str| {
                let args = [args, flags].concat();
                run_cli_on(&endpoint, &token_path, &args, input, false).await
            };
            let yes: &[&str] = if *asks { &["--yes"] } else { &[] };
            if *asks {
                for flags in [&[][..], &["--json"]] {
                    let refused = piped(flags, &format!("yes\n{answers}")).await.unwrap_err();
                    assert_eq!(refused, needs_yes, "{args:?}");
                }
                assert_eq!(sent(), 0, "{args:?}");
            }
            if let Some((label, _)) = secrets.split_once(": ") {
                let unanswered = piped(yes, "").await.unwrap_err();
                assert_eq!(unanswered, format!("{label}: unexpected EOF"), "{args:?}");
                assert_eq!(sent(), 0, "{args:?}");
            }

            let (out, prompt, _) = piped(yes, answers).await.unwrap();
            assert_eq!((&out, prompt.as_str()), (text, *secrets), "{args:?}");
            let (out, prompt, _) = piped(&[yes, &["--json"]].concat(), answers).await.unwrap();
            assert_eq!(&serde_json::from_str::<serde_json::Value>(&out).unwrap(), json);
            assert_eq!(prompt, *secrets, "{args:?}");
            assert_eq!(sent(), 2, "{args:?}");

            if *asks {
                let args = [&args[..], &["--json"]].concat();
                let input = format!("yes\n{answers}");
                let (out, prompt) = run_cli(&endpoint, &token_path, &args, &input).await.unwrap();
                assert_eq!(&serde_json::from_str::<serde_json::Value>(&out).unwrap(), json);
                assert!(prompt.contains("Type yes to confirm: "), "{prompt}");
                assert!(prompt.ends_with(secrets), "{prompt}");
                assert_eq!(sent(), 1, "{args:?}");
            }
        }

        let unlisted = ["keysets", "rotate", "--input-fee", "75"];
        let refused = run_cli_on(&endpoint, &token_path, &unlisted, "", false).await.unwrap_err();
        assert_eq!(refused, needs_yes);
        assert_eq!(list_calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        shutdown.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_reconciliation_without_an_outcome_is_an_error_and_an_unknown_unit_is_shown() {
        let empty = crate::proto::admin::ReconcileStuckMeltResponse { outcome: None };
        for json in [false, true] {
            let mut out = Vec::new();
            let error = crate::admin_cli::write_melt_reconciled(&mut out, 7, empty, json);
            assert_eq!(
                error.unwrap_err(),
                "the server accepted the reconciliation but didn't say how it ended; check \
                 `serialmint admin melts list-pending`"
            );
            assert_eq!(out, b"");
        }
        let mut out = Vec::new();
        let rotated = crate::proto::admin::RotateKeysetResponse::default();
        crate::admin_cli::write_keyset_rotated(&mut out, &rotated, true).unwrap();
        let shown: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["unit"], "unknown");
    }

    #[test]
    fn melts_list_pending_after_token_parses_and_rejects_invalid_and_mixed_flags() {
        assert_eq!(
            parse_authenticated(&["melts", "list-pending", "--after", "1700000000:123456789:42"]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor {
                    seconds: 1_700_000_000,
                    nanos: 123_456_789,
                    id: 42,
                }),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["melts", "list-pending", "--after", "0:0:1"]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor { seconds: 0, nanos: 0, id: 1 }),
                json: false,
            }
        );
        assert_eq!(
            parse_authenticated(&["melts", "list-pending", "--after", "10:999999999:9"]),
            crate::admin_cli::Action::MeltsListPending {
                after: Some(crate::admin_cli::MeltCursor {
                    seconds: 10,
                    nanos: 999_999_999,
                    id: 9
                }),
                json: false,
            }
        );

        for invalid in [
            &["melts", "list-pending", "--after"][..],
            &["melts", "list-pending", "--after", ""],
            &["melts", "list-pending", "--after", "10"],
            &["melts", "list-pending", "--after", "10:5"],
            &["melts", "list-pending", "--after", "10:5:3:1"],
            &["melts", "list-pending", "--after", "-1:0:1"],
            &["melts", "list-pending", "--after", "10:-1:1"],
            &["melts", "list-pending", "--after", "10:1000000000:1"],
            &["melts", "list-pending", "--after", "10:0:0"],
            &["melts", "list-pending", "--after", "10:0:-1"],
            &["melts", "list-pending", "--after", "abc:0:1"],
            &["melts", "list-pending", "--after", "10:abc:1"],
            &["melts", "list-pending", "--after", "10:0:abc"],
            &["melts", "list-pending", "--after", "10:0:1", "--after", "11:0:2"],
        ] {
            assert!(crate::admin_cli::parse(&words(invalid)).is_err(), "{invalid:?}");
        }

        for mixed in [
            &["melts", "list-pending", "--after", "10:0:1", "--after-seconds", "10"][..],
            &["melts", "list-pending", "--after", "10:0:1", "--after-nanos", "0"],
            &["melts", "list-pending", "--after", "10:0:1", "--after-id", "1"],
            &["melts", "list-pending", "--after-seconds", "10", "--after", "10:0:1"],
            &["melts", "list-pending", "--after-nanos", "0", "--after", "10:0:1"],
            &["melts", "list-pending", "--after-id", "1", "--after", "10:0:1"],
        ] {
            let error = crate::admin_cli::parse(&words(mixed)).unwrap_err();
            assert!(error.contains("cannot be combined"), "{mixed:?}: {error}");
        }
    }

    #[test]
    fn solvency_exit_codes_and_json_output_cover_all_verdicts_and_invalid_reports() {
        let solvent_clean = crate::proto::admin::GetSolvencyResponse {
            keysets: vec![crate::proto::admin::KeysetSolvency {
                keyset_id: "01abcd".to_owned(),
                unit: "sat".to_owned(),
                issued_satoshis: 300,
                spent_satoshis: 100,
                outstanding_satoshis: 200,
            }],
            ledger_anomalies: Vec::new(),
            total_outstanding_satoshis: 200,
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(250),
            ),
            paid_unminted_satoshis: 20,
            pending_melt_amount_satoshis: 10,
            pending_melt_fee_reserve_satoshis: 2,
            total_liabilities_satoshis: Some(220),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                channel_pending_open_satoshis: Some(0),
                channel_unsettled_satoshis: Some(0),
                onchain_confirmed_satoshis: 50,
                onchain_unconfirmed_satoshis: 0,
                total_reserves_satoshis: 300,
                solvent: true,
                deficit_satoshis: 0,
                limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                    channel_limbo_satoshis: 0,
                    uncovered_deficit_satoshis: 0,
                }),
            }),
            liabilities_max_satoshis: None,
            paying_account: Some(
                crate::proto::admin::get_solvency_response::PayingAccount::PayingAccountUnset(()),
            ),
        };
        let mut json_out = Vec::new();
        let exit = crate::admin_cli::write_solvency(&mut json_out, &solvent_clean, true).unwrap();
        assert_eq!(exit, std::process::ExitCode::SUCCESS);
        let parsed: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["status"], "solvent");
        assert_eq!(parsed["deficit_satoshis"], 0);
        assert_eq!(parsed["ledger_anomalies"], serde_json::json!([]));
        assert_eq!(parsed["keysets"][0]["keyset_id"], "01abcd");

        let mut solvent_with_anomaly = solvent_clean.clone();
        solvent_with_anomaly.ledger_anomalies.push(crate::proto::admin::KeysetLedgerAnomaly {
            keyset_id: "01ef01".to_owned(),
            unit: "sat".to_owned(),
            issued_satoshis: 10,
            spent_satoshis: 15,
            excess_spent_satoshis: 5,
        });
        solvent_with_anomaly.evaluation.as_mut().unwrap().solvent = false;
        for as_json in [false, true] {
            let mut out = Vec::new();
            let exit =
                crate::admin_cli::write_solvency(&mut out, &solvent_with_anomaly, as_json).unwrap();
            assert_eq!(exit, std::process::ExitCode::FAILURE);
            assert_ne!(out, Vec::<u8>::new());
            if as_json {
                let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
                assert_eq!(value["ok"], false);
                assert_eq!(value["status"], "insolvent");
                assert_eq!(value["deficit_satoshis"], 0);
                assert_eq!(value["ledger_anomalies"][0]["excess_spent_satoshis"], 5);
            }
        }

        let mut insolvent = solvent_clean.clone();
        insolvent.channel_balance =
            Some(crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(150));
        insolvent.evaluation = Some(crate::proto::admin::SolvencyEvaluation {
            channel_pending_open_satoshis: None,
            channel_unsettled_satoshis: None,
            onchain_confirmed_satoshis: 0,
            onchain_unconfirmed_satoshis: 0,
            total_reserves_satoshis: 150,
            solvent: false,
            deficit_satoshis: 70,
            limbo: Some(crate::proto::admin::SolvencyLimboCoverage {
                channel_limbo_satoshis: 0,
                uncovered_deficit_satoshis: 70,
            }),
        });
        let mut insolvent_json = Vec::new();
        let exit = crate::admin_cli::write_solvency(&mut insolvent_json, &insolvent, true).unwrap();
        assert_eq!(exit, std::process::ExitCode::FAILURE);
        let value: serde_json::Value = serde_json::from_slice(&insolvent_json).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["status"], "insolvent");
        assert_eq!(value["deficit_satoshis"], 70);

        let unavailable = crate::proto::admin::GetSolvencyResponse {
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(()),
            ),
            total_outstanding_satoshis: 200,
            total_liabilities_satoshis: Some(200),
            evaluation: None,
            ..Default::default()
        };
        let mut unavailable_json = Vec::new();
        let exit =
            crate::admin_cli::write_solvency(&mut unavailable_json, &unavailable, true).unwrap();
        assert_eq!(exit, std::process::ExitCode::FAILURE);
        let value: serde_json::Value = serde_json::from_slice(&unavailable_json).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["status"], "unknown");
        assert!(value["channel_balance_satoshis"].is_null());
        assert!(value["reserves"].is_null());
        assert!(value["deficit_satoshis"].is_null());

        let invalid = crate::proto::admin::GetSolvencyResponse::default();
        let mut invalid_json = Vec::new();
        let error =
            crate::admin_cli::write_solvency(&mut invalid_json, &invalid, true).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(invalid_json, Vec::<u8>::new());
    }

    #[test]
    fn list_and_whoami_writers_emit_explicit_empty_states_and_valid_json() {
        use prost::Message as _;

        let mut out = Vec::new();
        crate::admin_cli::write_whoami(
            &mut out,
            &crate::proto::admin::WhoAmIResponse {
                public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                password_must_change: true,
                permissions: vec![
                    "/serialmint.admin.v1.AdminService/GetActivity".to_owned(),
                    "/serialmint.admin.v1.AdminService/GetSolvency".to_owned(),
                ],
                totp_on: true,
            },
            true,
        )
        .unwrap();
        let whoami: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(whoami["public_id"], "01955555-5555-7555-8555-555555555555");
        assert_eq!(whoami["password_must_change"], true);
        assert_eq!(whoami["totp_on"], true);
        assert_eq!(
            whoami["permissions"],
            serde_json::json!([
                "/serialmint.admin.v1.AdminService/GetActivity",
                "/serialmint.admin.v1.AdminService/GetSolvency",
            ])
        );
        let mut out = Vec::new();
        let bare = crate::proto::admin::WhoAmIResponse::default();
        crate::admin_cli::write_whoami(&mut out, &bare, false).unwrap();
        let whoami = String::from_utf8(out).unwrap();
        assert!(whoami.contains("totp_on: false\n"), "{whoami}");
        assert!(whoami.contains("permissions: none\n"), "{whoami}");

        let mut out = Vec::new();
        let empty_admins = crate::proto::admin::ListAdminsResponse::default();
        crate::admin_cli::write_admins_list(&mut out, &empty_admins, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "admins: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_admins_list(&mut out, &empty_admins, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "admins": [], "next_after": null }));

        let mut out = Vec::new();
        let empty_perms = crate::proto::admin::ListPermissionsResponse::default();
        crate::admin_cli::write_permissions_list(&mut out, &empty_perms, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "permissions: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_permissions_list(&mut out, &empty_perms, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "permissions": [], "next_after": null }));

        let mut out = Vec::new();
        let empty_crons = crate::proto::admin::ListCronsResponse::default();
        crate::admin_cli::write_crons_list(&mut out, &empty_crons, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "crons: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_crons_list(&mut out, &empty_crons, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "enabled_by_default": false, "crons": [] }));

        let mut out = Vec::new();
        let empty_keysets = crate::proto::admin::ListKeysetsResponse::default();
        crate::admin_cli::write_keysets_list(&mut out, &empty_keysets, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "keysets: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_keysets_list(&mut out, &empty_keysets, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "keysets": [] }));

        let mut out = Vec::new();
        let empty_logs = crate::proto::admin::ListAdminLogsResponse::default();
        crate::admin_cli::write_logs_list(&mut out, &empty_logs, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "logs: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_logs_list(&mut out, &empty_logs, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "logs": [], "next_after": null, "next_before": null }));

        let mut out = Vec::new();
        let empty_melts = crate::proto::admin::ListPendingMeltsResponse::default();
        crate::admin_cli::write_melts_list_pending(&mut out, &empty_melts, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "pending_melts: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_melts_list_pending(&mut out, &empty_melts, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "melts": [], "next_after": null }));

        let mut out = Vec::new();
        let empty_dead = crate::proto::admin::ListDeadMessagesResponse::default();
        crate::admin_cli::write_messages_list_dead(&mut out, &empty_dead, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "dead_messages: none\n");
        let mut out = Vec::new();
        crate::admin_cli::write_messages_list_dead(&mut out, &empty_dead, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v, serde_json::json!({ "messages": [], "next_after": null }));

        let populated_melts = crate::proto::admin::ListPendingMeltsResponse {
            melts: vec![crate::proto::admin::PendingMelt {
                id: 42,
                unit: "sat".to_owned(),
                amount: 1000,
                fee_reserve: 20,
                payment_hash: "abcd".to_owned(),
                created_at: Some(prost_types::Timestamp { seconds: 1_699_999_990, nanos: 0 }),
                pending_at: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 500 }),
                expires_at: Some(prost_types::Timestamp { seconds: 1_700_001_000, nanos: 0 }),
                pay_message_id: 99,
                outbox_state: crate::proto::admin::OutboxState::Dead.into(),
                dead_revivals: Some(2),
                quote_digest: "ef01".to_owned(),
                state_version: 3,
            }],
            next_after: Some(crate::proto::admin::PendingMeltCursor {
                pending_at: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 500 }),
                id: 42,
            }),
        };
        let mut text_out = Vec::new();
        crate::admin_cli::write_melts_list_pending(&mut text_out, &populated_melts, false).unwrap();
        let text = String::from_utf8(text_out).unwrap();
        assert!(text.contains("next_after: 1700000000:500:42"), "{text}");

        let mut json_out = Vec::new();
        crate::admin_cli::write_melts_list_pending(&mut json_out, &populated_melts, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(v["next_after"], "1700000000:500:42");
        assert_eq!(v["melts"][0]["payment_hash"], "abcd");
        assert_eq!(v["melts"][0]["outbox_state"], "dead");

        let secret_pw = "super-secret-password-do-not-leak";
        let sign_in_body = crate::proto::admin::SignInRequest {
            email: "admin@example.com".to_owned(),
            password: secret_pw.to_owned(),
            second_factor: None,
        }
        .encode_to_vec();
        let populated_logs = crate::proto::admin::ListAdminLogsResponse {
            logs: vec![crate::proto::admin::AdminLog {
                id: 7,
                session: Some(crate::proto::admin::AdminLogSession {
                    id: 11,
                    admin_public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                }),
                method: "/serialmint.admin.v1.AdminService/SignIn".to_owned(),
                request_body: sign_in_body,
                commit: Some("deadbeef".to_owned()),
                trace_id: None,
                at: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
                response_code: Some(0),
            }],
            next_after: Some(7),
            next_before: None,
        };
        let mut logs_json = Vec::new();
        crate::admin_cli::write_logs_list(&mut logs_json, &populated_logs, true).unwrap();
        let logs_json_text = String::from_utf8(logs_json).unwrap();
        assert!(!logs_json_text.contains(secret_pw), "{logs_json_text}");
        let v: serde_json::Value = serde_json::from_str(&logs_json_text).unwrap();
        assert_eq!(v["logs"][0]["response_code"], 0);
        assert_eq!(v["logs"][0]["code"], "OK");
        assert_eq!(v["next_after"], 7);
        assert!(v["next_before"].is_null());
    }

    #[test]
    fn write_crons_list_renders_populated_crons_and_outcomes_in_json_and_text() {
        let ts = |seconds| prost_types::Timestamp { seconds, nanos: 0 };
        let run = |outcome: crate::proto::admin::CronRunOutcome,
                   finished_at: Option<prost_types::Timestamp>,
                   error: Option<&str>| crate::proto::admin::CronRun {
            slot: Some(ts(1_700_000_000)),
            started_at: Some(ts(1_700_000_001)),
            deadline: Some(ts(1_700_000_060)),
            finished_at,
            outcome: outcome.into(),
            error: error.map(str::to_owned),
        };
        let populated = crate::proto::admin::ListCronsResponse {
            enabled_by_default: true,
            crons: vec![
                crate::proto::admin::Cron {
                    key: "cron_running".to_owned(),
                    interval: Some(prost_types::Duration { seconds: 60, nanos: 0 }),
                    timeout: Some(prost_types::Duration { seconds: 30, nanos: 0 }),
                    switch: Some(crate::proto::admin::cron::Switch::NeverChanged(())),
                    default_enabled: Some(true),
                    latest_run: Some(run(crate::proto::admin::CronRunOutcome::Running, None, None)),
                },
                crate::proto::admin::Cron {
                    key: "cron_success".to_owned(),
                    interval: Some(prost_types::Duration { seconds: 60, nanos: 0 }),
                    timeout: Some(prost_types::Duration { seconds: 30, nanos: 0 }),
                    switch: Some(crate::proto::admin::cron::Switch::Changed(
                        crate::proto::admin::CronChange {
                            enabled: false,
                            at: Some(ts(1_700_000_100)),
                            by: "admin@example.com".to_owned(),
                        },
                    )),
                    default_enabled: Some(true),
                    latest_run: Some(run(
                        crate::proto::admin::CronRunOutcome::Success,
                        Some(ts(1_700_000_010)),
                        None,
                    )),
                },
                crate::proto::admin::Cron {
                    key: "cron_failure".to_owned(),
                    interval: None,
                    timeout: None,
                    switch: None,
                    default_enabled: None,
                    latest_run: Some(run(
                        crate::proto::admin::CronRunOutcome::Failure,
                        Some(ts(1_700_000_010)),
                        Some("boom"),
                    )),
                },
                crate::proto::admin::Cron {
                    key: "cron_empty_failure".to_owned(),
                    interval: None,
                    timeout: None,
                    switch: None,
                    default_enabled: None,
                    latest_run: Some(run(
                        crate::proto::admin::CronRunOutcome::Failure,
                        Some(ts(1_700_000_010)),
                        Some(""),
                    )),
                },
                crate::proto::admin::Cron {
                    key: "cron_interrupted".to_owned(),
                    interval: None,
                    timeout: None,
                    switch: None,
                    default_enabled: None,
                    latest_run: Some(run(
                        crate::proto::admin::CronRunOutcome::Interrupted,
                        Some(ts(1_700_000_010)),
                        None,
                    )),
                },
                crate::proto::admin::Cron {
                    key: "cron_abandoned".to_owned(),
                    interval: None,
                    timeout: None,
                    switch: None,
                    default_enabled: None,
                    latest_run: Some(run(
                        crate::proto::admin::CronRunOutcome::Abandoned,
                        Some(ts(1_700_000_010)),
                        None,
                    )),
                },
            ],
        };

        let mut json_out = Vec::new();
        crate::admin_cli::write_crons_list(&mut json_out, &populated, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(v["enabled_by_default"], true);
        assert_eq!(v["crons"][0]["switch"], "default");
        assert_eq!(v["crons"][0]["interval"], "60s");
        assert_eq!(v["crons"][0]["latest_run"]["outcome"], "running");
        assert_eq!(v["crons"][1]["switch"], "changed");
        assert_eq!(v["crons"][1]["changed_by"], "admin@example.com");
        assert_eq!(v["crons"][1]["latest_run"]["outcome"], "success");
        assert_eq!(v["crons"][2]["switch"], "unknown");
        assert_eq!(v["crons"][2]["latest_run"]["outcome"], "failure");
        assert_eq!(v["crons"][2]["latest_run"]["error"], "boom");
        assert_eq!(v["crons"][3]["latest_run"]["outcome"], "unknown");
        assert_eq!(v["crons"][3]["latest_run"]["started_at"], "2023-11-14T22:13:21Z");
        assert_eq!(v["crons"][4]["latest_run"]["outcome"], "interrupted");
        assert_eq!(v["crons"][5]["latest_run"]["outcome"], "abandoned");

        let mut text_out = Vec::new();
        crate::admin_cli::write_crons_list(&mut text_out, &populated, false).unwrap();
        let text = String::from_utf8(text_out).unwrap();
        assert!(
            text.contains(
                "cron_running interval=60s timeout=30s enabled (default) last_run=running"
            ),
            "{text}"
        );
        assert!(
            text.contains("cron_failure interval=- timeout=- unknown last_run=failure"),
            "{text}"
        );
        assert!(
            text.contains("cron_empty_failure interval=- timeout=- unknown last_run=unknown"),
            "{text}"
        );
    }

    #[test]
    fn write_crons_list_json_separates_missing_runs_from_unknown_runs_and_keeps_full_errors() {
        let cron = |default_enabled, latest_run| crate::proto::admin::Cron {
            default_enabled,
            latest_run,
            ..Default::default()
        };
        let ts = |seconds| Some(prost_types::Timestamp { seconds, nanos: 0 });
        let error = "x".repeat(crate::admin_cli::CRON_ERROR_PREVIEW_MAX + 1);
        let failed = crate::proto::admin::CronRun {
            slot: ts(1),
            started_at: ts(2),
            deadline: ts(60),
            finished_at: ts(3),
            outcome: crate::proto::admin::CronRunOutcome::Failure.into(),
            error: Some(error.clone()),
        };
        let response = crate::proto::admin::ListCronsResponse {
            enabled_by_default: true,
            crons: vec![cron(Some(true), None), cron(None, None), cron(Some(true), Some(failed))],
        };
        let mut out = Vec::new();
        crate::admin_cli::write_crons_list(&mut out, &response, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v["crons"][0]["latest_run"].is_null());
        assert_eq!(
            v["crons"][1]["latest_run"],
            serde_json::json!({
                "outcome": "unknown",
                "slot": null,
                "started_at": null,
                "deadline": null,
                "finished_at": null,
                "error": null,
            })
        );
        assert_eq!(v["crons"][2]["latest_run"]["outcome"], "failure");
        assert_eq!(v["crons"][2]["latest_run"]["error"], error);
    }

    #[test]
    fn write_permissions_list_json_separates_permanent_expiring_and_unknown_grants() {
        let granted_by = |expiry| {
            crate::proto::admin::permission::Granter::GrantedBy(crate::proto::admin::GrantedBy {
                by: "granter".to_owned(),
                expiry,
            })
        };
        let cases = [
            (
                Some(crate::proto::admin::permission::Granter::AtCreation(())),
                ["at_creation", "null", "null", "null"],
            ),
            (
                Some(crate::proto::admin::permission::Granter::Host(())),
                ["host", "null", "null", "null"],
            ),
            (
                Some(granted_by(Some(crate::proto::admin::granted_by::Expiry::Never(())))),
                ["granted_by", "granter", "never", "null"],
            ),
            (
                Some(granted_by(Some(crate::proto::admin::granted_by::Expiry::ExpiresAt(
                    prost_types::Timestamp { seconds: 0, nanos: 0 },
                )))),
                ["granted_by", "granter", "at", "1970-01-01T00:00:00Z"],
            ),
            (Some(granted_by(None)), ["granted_by", "granter", "unknown", "null"]),
            (None, ["unknown", "null", "null", "null"]),
        ];
        for (granter, expected) in cases {
            let response = crate::proto::admin::ListPermissionsResponse {
                permissions: vec![crate::proto::admin::Permission {
                    granter,
                    ..Default::default()
                }],
                next_after: None,
            };
            let mut out = Vec::new();
            crate::admin_cli::write_permissions_list(&mut out, &response, true).unwrap();
            let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
            let permission = &v["permissions"][0];
            let actual = ["granter", "granted_by", "expiry", "expires_at"]
                .map(|key| permission[key].as_str().unwrap_or("null"));
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn mcp_tokens_are_named_by_a_plain_name_and_made_with_an_expiry() {
        let uid = "01955555-5555-7555-8555-555555555555";
        let public_id = crate::admin_cli::parse_admin_public_id("public_id", uid).unwrap();
        assert_eq!(
            parse_authenticated(&["mcp-tokens", "list", "--after", uid]),
            crate::admin_cli::Action::McpTokensList { after: Some(public_id), json: false }
        );
        assert_eq!(
            parse_authenticated(&["mcp-tokens", "create", "a laptop", "--expires-at", "5"]),
            crate::admin_cli::Action::McpTokensCreate {
                name: "a laptop".to_owned().try_into().unwrap(),
                expires_at: prost_types::Timestamp { seconds: 5, nanos: 0 },
                json: false,
            }
        );
        for (args, expected) in [
            (&["create", "a laptop"][..], "admin mcp-tokens create: --expires-at is required"),
            (&["create"], "admin mcp-tokens create: <name> is required"),
            (&["create", "", "--expires-at", "5"], "admin mcp-tokens create: <name>: "),
            (&["create", "a/b", "--expires-at", "5"], "admin mcp-tokens create: <name>: "),
            (&["create", "a", "--expires-at", "5", "--write"], "admin mcp-tokens create: unrec"),
            (&["revoke"], "admin mcp-tokens revoke: <public_id> is required"),
            (&["revoke", "7"], "admin mcp-tokens revoke: public_id 7: is not a uuid"),
            (&["list", "--after", "7"], "admin mcp-tokens list: --after 7: is not a uuid"),
            (&["other"], "admin mcp-tokens: unknown subcommand 'other'"),
        ] {
            let args = [&["mcp-tokens"], args].concat();
            let error = crate::admin_cli::parse(&words(&args)).unwrap_err();
            assert!(error.starts_with(expected), "{args:?}: {error}");
        }
    }

    #[test]
    fn write_mcp_tokens_list_renders_each_state_in_json_and_text() {
        type State = crate::proto::admin::mcp_token::State;
        let ts = |seconds| Some(prost_types::Timestamp { seconds, nanos: 0 });
        let token = |name: &str, state| crate::proto::admin::McpToken {
            public_id: format!("id-of-{name}"),
            name: name.to_owned(),
            created_at: ts(0),
            created_by: "a".to_owned(),
            expires_at: ts(60),
            state,
        };
        let revocation = crate::proto::admin::Revocation { at: ts(30), by: "b".to_owned() };
        let response = crate::proto::admin::ListMcpTokensResponse {
            tokens: vec![
                token("one", Some(State::Active(()))),
                token("two", Some(State::Expired(()))),
                token("three", Some(State::Revoked(revocation))),
                token("four", None),
            ],
            next_after: Some("id-of-four".to_owned()),
        };
        let mut out = Vec::new();
        crate::admin_cli::write_mcp_tokens_list(&mut out, &response, false).unwrap();
        let line = |name: &str, state: &str, rest: &str| {
            format!(
                "id-of-{name} {state} name={name} created_at=1970-01-01T00:00:00Z created_by=a \
                 expires_at=1970-01-01T00:01:00Z{rest}\n"
            )
        };
        let expected = [
            line("one", "active", ""),
            line("two", "expired", ""),
            line("three", "revoked", " revoked_at=1970-01-01T00:00:30Z revoked_by=b"),
            line("four", "unknown", ""),
            "next_after: id-of-four\n".to_owned(),
        ];
        assert_eq!(String::from_utf8(out).unwrap(), expected.concat());

        let mut out = Vec::new();
        crate::admin_cli::write_mcp_tokens_list(&mut out, &response, true).unwrap();
        let shown: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shown["next_after"], "id-of-four");
        let states: Vec<_> = shown["tokens"].as_array().unwrap().iter().collect();
        let states: Vec<_> = states.iter().map(|token| token["state"].as_str().unwrap()).collect();
        assert_eq!(states, ["active", "expired", "revoked", "unknown"]);
        assert_eq!(
            shown["tokens"][2],
            serde_json::json!({
                "public_id": "id-of-three",
                "name": "three",
                "state": "revoked",
                "created_at": "1970-01-01T00:00:00Z",
                "created_by": "a",
                "expires_at": "1970-01-01T00:01:00Z",
                "revoked_at": "1970-01-01T00:00:30Z",
                "revoked_by": "b",
            })
        );

        let empty = crate::proto::admin::ListMcpTokensResponse::default();
        let mut out = Vec::new();
        crate::admin_cli::write_mcp_tokens_list(&mut out, &empty, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "mcp_tokens: none\n");
    }

    #[test]
    fn write_permissions_list_renders_populated_permissions_in_json_and_text() {
        let ts = |seconds| prost_types::Timestamp { seconds, nanos: 0 };
        let granted_by = |expiry| {
            crate::proto::admin::permission::Granter::GrantedBy(crate::proto::admin::GrantedBy {
                by: "granter@example.com".to_owned(),
                expiry,
            })
        };
        let response = crate::proto::admin::ListPermissionsResponse {
            permissions: vec![
                crate::proto::admin::Permission {
                    method: "ListAdmins".to_owned(),
                    granted_at: Some(ts(1_700_000_000)),
                    granter: Some(crate::proto::admin::permission::Granter::AtCreation(())),
                    revocation: None,
                    retired: false,
                },
                crate::proto::admin::Permission {
                    method: "ListCrons".to_owned(),
                    granted_at: Some(ts(1_700_000_001)),
                    granter: Some(crate::proto::admin::permission::Granter::Host(())),
                    revocation: Some(crate::proto::admin::Revocation {
                        at: Some(ts(1_700_000_010)),
                        by: "revoker@example.com".to_owned(),
                    }),
                    retired: false,
                },
                crate::proto::admin::Permission {
                    method: "RotateKeyset".to_owned(),
                    granted_at: Some(ts(1_700_000_002)),
                    granter: Some(granted_by(Some(
                        crate::proto::admin::granted_by::Expiry::ExpiresAt(ts(1_700_000_100)),
                    ))),
                    revocation: None,
                    retired: false,
                },
                crate::proto::admin::Permission {
                    method: "GetSolvency".to_owned(),
                    granted_at: Some(ts(1_700_000_003)),
                    granter: Some(granted_by(Some(
                        crate::proto::admin::granted_by::Expiry::Never(()),
                    ))),
                    revocation: None,
                    retired: false,
                },
                crate::proto::admin::Permission {
                    method: "SetControls".to_owned(),
                    granted_at: Some(ts(1_700_000_004)),
                    granter: Some(granted_by(None)),
                    revocation: Some(crate::proto::admin::Revocation {
                        at: None,
                        by: "revoker2@example.com".to_owned(),
                    }),
                    retired: false,
                },
                crate::proto::admin::Permission {
                    method: "UnknownGranter".to_owned(),
                    granted_at: None,
                    granter: None,
                    revocation: None,
                    retired: false,
                },
                crate::proto::admin::Permission {
                    method: "ResolvePendingMelt".to_owned(),
                    granted_at: Some(ts(1_700_000_005)),
                    granter: Some(crate::proto::admin::permission::Granter::Host(())),
                    revocation: None,
                    retired: true,
                },
            ],
            next_after: Some(42),
        };

        let mut json_out = Vec::new();
        crate::admin_cli::write_permissions_list(&mut json_out, &response, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(v["next_after"], 42);
        assert_eq!(
            v["permissions"],
            serde_json::json!([
                {
                    "method": "ListAdmins",
                    "granted_at": "2023-11-14T22:13:20Z",
                    "granter": "at_creation",
                    "granted_by": null,
                    "expiry": null,
                    "expires_at": null,
                    "revoked_at": null,
                    "revoked_by": null,
                    "retired": false,
                },
                {
                    "method": "ListCrons",
                    "granted_at": "2023-11-14T22:13:21Z",
                    "granter": "host",
                    "granted_by": null,
                    "expiry": null,
                    "expires_at": null,
                    "revoked_at": "2023-11-14T22:13:30Z",
                    "revoked_by": "revoker@example.com",
                    "retired": false,
                },
                {
                    "method": "RotateKeyset",
                    "granted_at": "2023-11-14T22:13:22Z",
                    "granter": "granted_by",
                    "granted_by": "granter@example.com",
                    "expiry": "at",
                    "expires_at": "2023-11-14T22:15:00Z",
                    "revoked_at": null,
                    "revoked_by": null,
                    "retired": false,
                },
                {
                    "method": "GetSolvency",
                    "granted_at": "2023-11-14T22:13:23Z",
                    "granter": "granted_by",
                    "granted_by": "granter@example.com",
                    "expiry": "never",
                    "expires_at": null,
                    "revoked_at": null,
                    "revoked_by": null,
                    "retired": false,
                },
                {
                    "method": "SetControls",
                    "granted_at": "2023-11-14T22:13:24Z",
                    "granter": "granted_by",
                    "granted_by": "granter@example.com",
                    "expiry": "unknown",
                    "expires_at": null,
                    "revoked_at": null,
                    "revoked_by": "revoker2@example.com",
                    "retired": false,
                },
                {
                    "method": "UnknownGranter",
                    "granted_at": null,
                    "granter": "unknown",
                    "granted_by": null,
                    "expiry": null,
                    "expires_at": null,
                    "revoked_at": null,
                    "revoked_by": null,
                    "retired": false,
                },
                {
                    "method": "ResolvePendingMelt",
                    "granted_at": "2023-11-14T22:13:25Z",
                    "granter": "host",
                    "granted_by": null,
                    "expiry": null,
                    "expires_at": null,
                    "revoked_at": null,
                    "revoked_by": null,
                    "retired": true,
                },
            ])
        );

        let mut text_out = Vec::new();
        crate::admin_cli::write_permissions_list(&mut text_out, &response, false).unwrap();
        let text = String::from_utf8(text_out).unwrap();
        assert_eq!(
            text,
            "ListAdmins granted_at=2023-11-14T22:13:20Z at_creation\n\
             ListCrons granted_at=2023-11-14T22:13:21Z host \
             revoked_at=2023-11-14T22:13:30Z revoked_by=revoker@example.com\n\
             RotateKeyset granted_at=2023-11-14T22:13:22Z by=granter@example.com \
             (expires_at=2023-11-14T22:15:00Z)\n\
             GetSolvency granted_at=2023-11-14T22:13:23Z by=granter@example.com (never)\n\
             SetControls granted_at=2023-11-14T22:13:24Z by=granter@example.com (unknown) \
             revoked_at=- revoked_by=revoker2@example.com\n\
             UnknownGranter granted_at=- -\n\
             ResolvePendingMelt granted_at=2023-11-14T22:13:25Z host retired\n\
             next_after: 42\n"
        );
    }

    #[test]
    fn write_keysets_list_renders_populated_keysets_in_json_and_text() {
        let ts = |seconds| prost_types::Timestamp { seconds, nanos: 0 };
        let response = crate::proto::admin::ListKeysetsResponse {
            keysets: vec![
                crate::proto::admin::Keyset {
                    keyset_id: "00ad268c4d1f5826".to_owned(),
                    unit: Some(crate::proto::admin::keyset::Unit::Sat(())),
                    derivation_index: 0,
                    input_fee_parts_per_thousand: 100,
                    status: Some(crate::proto::admin::keyset::Status::Active(())),
                    created_at: Some(ts(1_700_000_000)),
                },
                crate::proto::admin::Keyset {
                    keyset_id: "009a1f293253e41e".to_owned(),
                    unit: Some(crate::proto::admin::keyset::Unit::Sat(())),
                    derivation_index: 1,
                    input_fee_parts_per_thousand: 0,
                    status: Some(crate::proto::admin::keyset::Status::DeactivatedAt(ts(
                        1_700_000_060,
                    ))),
                    created_at: Some(ts(1_700_000_010)),
                },
                crate::proto::admin::Keyset {
                    keyset_id: "00ffffffffffffff".to_owned(),
                    unit: None,
                    derivation_index: 2,
                    input_fee_parts_per_thousand: 50,
                    status: None,
                    created_at: None,
                },
            ],
        };

        let mut json_out = Vec::new();
        crate::admin_cli::write_keysets_list(&mut json_out, &response, true).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "keysets": [
                    {
                        "keyset_id": "00ad268c4d1f5826",
                        "unit": "sat",
                        "derivation_index": 0,
                        "input_fee_parts_per_thousand": 100,
                        "state": "active",
                        "created_at": "2023-11-14T22:13:20Z",
                        "deactivated_at": null,
                    },
                    {
                        "keyset_id": "009a1f293253e41e",
                        "unit": "sat",
                        "derivation_index": 1,
                        "input_fee_parts_per_thousand": 0,
                        "state": "inactive",
                        "created_at": "2023-11-14T22:13:30Z",
                        "deactivated_at": "2023-11-14T22:14:20Z",
                    },
                    {
                        "keyset_id": "00ffffffffffffff",
                        "unit": "unknown",
                        "derivation_index": 2,
                        "input_fee_parts_per_thousand": 50,
                        "state": "unknown",
                        "created_at": null,
                        "deactivated_at": null,
                    },
                ],
            })
        );

        let mut text_out = Vec::new();
        crate::admin_cli::write_keysets_list(&mut text_out, &response, false).unwrap();
        let text = String::from_utf8(text_out).unwrap();
        assert_eq!(
            text,
            "00ad268c4d1f5826 unit=sat index=0 fee_ppk=100 state=active \
             created_at=2023-11-14T22:13:20Z\n\
             009a1f293253e41e unit=sat index=1 fee_ppk=0 state=inactive \
             created_at=2023-11-14T22:13:30Z deactivated_at=2023-11-14T22:14:20Z\n\
             00ffffffffffffff unit=unknown index=2 fee_ppk=50 state=unknown created_at=-\n"
        );
    }

    #[test]
    fn melt_cursor_printed_by_the_cli_parses_back_and_invalid_server_cursors_are_rejected() {
        let cursor = |seconds, nanos, id| crate::proto::admin::PendingMeltCursor {
            pending_at: Some(prost_types::Timestamp { seconds, nanos }),
            id,
        };
        for valid in [cursor(0, 0, 1), cursor(1_700_000_000, 999_999_999, i64::MAX)] {
            let token = crate::admin_cli::MeltCursor::try_from(&valid).unwrap().to_string();
            let parsed: crate::admin_cli::MeltCursor = token.parse().unwrap();
            assert!(crate::proto::admin::PendingMeltCursor::from(parsed) == valid, "{token}");
        }
        for (invalid, expected) in [
            (cursor(-1, 0, 1), "seconds must be non-negative"),
            (cursor(0, -1, 1), "nanos must be between"),
            (cursor(0, 1_000_000_000, 1), "nanos must be between"),
            (cursor(0, 0, 0), "id must be positive"),
            (crate::proto::admin::PendingMeltCursor { pending_at: None, id: 1 }, "pending_at"),
        ] {
            let response = crate::proto::admin::ListPendingMeltsResponse {
                melts: Vec::new(),
                next_after: Some(invalid),
            };
            for json in [false, true] {
                let mut out = Vec::new();
                let error = crate::admin_cli::write_melts_list_pending(&mut out, &response, json)
                    .unwrap_err();
                assert!(error.contains(expected), "{error}");
                assert_eq!(String::from_utf8(out).unwrap(), "");
            }
        }
        for args in [
            ["--after-seconds", "-1", "--after-id", "1"],
            ["--after-seconds", "1", "--after-id", "0"],
        ] {
            let mut command = vec!["melts", "list-pending"];
            command.extend(args);
            assert!(crate::admin_cli::parse(&words(&command)).is_err(), "{args:?}");
        }
    }

    #[tokio::test]
    async fn mock_grpc_runs_melts_cursor_and_solvency_exit_codes_end_to_end() {
        #[derive(Clone)]
        struct ReadMock {
            captured_cursors: std::sync::Arc<
                std::sync::Mutex<Vec<Option<crate::proto::admin::PendingMeltCursor>>>,
            >,
            solvency_response:
                std::sync::Arc<std::sync::Mutex<crate::proto::admin::GetSolvencyResponse>>,
        }

        impl tonic::server::NamedService for ReadMock {
            const NAME: &'static str = "serialmint.admin.v1.AdminService";
        }

        impl tower::Service<tonic::codegen::http::Request<tonic::body::Body>> for ReadMock {
            type Response = tonic::codegen::http::Response<tonic::body::Body>;
            type Error = std::convert::Infallible;
            type Future = std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
            >;

            fn poll_ready(
                &mut self,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Result<(), Self::Error>> {
                std::task::Poll::Ready(Ok(()))
            }

            fn call(
                &mut self,
                req: tonic::codegen::http::Request<tonic::body::Body>,
            ) -> Self::Future {
                let captured = std::sync::Arc::clone(&self.captured_cursors);
                let solvency = std::sync::Arc::clone(&self.solvency_response);
                Box::pin(async move {
                    let path = req.uri().path().to_owned();
                    let body_bytes =
                        axum::body::to_bytes(axum::body::Body::new(req.into_body()), 64 * 1024)
                            .await
                            .unwrap();
                    let payload = if body_bytes.len() >= 5 { &body_bytes[5..] } else { &[] };
                    let reply_bytes = match path.as_str() {
                        "/serialmint.admin.v1.AdminService/ListPendingMelts" => {
                            let decoded: crate::proto::admin::ListPendingMeltsRequest =
                                prost::Message::decode(payload).unwrap();
                            captured.lock().unwrap().push(decoded.after);
                            let msg = crate::proto::admin::ListPendingMeltsResponse {
                                melts: Vec::new(),
                                next_after: Some(crate::proto::admin::PendingMeltCursor {
                                    pending_at: Some(prost_types::Timestamp {
                                        seconds: 1_700_000_001,
                                        nanos: 0,
                                    }),
                                    id: 43,
                                }),
                            };
                            prost::Message::encode_to_vec(&msg)
                        },
                        "/serialmint.admin.v1.AdminService/GetSolvency" => {
                            let msg = solvency.lock().unwrap().clone();
                            prost::Message::encode_to_vec(&msg)
                        },
                        other => {
                            return Ok(tonic::Status::unimplemented(other).into_http());
                        },
                    };
                    let mut framed = Vec::with_capacity(5 + reply_bytes.len());
                    framed.push(0);
                    framed.extend_from_slice(
                        &u32::try_from(reply_bytes.len()).unwrap().to_be_bytes(),
                    );
                    framed.extend_from_slice(&reply_bytes);
                    let response = tonic::codegen::http::Response::builder()
                        .status(200)
                        .header("content-type", "application/grpc")
                        .header("grpc-status", "0")
                        .body(tonic::body::Body::new(axum::body::Body::from(framed)))
                        .unwrap();
                    Ok(response)
                })
            }
        }

        let dir = test_directory("read-mock");
        let token_path = dir.join("session.token");
        crate::admin_cli::write_session_token(&token_path, "test-token").unwrap();

        let captured_cursors = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let solvent_report = crate::proto::admin::GetSolvencyResponse {
            channel_balance: Some(
                crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(100),
            ),
            total_outstanding_satoshis: 50,
            total_liabilities_satoshis: Some(50),
            evaluation: Some(crate::proto::admin::SolvencyEvaluation {
                total_reserves_satoshis: 100,
                solvent: true,
                deficit_satoshis: 0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let solvency_response = std::sync::Arc::new(std::sync::Mutex::new(solvent_report.clone()));
        let mock = ReadMock {
            captured_cursors: std::sync::Arc::clone(&captured_cursors),
            solvency_response: std::sync::Arc::clone(&solvency_response),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(mock)
                .serve_with_incoming_shutdown(incoming, async { stopped.await.unwrap() })
                .await
        });

        let endpoint: crate::admin_cli::AdminEndpoint = addr.to_string().parse().unwrap();

        let (out, _, exit) = run_cli_with_exit_code(
            &endpoint,
            &token_path,
            &["melts", "list-pending", "--after", "1700000000:500:42", "--json"],
            "",
        )
        .await
        .unwrap();
        assert_eq!(exit, std::process::ExitCode::SUCCESS);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["next_after"], "1700000001:0:43");
        {
            let captured = captured_cursors.lock().unwrap();
            assert_eq!(captured.len(), 1);
            let cursor = captured[0].as_ref().unwrap();
            assert_eq!(cursor.id, 42);
            let pending_at = cursor.pending_at.as_ref().unwrap();
            assert_eq!((pending_at.seconds, pending_at.nanos), (1_700_000_000, 500));
        }

        let (out, _, exit) =
            run_cli_with_exit_code(&endpoint, &token_path, &["solvency", "--json"], "")
                .await
                .unwrap();
        assert_eq!(exit, std::process::ExitCode::SUCCESS);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["status"], "solvent");

        let mut insolvent_report = solvent_report;
        insolvent_report.channel_balance =
            Some(crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(20));
        insolvent_report.evaluation = Some(crate::proto::admin::SolvencyEvaluation {
            total_reserves_satoshis: 20,
            solvent: false,
            deficit_satoshis: 30,
            ..Default::default()
        });
        *solvency_response.lock().unwrap() = insolvent_report;

        let (out, _, exit) =
            run_cli_with_exit_code(&endpoint, &token_path, &["solvency", "--json"], "")
                .await
                .unwrap();
        assert_eq!(exit, std::process::ExitCode::FAILURE);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["status"], "insolvent");
        assert_eq!(v["deficit_satoshis"], 30);

        shutdown.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn decodes_melt_recovery_and_list_admins_request_bodies() {
        use prost::Message as _;

        let password_proof = crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(
                crate::proto::admin::PasswordProof {
                    password: "step-up-secret".to_owned(),
                    second_factor: None,
                },
            )),
        };
        let passkey_proof = crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Passkey(
                crate::proto::admin::PasskeyAssertion {
                    challenge: vec![1],
                    credential_id: vec![2],
                    authenticator_data: vec![3],
                    client_data_json: vec![4],
                    signature: vec![5],
                    user_handle: None,
                },
            )),
        };

        let reconcile_settle = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 7,
            expected_pay_message_id: 17,
            expected_payment_hash: "aa".repeat(4),
            reason: "verified on LND".to_owned(),
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                    crate::proto::admin::SettleStuckMelt {
                        preimage: "secret-preimage-never-print".to_owned(),
                        fee_paid_satoshis: Some(12),
                    },
                ),
            ),
            proof: Some(password_proof),
        }
        .encode_to_vec();
        let decoded_settle = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &reconcile_settle,
        );
        assert_eq!(
            decoded_settle,
            "melt_quote_id=7 expected_pay_message_id=17 expected_payment_hash=aaaaaaaa \
             resolution=settle fee_paid_satoshis=12 proof=password \
             reason=verified\\u{20}on\\u{20}LND",
        );
        assert!(!decoded_settle.contains("secret-preimage-never-print"));
        assert!(!decoded_settle.contains("step-up-secret"));

        let reconcile_settle_no_fee = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 8,
            expected_pay_message_id: 18,
            expected_payment_hash: "bb".repeat(4),
            reason: "settled".to_owned(),
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                    crate::proto::admin::SettleStuckMelt {
                        preimage: "hidden".to_owned(),
                        fee_paid_satoshis: None,
                    },
                ),
            ),
            proof: None,
        }
        .encode_to_vec();
        let decoded_no_fee = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &reconcile_settle_no_fee,
        );
        assert_eq!(
            decoded_no_fee,
            "melt_quote_id=8 expected_pay_message_id=18 expected_payment_hash=bbbbbbbb \
             resolution=settle reason=settled",
        );
        assert!(!decoded_no_fee.contains("hidden"));

        for (resolution, expected) in [
            (
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(3),
                "resolution=fail_dead_revivals=3",
            ),
            (
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailExpired(()),
                "resolution=fail_expired",
            ),
            (
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
                "resolution=fail_finished",
            ),
        ] {
            let bytes = crate::proto::admin::ReconcileStuckMeltRequest {
                id: 9,
                expected_pay_message_id: 19,
                expected_payment_hash: "cc".repeat(4),
                reason: "checked".to_owned(),
                resolution: Some(resolution),
                proof: Some(passkey_proof.clone()),
            }
            .encode_to_vec();
            assert_eq!(
                crate::admin_cli::decode_request_body(
                    "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
                    &bytes,
                ),
                format!(
                    "melt_quote_id=9 expected_pay_message_id=19 expected_payment_hash=cccccccc \
                     {expected} proof=passkey reason=checked"
                ),
            );
        }

        let list_admins_full = crate::proto::admin::ListAdminsRequest {
            after: Some(12),
            active_only: Some(true),
            redact_personal_data: Some(true),
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListAdmins",
                &list_admins_full,
            ),
            "after=12 active_only=true redact_personal_data=true",
        );
        let list_admins_false = crate::proto::admin::ListAdminsRequest {
            after: None,
            active_only: Some(false),
            redact_personal_data: None,
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListAdmins",
                &list_admins_false,
            ),
            "active_only=false",
        );
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ListAdmins",
                &[],
            ),
            "body_bytes=0",
        );

        for method in [
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            "/serialmint.admin.v1.AdminService/ListAdmins",
            "/serialmint.admin.v1.AdminService/GetSolvency",
            "/serialmint.admin.v1.AdminService/ConfirmTotp",
        ] {
            assert_eq!(
                crate::admin_cli::decode_request_body(method, &[0xff, 0xff, 0xff]),
                "body_bytes=3",
            );
        }
    }

    #[test]
    fn reconcile_summary_reserves_id_for_the_audit_entry() {
        use prost::Message as _;

        let body = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 7,
            expected_pay_message_id: 17,
            reason: "checked\nid=99".to_owned(),
            ..Default::default()
        }
        .encode_to_vec();
        let summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &body,
        );
        assert_eq!(
            summary,
            "melt_quote_id=7 expected_pay_message_id=17 reason=checked\\u{a}id\\u{3d}99",
        );
    }

    #[test]
    fn truncates_long_melt_reasons_cleanly_within_log_summary_limit() {
        use prost::Message as _;

        assert_eq!(
            crate::admin_cli::log_value_bounded("0123456789", 10),
            Some("0123456789".into()),
        );
        assert_eq!(
            crate::admin_cli::log_value_bounded("0123456789a", 10),
            Some("0123456...".into()),
        );
        assert_eq!(crate::admin_cli::log_value_bounded("abc def", 10), Some("abc...".into()));
        assert_eq!(crate::admin_cli::log_value_bounded(" ", 5), Some("...".into()));
        assert_eq!(crate::admin_cli::log_value_bounded("ok", 2), Some("ok".into()));
        assert_eq!(crate::admin_cli::log_value_bounded("abc", 2), None);

        let ascii_bytes = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 42,
            expected_pay_message_id: 99,
            expected_payment_hash: "ab".repeat(32),
            reason: "r".repeat(1024),
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
            ),
            proof: None,
        }
        .encode_to_vec();
        let ascii_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &ascii_bytes,
        );
        assert_eq!(ascii_summary.len(), crate::admin_cli::LOG_SUMMARY_BYTES_MAX);
        assert!(ascii_summary.ends_with("..."), "{ascii_summary}");

        let spaced_reason = "word ".repeat(204) + "tail";
        assert_eq!(spaced_reason.len(), 1024);

        let reconcile_bytes = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 42,
            expected_pay_message_id: 99,
            expected_payment_hash: "ab".repeat(32),
            reason: spaced_reason,
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
            ),
            proof: None,
        }
        .encode_to_vec();
        let reconcile_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &reconcile_bytes,
        );
        assert!(!reconcile_summary.starts_with("body_bytes="), "{reconcile_summary}");
        assert!(reconcile_summary.len() <= crate::admin_cli::LOG_SUMMARY_BYTES_MAX);
        assert!(reconcile_summary.ends_with("..."), "{reconcile_summary}");
        let reason_part = reconcile_summary
            .split(" reason=")
            .nth(1)
            .expect("reason field present")
            .strip_suffix("...")
            .expect("ellipsis suffix");
        assert!(
            !reason_part.ends_with('\\') && !reason_part.contains("\\u{20..."),
            "{reconcile_summary}",
        );
        assert_eq!(
            reason_part.matches("\\u{").count(),
            reason_part.matches('}').count(),
            "{reconcile_summary}",
        );

        let utf8_reason = "é".repeat(512);
        assert_eq!(utf8_reason.len(), 1024);
        let utf8_bytes = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 42,
            expected_pay_message_id: 99,
            expected_payment_hash: "ef".repeat(32),
            reason: utf8_reason,
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailExpired(()),
            ),
            proof: None,
        }
        .encode_to_vec();
        let utf8_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &utf8_bytes,
        );
        assert!(utf8_summary.len() <= crate::admin_cli::LOG_SUMMARY_BYTES_MAX);
        assert!(utf8_summary.ends_with("..."), "{utf8_summary}");
        let utf8_part = utf8_summary
            .split(" reason=")
            .nth(1)
            .expect("reason field present")
            .strip_suffix("...")
            .expect("ellipsis suffix");
        assert_eq!(
            utf8_part.matches("\\u{e9}").count(),
            utf8_part.matches("\\u{").count(),
            "{utf8_summary}",
        );

        let oversized_structured = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 1,
            expected_pay_message_id: 2,
            expected_payment_hash: "a".repeat(crate::admin_cli::LOG_SUMMARY_BYTES_MAX),
            reason: "short".to_owned(),
            resolution: None,
            proof: None,
        }
        .encode_to_vec();
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
                &oversized_structured,
            ),
            format!("body_bytes={}", oversized_structured.len()),
        );

        let tight_prefix = "melt_quote_id=1 expected_pay_message_id=2 expected_payment_hash=";
        let tight_hash_len = crate::admin_cli::LOG_SUMMARY_BYTES_MAX - tight_prefix.len() - 4;
        let tight_structured = crate::proto::admin::ReconcileStuckMeltRequest {
            id: 1,
            expected_pay_message_id: 2,
            expected_payment_hash: "a".repeat(tight_hash_len),
            reason: "short".to_owned(),
            resolution: None,
            proof: None,
        }
        .encode_to_vec();
        let tight_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
            &tight_structured,
        );
        assert_eq!(tight_summary, format!("{tight_prefix}{}", "a".repeat(tight_hash_len)));
    }

    #[test]
    fn controls_cli_parses_formats_and_decodes_audit_log() {
        assert_eq!(
            parse_authenticated(&["controls", "get"]),
            crate::admin_cli::Action::ControlsGet { json: false },
        );
        assert_eq!(
            parse_authenticated(&["controls", "get", "--json"]),
            crate::admin_cli::Action::ControlsGet { json: true },
        );
        assert_eq!(
            parse_authenticated(&[
                "controls",
                "set",
                "--mint-disabled",
                "true",
                "--melt-disabled",
                "false",
                "--motd",
                "Maintenance window",
            ]),
            crate::admin_cli::Action::ControlsSet {
                update: features::operational_controls::Update::new(
                    Some(true),
                    Some(false),
                    features::operational_controls::MotdUpdate::Set(
                        "Maintenance window".parse().unwrap(),
                    ),
                )
                .unwrap(),
                yes: false,
                json: false,
            },
        );
        assert_eq!(
            parse_authenticated(&["controls", "set", "--clear-motd", "--json"]),
            crate::admin_cli::Action::ControlsSet {
                update: features::operational_controls::Update::new(
                    None,
                    None,
                    features::operational_controls::MotdUpdate::Clear,
                )
                .unwrap(),
                yes: false,
                json: true,
            },
        );
        assert_eq!(
            parse_authenticated(&["controls", "set", "--mint-disabled", "true"]),
            crate::admin_cli::Action::ControlsSet {
                update: features::operational_controls::Update::new(
                    Some(true),
                    None,
                    features::operational_controls::MotdUpdate::Keep,
                )
                .unwrap(),
                yes: false,
                json: false,
            },
        );
        assert_eq!(
            parse_authenticated(&["controls", "set", "--melt-disabled", "false"]),
            crate::admin_cli::Action::ControlsSet {
                update: features::operational_controls::Update::new(
                    None,
                    Some(false),
                    features::operational_controls::MotdUpdate::Keep,
                )
                .unwrap(),
                yes: false,
                json: false,
            },
        );
        for bare in [&["--mint-disabled", "true"][..], &["--clear-motd"][..]] {
            let args = [&["controls", "set"][..], bare, &["--yes"][..]].concat();
            let crate::admin_cli::Action::ControlsSet { yes, json, .. } =
                parse_authenticated(&args)
            else {
                panic!("{args:?} is not controls set");
            };
            assert!(yes, "{args:?}");
            assert!(!json, "{args:?}");
        }
        for bad in [
            &["controls"][..],
            &["controls", "set"][..],
            &["controls", "set", "--yes"][..],
            &["controls", "set", "--mint-disabled", "true", "--yes", "--yes"][..],
            &["controls", "set", "--motd", "hi", "--clear-motd"][..],
            &["controls", "set", "--mint-disabled", "yes"][..],
            &["controls", "get", "extra"][..],
        ] {
            assert!(crate::admin_cli::parse(&words(bad)).is_err(), "{bad:?}");
        }
        let escaped_err =
            crate::admin_cli::parse(&words(&["controls", "set", "bad\x1barg"])).unwrap_err();
        assert!(!escaped_err.contains('\x1b'), "{escaped_err:?}");

        let mut plain = Vec::new();
        let get_response = crate::proto::admin::GetControlsResponse {
            mint_disabled: true,
            melt_disabled: false,
            motd: Some("Paused".to_owned()),
            last_change: Some(crate::proto::admin::OperationalControlsChange {
                at: Some(prost_types::Timestamp { seconds: 1_700_000_000, nanos: 0 }),
                by_public_id: "01900000-0000-7000-8000-000000000000".to_owned(),
            }),
            limits: None,
            effective_motd: Some("Paused".to_owned()),
            configured_motd: None,
        };
        crate::admin_cli::write_operational_controls(&mut plain, &get_response, false).unwrap();
        let plain = String::from_utf8(plain).unwrap();
        assert!(plain.contains("mint_disabled: true"), "{plain}");
        assert!(plain.contains("melt_disabled: false"), "{plain}");
        assert!(plain.contains("\nmotd: Paused\neffective_motd: Paused\n"), "{plain}");
        assert!(plain.contains("changed_by: 01900000-0000-7000-8000-000000000000"), "{plain}");

        let mut json_out = Vec::new();
        crate::admin_cli::write_operational_controls(&mut json_out, &get_response, true).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(parsed["mint_disabled"], true);
        assert_eq!(parsed["melt_disabled"], false);
        assert_eq!(parsed["motd"], "Paused");
        assert_eq!(parsed["effective_motd"], "Paused");
        assert_eq!(parsed["last_change"]["by_public_id"], "01900000-0000-7000-8000-000000000000");

        let mut set_plain = Vec::new();
        let mut set_response = crate::proto::admin::SetControlsResponse {
            mint_disabled: false,
            melt_disabled: true,
            motd: None,
            effective_motd: Some("Welcome".to_owned()),
        };
        crate::admin_cli::write_set_controls(&mut set_plain, &set_response, false).unwrap();
        let set_plain = String::from_utf8(set_plain).unwrap();
        assert!(set_plain.contains("mint_disabled: false"), "{set_plain}");
        assert!(set_plain.contains("melt_disabled: true"), "{set_plain}");
        let from_environment = "\nmotd: <none>\neffective_motd: Welcome (from MINT_MOTD)\n";
        assert!(set_plain.contains(from_environment), "{set_plain}");

        let mut set_json = Vec::new();
        crate::admin_cli::write_set_controls(&mut set_json, &set_response, true).unwrap();
        let parsed_set: serde_json::Value = serde_json::from_slice(&set_json).unwrap();
        assert_eq!(parsed_set["mint_disabled"], false);
        assert_eq!(parsed_set["melt_disabled"], true);
        assert!(parsed_set["motd"].is_null());
        assert_eq!(parsed_set["effective_motd"], "Welcome");

        set_response.effective_motd = None;
        let mut set_plain = Vec::new();
        crate::admin_cli::write_set_controls(&mut set_plain, &set_response, false).unwrap();
        let set_plain = String::from_utf8(set_plain).unwrap();
        assert!(set_plain.contains("\nmotd: <none>\neffective_motd: <none>\n"), "{set_plain}");

        set_response.motd = Some("Paused".to_owned());
        let mut from_older_server = Vec::new();
        crate::admin_cli::write_set_controls(&mut from_older_server, &set_response, false).unwrap();
        let from_older_server = String::from_utf8(from_older_server).unwrap();
        let overridden = "\nmotd: Paused\neffective_motd: Paused\n";
        assert!(from_older_server.contains(overridden), "{from_older_server}");

        let older_get_response =
            crate::proto::admin::GetControlsResponse { effective_motd: None, ..get_response };
        let mut from_older_server = Vec::new();
        crate::admin_cli::write_operational_controls(
            &mut from_older_server,
            &older_get_response,
            true,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&from_older_server).unwrap();
        assert_eq!(parsed["effective_motd"], "Paused");

        let clear_motd = crate::proto::admin::set_controls_request::MotdUpdate::Clear(());
        let body = prost::Message::encode_to_vec(&crate::proto::admin::SetControlsRequest {
            mint_disabled: Some(true),
            melt_disabled: None,
            motd_update: Some(clear_motd),
            proof: None,
        });
        assert_eq!(
            crate::admin_cli::decode_request_body(
                "/serialmint.admin.v1.AdminService/SetControls",
                &body,
            ),
            "mint_disabled=true motd=clear",
        );

        let long_motd = "m".repeat(features::info::MOTD_BYTES_MAX);
        let long_body = prost::Message::encode_to_vec(&crate::proto::admin::SetControlsRequest {
            mint_disabled: Some(true),
            melt_disabled: Some(true),
            motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                long_motd,
            )),
            proof: None,
        });
        let long_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/SetControls",
            &long_body,
        );
        assert!(long_summary.starts_with("mint_disabled=true melt_disabled=true motd="));
        assert!(long_summary.ends_with("..."), "{long_summary}");
        assert!(long_summary.len() <= crate::admin_cli::LOG_SUMMARY_BYTES_MAX);

        let spaced_body = prost::Message::encode_to_vec(&crate::proto::admin::SetControlsRequest {
            mint_disabled: None,
            melt_disabled: None,
            motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Set(
                "pause x=1".to_owned(),
            )),
            proof: None,
        });
        let spaced_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/SetControls",
            &spaced_body,
        );
        assert_eq!(spaced_summary, "motd=pause\\u{20}x\\u{3d}1");
    }

    #[test]
    fn solvency_shows_the_paying_account_and_the_liabilities_cap() {
        type PayingAccount = crate::proto::admin::get_solvency_response::PayingAccount;
        for (account, text, json) in [
            (
                PayingAccount::PayingAccountUnset(()),
                "paying_account: unset\n",
                serde_json::json!({ "status": "unset", "satoshis": null }),
            ),
            (
                PayingAccount::PayingAccountUnavailable(()),
                "paying_account: unavailable\n",
                serde_json::json!({ "status": "unavailable", "satoshis": null }),
            ),
            (
                PayingAccount::PayingAccountSatoshis(9),
                "paying_account: 9 sat\n",
                serde_json::json!({ "status": "available", "satoshis": 9 }),
            ),
        ] {
            let response = crate::proto::admin::GetSolvencyResponse {
                channel_balance: Some(
                    crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(()),
                ),
                total_liabilities_satoshis: Some(0),
                paying_account: Some(account),
                liabilities_max_satoshis: Some(5_000),
                ..crate::proto::admin::GetSolvencyResponse::default()
            };
            let mut out = Vec::new();
            let exit = crate::admin_cli::write_solvency(&mut out, &response, false).unwrap();
            assert_eq!(exit, std::process::ExitCode::FAILURE);
            let shown = String::from_utf8(out).unwrap();
            assert!(shown.contains(text), "{shown}");
            assert!(shown.contains("liabilities_max: 5000 sat\n"), "{shown}");
            let mut out = Vec::new();
            let exit = crate::admin_cli::write_solvency(&mut out, &response, true).unwrap();
            assert_eq!(exit, std::process::ExitCode::FAILURE);
            let shown: serde_json::Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(shown["paying_account"], json);
            assert_eq!(shown["liabilities_max_satoshis"], 5_000);
        }
    }

    #[test]
    fn controls_show_the_limits_the_mint_runs_with() {
        let limits = crate::proto::admin::OperationalLimits {
            mint_min_satoshis: 1,
            mint_max_satoshis: 1_000,
            mint_quote_life: Some(prost_types::Duration { seconds: 600, nanos: 0 }),
            melt_min_satoshis: 2,
            melt_max_satoshis: 2_000,
            melt_quote_life: Some(prost_types::Duration { seconds: 60, nanos: 0 }),
            liabilities_max_satoshis: Some(5_000),
        };
        let mut response = crate::proto::admin::GetControlsResponse {
            limits: Some(limits),
            ..crate::proto::admin::GetControlsResponse::default()
        };
        let shown = |response: &_, json| {
            let mut out = Vec::new();
            crate::admin_cli::write_operational_controls(&mut out, response, json).unwrap();
            String::from_utf8(out).unwrap()
        };

        let text = shown(&response, false);
        assert!(text.contains("mint_limits: min=1 sat max=1000 sat quote_life=600"), "{text}");
        assert!(text.contains("melt_limits: min=2 sat max=2000 sat quote_life=60"), "{text}");
        assert!(text.contains("liabilities_max: 5000 sat\n"), "{text}");
        let json: serde_json::Value = serde_json::from_str(&shown(&response, true)).unwrap();
        assert_eq!(
            json["limits"],
            serde_json::json!({
                "mint_min_satoshis": 1,
                "mint_max_satoshis": 1_000,
                "mint_quote_life_seconds": 600,
                "melt_min_satoshis": 2,
                "melt_max_satoshis": 2_000,
                "melt_quote_life_seconds": 60,
                "liabilities_max_satoshis": 5_000,
            })
        );

        response.limits = Some(crate::proto::admin::OperationalLimits::default());
        let text = shown(&response, false);
        assert!(text.contains("liabilities_max: <none>\n"), "{text}");
    }

    #[test]
    fn activity_is_one_line_a_day_then_the_errors_or_one_json_object() {
        let day = crate::proto::admin::ActivityDay {
            start: Some(prost_types::Timestamp { seconds: 1_782_172_800, nanos: 0 }),
            mints: 1,
            minted_satoshis: 20,
            melts: 3,
            melted_satoshis: 40,
            melt_fees_satoshis: 5,
        };
        let errors = crate::proto::admin::ActivityErrors {
            failed_cron_runs: 6,
            dead_messages: 7,
            unavailable_payments: 8,
        };
        let activity = |days, errors| crate::proto::admin::GetActivityResponse { days, errors };
        let one = activity(vec![day], Some(errors));

        let mut out = Vec::new();
        crate::admin_cli::write_activity(&mut out, &one, false).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "day=2026-06-23 mints=1 minted=20 melts=3 melted=40 melt_fees=5\n\
             failed_cron_runs_24h: 6\ndead_messages: 7\nunavailable_payments_24h: 8\n",
        );
        let mut out = Vec::new();
        crate::admin_cli::write_activity(&mut out, &one, true).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "days": [{
                    "start": "2026-06-23T00:00:00Z",
                    "mints": 1,
                    "minted_satoshis": 20,
                    "melts": 3,
                    "melted_satoshis": 40,
                    "melt_fees_satoshis": 5,
                }],
                "errors": {
                    "failed_cron_runs": 6,
                    "dead_messages": 7,
                    "unavailable_payments": 8,
                },
            })
        );

        let mut out = Vec::new();
        let full = activity(vec![day; 30], Some(errors));
        crate::admin_cli::write_activity(&mut out, &full, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap().matches("day=").count(), 30);
        for refused in [activity(vec![day; 31], Some(errors)), activity(vec![day], None)] {
            let mut out = Vec::new();
            crate::admin_cli::write_activity(&mut out, &refused, false).unwrap_err();
            assert_eq!(out, b"");
        }
        assert_eq!(
            authenticated(parse_request(&["activity", "--json"]).operation),
            crate::admin_cli::Action::Activity { json: true }
        );
        crate::admin_cli::parse(&words(&["activity", "extra"])).unwrap_err();
    }

    #[test]
    fn controls_set_stops_only_what_is_enabled_now_or_may_be() {
        let controls = |mint_disabled, melt_disabled| crate::proto::admin::GetControlsResponse {
            mint_disabled,
            melt_disabled,
            motd: None,
            last_change: None,
            limits: None,
            effective_motd: None,
            configured_motd: None,
        };
        let mint = Some("minting (new mint quotes)");
        let melt = Some("melting (new melt quotes and new melts)");
        let both = Some("minting (new mint quotes) and melting (new melt quotes and new melts)");
        for (mint_disabled, melt_disabled, current, expected) in [
            (Some(true), Some(true), Some(controls(false, false)), both),
            (Some(true), Some(true), Some(controls(true, false)), melt),
            (Some(true), Some(true), Some(controls(false, true)), mint),
            (Some(true), Some(true), Some(controls(true, true)), None),
            (Some(true), Some(false), Some(controls(false, false)), mint),
            (Some(false), Some(true), Some(controls(false, false)), melt),
            (Some(false), Some(false), Some(controls(false, false)), None),
            (None, None, Some(controls(false, false)), None),
            (Some(true), None, None, mint),
            (None, Some(true), None, melt),
            (Some(false), Some(false), None, None),
        ] {
            let update = features::operational_controls::Update::new(
                mint_disabled,
                melt_disabled,
                features::operational_controls::MotdUpdate::Clear,
            )
            .unwrap();
            assert_eq!(
                crate::admin_cli::controls_stop(&update, current.as_ref()),
                expected,
                "{update:?}, expected {expected:?}",
            );
        }
    }

    #[test]
    fn requested_controls_show_the_endpoint_and_only_what_was_asked_for() {
        let endpoint: crate::admin_cli::AdminEndpoint =
            "https://mint.example:9443".parse().unwrap();
        let set =
            |motd: &str| features::operational_controls::MotdUpdate::Set(motd.parse().unwrap());
        for (mint_disabled, melt_disabled, motd, expected) in [
            (
                Some(true),
                None,
                features::operational_controls::MotdUpdate::Keep,
                "  mint_disabled: true\n",
            ),
            (
                Some(false),
                Some(true),
                features::operational_controls::MotdUpdate::Clear,
                "  mint_disabled: false\n  melt_disabled: true\n  motd: <none>\n",
            ),
            (
                None,
                Some(true),
                set("Paused\n  melt_disabled: false\u{202e}"),
                "  melt_disabled: true\n  motd: Paused\\n  melt_disabled: false\\u{202e}\n",
            ),
        ] {
            let update =
                features::operational_controls::Update::new(mint_disabled, melt_disabled, motd)
                    .unwrap();
            let mut out = Vec::new();
            let changes = crate::admin_cli::controls_changes(&update);
            crate::admin_cli::write_requested_changes(&mut out, &endpoint, &changes).unwrap();
            assert_eq!(
                String::from_utf8(out).unwrap(),
                format!("Requested changes at https://mint.example:9443/\n{expected}"),
            );
        }
    }

    #[tokio::test]
    async fn remote_confirmations_show_endpoint_escaped_summary_and_plain_melt_state() {
        let dir = test_directory("remote-confirmations");
        let token_path = dir.join("session.token");
        crate::admin_cli::write_session_token(&token_path, "test-token").unwrap();
        let mock = MockAdminGrpc::default();
        let mutations = std::sync::Arc::clone(&mock.mutations);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint: crate::admin_cli::AdminEndpoint =
            listener.local_addr().unwrap().to_string().parse().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(mock)
                .serve_with_incoming_shutdown(incoming, async { stopped.await.unwrap() })
                .await
        });

        let header = format!("Requested changes at {endpoint}\n");
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x42; 32]);
        let hash = preimage.payment_hash().to_hex();
        let settle_input = format!("yes\n{}\npw\n\n", preimage.to_hex());
        let bad_replies = ["no\n", "\n", "y\n", "YES\n"];

        let mut escaped_cron = Vec::new();
        crate::admin_cli::write_requested_changes(
            &mut escaped_cron,
            &endpoint,
            &[("cron", "cron\n\x1b[31m\u{202e}fake".to_owned()), ("enabled", "false".to_owned())],
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(escaped_cron).unwrap(),
            format!("{header}  cron: cron\\n\\u{{1b}}[31m\\u{{202e}}fake\n  enabled: false\n"),
        );

        let cron_args = ["crons", "disable", "settle-pending-melts"];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &cron_args, bad).await.unwrap_err();
            assert_eq!(err, "cron disable aborted", "{bad:?}");
        }
        let (_, prompt) = run_cli(&endpoint, &token_path, &cron_args, "yes\n").await.unwrap();
        assert_eq!(
            prompt,
            format!(
                "{header}  cron: settle-pending-melts\n  enabled: false\n\
                 Disable this scheduled cron? Future runs will stop until re-enabled. \
                 Type yes to confirm: "
            ),
        );

        let token_id = "01955555-5555-7555-8555-555555555555";
        let revoke_args = ["mcp-tokens", "revoke", token_id];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &revoke_args, bad).await.unwrap_err();
            assert_eq!(err, "MCP token revocation aborted", "{bad:?}");
        }
        let (_, prompt) = run_cli(&endpoint, &token_path, &revoke_args, "yes\n").await.unwrap();
        assert_eq!(
            prompt,
            format!(
                "{header}  public_id: {token_id}\n  action: revoke MCP token\n\
                 Whatever uses this token is refused from its next request on, and this can't be \
                 undone. Type yes to confirm: "
            ),
        );

        let rotate_args = [
            "keysets",
            "rotate",
            "--expected-active-keyset-id",
            ACTIVE_KEYSET_ID,
            "--input-fee",
            "75",
        ];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &rotate_args, bad).await.unwrap_err();
            assert_eq!(err, "keyset rotation aborted", "{bad:?}");
        }
        let (_, prompt) =
            run_cli(&endpoint, &token_path, &rotate_args, "yes\npw\n\n").await.unwrap();
        assert!(
            prompt.starts_with(&format!(
                "{header}  active_keyset_id: {ACTIVE_KEYSET_ID}\n  new_input_fee_ppk: 75\n\
                 Rotate the active sat keyset? Type yes to confirm: "
            )),
            "{prompt}",
        );

        let melt_reason = "checked\nLND\u{202e}ok";
        let melt_dead_3 = [
            "melts",
            "reconcile",
            "--id",
            "7",
            "--pay-message-id",
            "8",
            "--payment-hash",
            &hash,
            "--fail",
            "dead:3",
            "--reason",
            melt_reason,
        ];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &melt_dead_3, bad).await.unwrap_err();
            assert_eq!(err, "melt reconciliation aborted", "{bad:?}");
        }
        let (_, prompt) =
            run_cli(&endpoint, &token_path, &melt_dead_3, "yes\npw\n\n").await.unwrap();
        assert!(
            prompt.starts_with(&format!(
                "{header}  melt_quote_id: 7\n  pay_message_id: 8\n  payment_hash: {hash}\n  \
                 resolution: failed (unlock proofs, dead after 3 revivals)\n  \
                 reason: checked\\nLND\\u{{202e}}ok\n\
                 Reconcile this stuck melt? Type yes to confirm: "
            )),
            "{prompt}",
        );
        assert!(!prompt.contains("Dead {"), "{prompt}");
        assert!(!prompt.contains("\"checked"), "{prompt}");

        for (flag_args, expected_resolution, input) in [
            (
                vec!["--fail", "dead:1", "--reason", "one"],
                "failed (unlock proofs, dead after 1 revival)",
                "yes\npw\n\n",
            ),
            (
                vec!["--fail", "expired", "--reason", "exp"],
                "failed (unlock proofs, expired)",
                "yes\npw\n\n",
            ),
            (
                vec!["--fail", "finished", "--reason", "fin"],
                "failed (unlock proofs, finished)",
                "yes\npw\n\n",
            ),
            (
                vec!["--settle", "--fee-paid", "1", "--reason", "paid"],
                "settled (fee_paid=1 sats)",
                settle_input.as_str(),
            ),
        ] {
            let mut args = vec![
                "melts",
                "reconcile",
                "--id",
                "7",
                "--pay-message-id",
                "8",
                "--payment-hash",
                &hash,
            ];
            args.extend(flag_args);
            let (_, prompt) = run_cli(&endpoint, &token_path, &args, input).await.unwrap();
            assert!(prompt.starts_with(&header), "{prompt}");
            assert!(prompt.contains(&format!("  resolution: {expected_resolution}\n")), "{prompt}");
        }

        let revive_args = ["messages", "revive", "42"];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &revive_args, bad).await.unwrap_err();
            assert_eq!(err, "message revival aborted", "{bad:?}");
        }
        let (_, prompt) = run_cli(&endpoint, &token_path, &revive_args, "yes\n").await.unwrap();
        assert_eq!(
            prompt,
            format!(
                "{header}  message_id: 42\n  action: revive dead outbox message\n\
                 Revival can dispatch another Lightning payment attempt. Type yes to confirm: "
            ),
        );

        let dismiss_reason = "OPS-42\n\u{202e}drop";
        let dismiss_args = ["messages", "dismiss", "42", "--reason", dismiss_reason];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &dismiss_args, bad).await.unwrap_err();
            assert_eq!(err, "message dismissal aborted", "{bad:?}");
        }
        let (_, prompt) = run_cli(&endpoint, &token_path, &dismiss_args, "yes\n").await.unwrap();
        assert_eq!(
            prompt,
            format!(
                "{header}  message_id: 42\n  action: dismiss dead outbox message\n  \
                 reason: OPS-42\\n\\u{{202e}}drop\n\
                 This permanently deletes the message. Type yes to confirm: "
            ),
        );

        let controls_args =
            ["controls", "set", "--mint-disabled", "true", "--motd", "Paused\n\u{202e}ok"];
        for bad in bad_replies {
            let err = run_cli(&endpoint, &token_path, &controls_args, bad).await.unwrap_err();
            assert_eq!(err, "controls set: aborted; nothing was changed", "{bad:?}");
        }
        let (_, prompt) =
            run_cli(&endpoint, &token_path, &controls_args, "yes\npw\n\n").await.unwrap();
        assert!(
            prompt.starts_with(&format!(
                "{header}  mint_disabled: true\n  motd: Paused\\n\\u{{202e}}ok\n\
                 This will immediately stop minting (new mint quotes) for the whole mint. \
                 Type yes to confirm: "
            )),
            "{prompt}",
        );

        assert_eq!(mutations.lock().unwrap().len(), 11);
        shutdown.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn permissions_validates_uuidv7_normalizes_methods_and_distinguishes_self_service() {
        let uid = "01955555-5555-7555-8555-555555555555";
        let uid_v7 =
            database::types::Uuidv7::try_from(uuid::Uuid::try_parse(uid).unwrap()).unwrap();
        let uuidv4 = "550e8400-e29b-41d4-a716-446655440000";

        for bad_uid in ["not-a-uuid", uuidv4, ""] {
            let list_err =
                crate::admin_cli::parse(&words(&["permissions", "list", bad_uid])).unwrap_err();
            assert!(list_err.contains("public_id"), "{bad_uid}: {list_err}");

            let grant_err =
                crate::admin_cli::parse(&words(&["permissions", "grant", bad_uid, "ListKeysets"]))
                    .unwrap_err();
            assert!(grant_err.contains("public_id"), "{bad_uid}: {grant_err}");

            let revoke_err =
                crate::admin_cli::parse(&words(&["permissions", "revoke", bad_uid, "ListKeysets"]))
                    .unwrap_err();
            assert!(revoke_err.contains("public_id"), "{bad_uid}: {revoke_err}");
        }

        for rpc in features::admin_permissions::Rpc::ALL {
            let short_name = rpc.name();
            let full_path = format!("/{}/{short_name}", database::queries::admin_logs::SERVICE);
            match features::admin_permissions::Permission::from_rpc(rpc) {
                Some(expected) => {
                    assert_eq!(expected.path(), full_path);
                    for input in [short_name, full_path.as_str()] {
                        assert_eq!(
                            parse_authenticated(&["permissions", "grant", uid, input]),
                            crate::admin_cli::Action::PermissionsGrant {
                                public_id: uid_v7,
                                method: expected,
                                expires_at: None,
                                json: false,
                            },
                        );
                        assert_eq!(
                            parse_authenticated(&["permissions", "revoke", uid, input]),
                            crate::admin_cli::Action::PermissionsRevoke {
                                public_id: uid_v7,
                                method: expected,
                                json: false,
                            },
                        );
                    }
                },
                None => {
                    for input in [short_name, full_path.as_str()] {
                        for sub in ["grant", "revoke"] {
                            let err =
                                crate::admin_cli::parse(&words(&["permissions", sub, uid, input]))
                                    .unwrap_err();
                            assert!(err.contains("self-service RPC"), "{sub} {input}: {err}");
                            assert!(
                                err.contains("serialmint admin permissions methods"),
                                "{sub} {input}: {err}",
                            );
                        }
                    }
                },
            }
        }

        for unknown in [
            "ListKeyset",
            "",
            "/serialmint.admin.v1.AdminService/ListKeyset",
            "/cashu_mint.admin.v1.AdminService/ListKeysets",
            "/other.Service/ListKeysets",
        ] {
            for sub in ["grant", "revoke"] {
                let err = crate::admin_cli::parse(&words(&["permissions", sub, uid, unknown]))
                    .unwrap_err();
                assert!(err.contains("unknown permission method"), "{sub} {unknown}: {err}");
                assert!(
                    err.contains("serialmint admin permissions methods"),
                    "{sub} {unknown}: {err}",
                );
            }
        }

        let escaped_err =
            crate::admin_cli::parse(&words(&["permissions", "grant", uid, "Bad\x1b[2J"]))
                .unwrap_err();
        assert!(!escaped_err.contains('\x1b'), "{escaped_err:?}");

        assert_eq!(
            crate::admin_cli::parse(&words(&["permissions", "methods"])),
            Ok(crate::admin_cli::Parsed::PermissionsMethods),
        );
        for remote in [
            ["--endpoint", "https://localhost:9000"],
            ["--session-file", "/tmp/session.token"],
            ["--ca-cert", "/tmp/ca.pem"],
        ] {
            let methods = ["permissions", "methods"];
            for args in [[remote, methods].concat(), [methods, remote].concat()] {
                assert_eq!(
                    crate::admin_cli::parse(&words(&args)).unwrap_err(),
                    refusal(
                        "permissions methods",
                        &format!(
                            "offline commands do not accept remote gRPC flags like {}",
                            remote[0],
                        ),
                        "permissions methods",
                    ),
                );
                assert_eq!(
                    crate::admin_cli::parse(&words(&[&args[..], &["--help"]].concat())),
                    Ok(crate::admin_cli::Parsed::Help(
                        crate::commands::HelpTopic::AdminPermissionsMethods,
                    )),
                );
            }
        }
        for flag in ["-h", "--help"] {
            assert_eq!(
                crate::admin_cli::parse(&words(&["permissions", "methods", flag])),
                Ok(crate::admin_cli::Parsed::Help(
                    crate::commands::HelpTopic::AdminPermissionsMethods,
                )),
            );
        }
        assert!(crate::admin_cli::parse(&words(&["permissions", "methods", "extra"])).is_err());
    }

    #[test]
    fn mcp_calls_list_parses_flags_and_rejects_invalid_combinations() {
        let uid = "01955555-5555-7555-8555-555555555555";
        let uid_v7 =
            database::types::Uuidv7::try_from(uuid::Uuid::try_parse(uid).unwrap()).unwrap();

        assert_eq!(
            crate::admin_cli::parse(&words(&["mcp-calls", "--help"])),
            Ok(crate::admin_cli::Parsed::Help(crate::commands::HelpTopic::AdminMcpCalls)),
        );
        assert_eq!(
            crate::admin_cli::parse(&words(&["mcp-calls", "list", "--help"])),
            Ok(crate::admin_cli::Parsed::Help(crate::commands::HelpTopic::AdminMcpCallsList)),
        );

        let parsed = parse_authenticated(&[
            "mcp-calls",
            "list",
            "--token-id",
            uid,
            "--tool",
            "get_solvency",
            "--tool",
            "get_controls",
            "--outcome",
            "forbidden",
            "--outcome",
            "failed",
            "--since",
            "2026-01-01T00:00:00Z",
            "--until",
            "2026-01-02T00:00:00Z",
            "--before",
            "99",
            "--order",
            "desc",
            "--page-size",
            "25",
            "--json",
        ]);
        assert_eq!(
            parsed,
            crate::admin_cli::Action::McpCallsList(Box::new(crate::admin_cli::McpCallsList {
                order: database::queries::mcp_calls::Order::Desc {
                    before: Some(database::types::McpCallId::from_positive(99).unwrap()),
                },
                page_size: Some(database::queries::admin_logs::PageSize::new(25).unwrap()),
                token_id: Some(uid_v7),
                tools: vec![
                    database::queries::mcp_calls::ToolName::parse("get_solvency").unwrap(),
                    database::queries::mcp_calls::ToolName::parse("get_controls").unwrap(),
                ],
                outcomes: vec![
                    database::queries::mcp_calls::Outcome::Forbidden,
                    database::queries::mcp_calls::Outcome::Failed,
                ],
                since: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                until: Some(prost_types::Timestamp { seconds: 1_767_312_000, nanos: 0 }),
                json: true,
            })),
        );

        let default_order = parse_authenticated(&["mcp-calls", "list", "--after", "7"]);
        assert_eq!(
            default_order,
            crate::admin_cli::Action::McpCallsList(Box::new(crate::admin_cli::McpCallsList {
                order: database::queries::mcp_calls::Order::Asc {
                    after: Some(database::types::McpCallId::from_positive(7).unwrap()),
                },
                page_size: None,
                token_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                since: None,
                until: None,
                json: false,
            })),
        );

        let default_desc = parse_authenticated(&["mcp-calls", "list"]);
        assert_eq!(
            default_desc,
            crate::admin_cli::Action::McpCallsList(Box::new(crate::admin_cli::McpCallsList {
                order: database::queries::mcp_calls::Order::Desc { before: None },
                page_size: None,
                token_id: None,
                tools: Vec::new(),
                outcomes: Vec::new(),
                since: None,
                until: None,
                json: false,
            })),
        );

        let asc_explicit = parse_authenticated(&[
            "mcp-calls",
            "list",
            "--order",
            "asc",
            "--after",
            "3",
            "--outcome",
            "answered",
            "--outcome",
            " invalid-arguments ",
            "--outcome",
            "Refused",
            "--since",
            "2026-01-01T00:00:00Z",
            "--until",
            "2026-01-01T00:00:00Z",
        ]);
        assert_eq!(
            asc_explicit,
            crate::admin_cli::Action::McpCallsList(Box::new(crate::admin_cli::McpCallsList {
                order: database::queries::mcp_calls::Order::Asc {
                    after: Some(database::types::McpCallId::from_positive(3).unwrap()),
                },
                page_size: None,
                token_id: None,
                tools: Vec::new(),
                outcomes: vec![
                    database::queries::mcp_calls::Outcome::Answered,
                    database::queries::mcp_calls::Outcome::InvalidArguments,
                    database::queries::mcp_calls::Outcome::Refused,
                ],
                since: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                until: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                json: false,
            })),
        );

        for bad in [
            &["mcp-calls"][..],
            &["mcp-calls", "list", "--after", "0"][..],
            &["mcp-calls", "list", "--before", "0"][..],
            &["mcp-calls", "list", "--after", "1", "--before", "2"][..],
            &["mcp-calls", "list", "--before", "2", "--order", "asc"][..],
            &["mcp-calls", "list", "--after", "2", "--order", "desc"][..],
            &[
                "mcp-calls",
                "list",
                "--since",
                "2026-01-02T00:00:00Z",
                "--until",
                "2026-01-01T00:00:00Z",
            ][..],
            &["mcp-calls", "list", "--token-id", "not-a-uuid"][..],
            &["mcp-calls", "list", "--tool", "bad tool"][..],
            &["mcp-calls", "list", "--outcome", "unknown"][..],
            &["mcp-calls", "list", "--page-size", "0"][..],
            &["mcp-calls", "list", "--page-size", "101"][..],
            &["mcp-calls", "list", "--bogus"][..],
            &["mcp-calls", "unknown"][..],
        ] {
            assert!(crate::admin_cli::parse(&words(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn write_mcp_calls_list_formats_text_and_json_including_unanswered() {
        let empty = crate::proto::admin::ListMcpCallsResponse {
            calls: Vec::new(),
            next_after: None,
            next_before: None,
        };
        let mut empty_text = Vec::new();
        crate::admin_cli::write_mcp_calls_list(&mut empty_text, &empty, false).unwrap();
        assert_eq!(String::from_utf8(empty_text).unwrap(), "mcp_calls: none\n");

        let response = crate::proto::admin::ListMcpCallsResponse {
            calls: vec![
                crate::proto::admin::McpCall {
                    id: 10,
                    token_public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                    token_name: "ops".to_owned(),
                    admin_public_id: "01966666-6666-7666-8666-666666666666".to_owned(),
                    tool: "get_solvency".to_owned(),
                    arguments: br#"{"unit":"sat"}"#.to_vec(),
                    commit: Some("deadbeef".to_owned()),
                    trace_id: Some(vec![0xab; 16]),
                    at: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                    outcome: Some(crate::proto::admin::McpCallOutcome {
                        kind: Some(crate::proto::admin::mcp_call_outcome::Kind::Answered(())),
                    }),
                },
                crate::proto::admin::McpCall {
                    id: 9,
                    token_public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                    token_name: "ops".to_owned(),
                    admin_public_id: "01966666-6666-7666-8666-666666666666".to_owned(),
                    tool: "get_controls".to_owned(),
                    arguments: b"{}".to_vec(),
                    commit: None,
                    trace_id: None,
                    at: Some(prost_types::Timestamp { seconds: 1_767_225_590, nanos: 0 }),
                    outcome: None,
                },
            ],
            next_after: None,
            next_before: Some(9),
        };

        let mut text = Vec::new();
        crate::admin_cli::write_mcp_calls_list(&mut text, &response, false).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("id=10 at=2026-01-01T00:00:00Z"), "{text}");
        assert!(text.contains("tool=get_solvency outcome=answered"), "{text}");
        assert!(text.contains("commit=deadbeef"), "{text}");
        assert!(text.contains(&format!("trace={}", "ab".repeat(16))), "{text}");
        assert!(text.contains("arguments={\"unit\":\"sat\"}"), "{text}");
        assert!(text.contains("id=9 "), "{text}");
        assert!(text.contains("outcome=unanswered commit=- trace=- arguments={}"), "{text}");
        assert!(text.contains("next_before: 9\n"), "{text}");

        let mut json_out = Vec::new();
        crate::admin_cli::write_mcp_calls_list(&mut json_out, &response, true).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json_out).unwrap();
        assert_eq!(value["next_before"], 9);
        assert_eq!(value["calls"][0]["outcome"], "answered");
        assert_eq!(value["calls"][0]["arguments"]["unit"], "sat");
        assert_eq!(value["calls"][0]["trace_id"], "ab".repeat(16));
        assert!(value["calls"][1]["outcome"].is_null());
        assert_eq!(value["calls"][1]["arguments"], serde_json::json!({}));

        let binary_and_asc = crate::proto::admin::ListMcpCallsResponse {
            calls: vec![
                crate::proto::admin::McpCall {
                    id: 11,
                    token_public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                    token_name: "ops".to_owned(),
                    admin_public_id: "01966666-6666-7666-8666-666666666666".to_owned(),
                    tool: "get_solvency".to_owned(),
                    arguments: vec![0xff, 0x00],
                    commit: None,
                    trace_id: None,
                    at: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
                    outcome: Some(crate::admin_cli::proto_mcp_call_outcome(
                        database::queries::mcp_calls::Outcome::Failed,
                    )),
                },
                crate::proto::admin::McpCall {
                    id: 12,
                    token_public_id: "01955555-5555-7555-8555-555555555555".to_owned(),
                    token_name: "ops".to_owned(),
                    admin_public_id: "01966666-6666-7666-8666-666666666666".to_owned(),
                    tool: "get_controls".to_owned(),
                    arguments: b"plain text".to_vec(),
                    commit: None,
                    trace_id: None,
                    at: Some(prost_types::Timestamp { seconds: 1_767_225_610, nanos: 0 }),
                    outcome: Some(crate::proto::admin::McpCallOutcome { kind: None }),
                },
            ],
            next_after: Some(12),
            next_before: None,
        };
        let mut asc_text = Vec::new();
        crate::admin_cli::write_mcp_calls_list(&mut asc_text, &binary_and_asc, false).unwrap();
        let asc_text = String::from_utf8(asc_text).unwrap();
        assert!(asc_text.contains("outcome=failed"), "{asc_text}");
        assert!(asc_text.contains("arguments=0xff00"), "{asc_text}");
        assert!(asc_text.contains("outcome=unknown"), "{asc_text}");
        assert!(asc_text.contains("next_after: 12\n"), "{asc_text}");

        let mut asc_json = Vec::new();
        crate::admin_cli::write_mcp_calls_list(&mut asc_json, &binary_and_asc, true).unwrap();
        let asc_value: serde_json::Value = serde_json::from_slice(&asc_json).unwrap();
        assert_eq!(asc_value["next_after"], 12);
        assert_eq!(asc_value["calls"][0]["arguments"], "0xff00");
        assert_eq!(asc_value["calls"][1]["outcome"], "unknown");
        assert_eq!(asc_value["calls"][1]["arguments"], "plain text");

        for outcome in database::queries::mcp_calls::Outcome::ALL {
            let wire = crate::admin_cli::proto_mcp_call_outcome(outcome);
            assert_eq!(crate::admin_cli::mcp_call_outcome_kind_label(wire), outcome.label());
        }
        assert_eq!(
            crate::admin_cli::mcp_call_outcome_kind_label(crate::proto::admin::McpCallOutcome {
                kind: None,
            }),
            "unknown",
        );

        let escaped = crate::admin_cli::format_mcp_call_arguments(
            "{\"x\":\"\x1b[31m\n\r\u{009b}31m\u{202e}\"}".as_bytes(),
        );
        assert_eq!(escaped, "{\"x\":\"\\u{1b}[31m\\u{a}\\u{d}\\u{9b}31m\\u{202e}\"}");

        let req = crate::proto::admin::ListMcpCallsRequest {
            after: None,
            page_size: Some(20),
            before: Some(9),
            order: Some(crate::proto::admin::AdminLogOrder {
                direction: Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
            }),
            token_public_id: Some("01955555-5555-7555-8555-555555555555".to_owned()),
            tools: vec!["get_solvency".to_owned(), "get_controls".to_owned()],
            outcomes: database::queries::mcp_calls::Outcome::ALL
                .into_iter()
                .map(crate::admin_cli::proto_mcp_call_outcome)
                .chain(std::iter::once(crate::proto::admin::McpCallOutcome { kind: None }))
                .collect(),
            from: Some(prost_types::Timestamp { seconds: 1_767_225_600, nanos: 0 }),
            to: Some(prost_types::Timestamp { seconds: 1_767_312_000, nanos: 0 }),
        };
        let summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ListMcpCalls",
            &prost::Message::encode_to_vec(&req),
        );
        assert!(summary.contains("order=desc"), "{summary}");
        assert!(summary.contains("before=9"), "{summary}");
        assert!(summary.contains("page_size=20"), "{summary}");
        assert!(summary.contains("token_id=01955555-5555-7555-8555-555555555555"), "{summary}");
        assert!(summary.contains("tools=get_solvency,get_controls"), "{summary}");
        assert!(
            summary
                .contains("outcomes=answered,invalid_arguments,refused,forbidden,failed,unknown"),
            "{summary}",
        );
        assert!(summary.contains("from=2026-01-01T00:00:00Z"), "{summary}");
        assert!(summary.contains("to=2026-01-02T00:00:00Z"), "{summary}");

        let asc_req = crate::proto::admin::ListMcpCallsRequest {
            after: Some(5),
            page_size: None,
            before: None,
            order: Some(crate::proto::admin::AdminLogOrder {
                direction: Some(crate::proto::admin::admin_log_order::Direction::Asc(())),
            }),
            token_public_id: None,
            tools: Vec::new(),
            outcomes: Vec::new(),
            from: None,
            to: None,
        };
        let asc_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ListMcpCalls",
            &prost::Message::encode_to_vec(&asc_req),
        );
        assert!(asc_summary.contains("order=asc"), "{asc_summary}");
        assert!(asc_summary.contains("after=5"), "{asc_summary}");
        assert!(!asc_summary.contains("tools="), "{asc_summary}");
        assert!(!asc_summary.contains("outcomes="), "{asc_summary}");

        let bad_summary = crate::admin_cli::decode_request_body(
            "/serialmint.admin.v1.AdminService/ListMcpCalls",
            &[0xff, 0xff],
        );
        assert!(bad_summary.contains("bytes"), "{bad_summary}");
    }

    #[test]
    fn proto_paged_list_fields_encodes_mcp_calls_and_admin_logs_cursors() {
        let mcp_asc = crate::admin_cli::proto_paged_list_fields(
            database::queries::mcp_calls::Order::Asc {
                after: Some(database::types::McpCallId::from_positive(42).unwrap()),
            }
            .into(),
            Some(database::queries::admin_logs::PageSize::new(25).unwrap()),
        );
        assert!(matches!(
            mcp_asc.order.direction,
            Some(crate::proto::admin::admin_log_order::Direction::Asc(())),
        ));
        assert_eq!(mcp_asc.after, Some(42));
        assert_eq!(mcp_asc.before, None);
        assert_eq!(mcp_asc.page_size, Some(25));

        let mcp_desc = crate::admin_cli::proto_paged_list_fields(
            database::queries::mcp_calls::Order::Desc {
                before: Some(database::types::McpCallId::from_positive(17).unwrap()),
            }
            .into(),
            None,
        );
        assert!(matches!(
            mcp_desc.order.direction,
            Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
        ));
        assert_eq!(mcp_desc.after, None);
        assert_eq!(mcp_desc.before, Some(17));
        assert_eq!(mcp_desc.page_size, None);

        let mcp_unbounded = crate::admin_cli::proto_paged_list_fields(
            database::queries::mcp_calls::Order::Desc { before: None }.into(),
            None,
        );
        assert!(matches!(
            mcp_unbounded.order.direction,
            Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
        ));
        assert_eq!(mcp_unbounded.after, None);
        assert_eq!(mcp_unbounded.before, None);
        assert_eq!(mcp_unbounded.page_size, None);

        let logs_asc = crate::admin_cli::proto_paged_list_fields(
            database::queries::admin_logs::Order::Asc {
                after: Some(database::types::AdminLogId::from_positive(99).unwrap()),
            }
            .into(),
            Some(database::queries::admin_logs::PageSize::new(100).unwrap()),
        );
        assert!(matches!(
            logs_asc.order.direction,
            Some(crate::proto::admin::admin_log_order::Direction::Asc(())),
        ));
        assert_eq!(logs_asc.after, Some(99));
        assert_eq!(logs_asc.before, None);
        assert_eq!(logs_asc.page_size, Some(100));

        let logs_desc = crate::admin_cli::proto_paged_list_fields(
            database::queries::admin_logs::Order::Desc {
                before: Some(database::types::AdminLogId::from_positive(13).unwrap()),
            }
            .into(),
            Some(database::queries::admin_logs::PageSize::new(1).unwrap()),
        );
        assert!(matches!(
            logs_desc.order.direction,
            Some(crate::proto::admin::admin_log_order::Direction::Desc(())),
        ));
        assert_eq!(logs_desc.after, None);
        assert_eq!(logs_desc.before, Some(13));
        assert_eq!(logs_desc.page_size, Some(1));
    }

    #[test]
    fn parses_permissions_list_status_flag_and_rejects_invalid_or_duplicate_values() {
        let uid = "01955555-5555-7555-8555-555555555555";
        let uid_v7 =
            database::types::Uuidv7::try_from(uuid::Uuid::try_parse(uid).unwrap()).unwrap();

        for (raw, expected) in [
            ("all", database::queries::admin_user_permissions::ListStatus::All),
            ("ALL", database::queries::admin_user_permissions::ListStatus::All),
            ("live", database::queries::admin_user_permissions::ListStatus::Live),
            ("Live", database::queries::admin_user_permissions::ListStatus::Live),
            ("past", database::queries::admin_user_permissions::ListStatus::Past),
            ("PAST", database::queries::admin_user_permissions::ListStatus::Past),
        ] {
            assert_eq!(
                parse_authenticated(&["permissions", "list", uid, "--status", raw]),
                crate::admin_cli::Action::PermissionsList {
                    public_id: uid_v7,
                    after: None,
                    status: Some(expected),
                    json: false,
                }
            );
        }

        assert_eq!(
            parse_authenticated(&[
                "permissions",
                "list",
                uid,
                "--after",
                "12",
                "--status",
                "live",
                "--json",
            ]),
            crate::admin_cli::Action::PermissionsList {
                public_id: uid_v7,
                after: Some(12),
                status: Some(database::queries::admin_user_permissions::ListStatus::Live),
                json: true,
            }
        );

        let missing =
            crate::admin_cli::parse(&words(&["permissions", "list", uid, "--status"])).unwrap_err();
        assert!(missing.contains("--status"), "{missing}");
        assert!(missing.contains("all, live, or past"), "{missing}");

        let invalid =
            crate::admin_cli::parse(&words(&["permissions", "list", uid, "--status", "retired"]))
                .unwrap_err();
        assert!(invalid.contains("--status retired: expected all, live, or past"), "{invalid}");

        let empty = crate::admin_cli::parse(&words(&["permissions", "list", uid, "--status", ""]))
            .unwrap_err();
        assert!(empty.contains("--status : expected all, live, or past"), "{empty}");

        let repeated = crate::admin_cli::parse(&words(&[
            "permissions",
            "list",
            uid,
            "--status",
            "live",
            "--status",
            "past",
        ]))
        .unwrap_err();
        assert!(repeated.contains("--status"), "{repeated}");
        assert!(repeated.contains("once"), "{repeated}");

        for field in ["status", "status.kind"] {
            assert_eq!(
                crate::admin_cli::argument_of(
                    features::admin_permissions::Rpc::ListPermissions,
                    field,
                ),
                Some("--status"),
                "{field}",
            );
        }
    }

    #[tokio::test]
    async fn mock_grpc_forwards_permissions_list_status_filter() {
        #[derive(Clone)]
        struct PermissionsMock {
            captured:
                std::sync::Arc<std::sync::Mutex<Vec<crate::proto::admin::ListPermissionsRequest>>>,
        }

        impl tonic::server::NamedService for PermissionsMock {
            const NAME: &'static str = "serialmint.admin.v1.AdminService";
        }

        impl tower::Service<tonic::codegen::http::Request<tonic::body::Body>> for PermissionsMock {
            type Response = tonic::codegen::http::Response<tonic::body::Body>;
            type Error = std::convert::Infallible;
            type Future = std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
            >;

            fn poll_ready(
                &mut self,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Result<(), Self::Error>> {
                std::task::Poll::Ready(Ok(()))
            }

            fn call(
                &mut self,
                req: tonic::codegen::http::Request<tonic::body::Body>,
            ) -> Self::Future {
                let captured = std::sync::Arc::clone(&self.captured);
                Box::pin(async move {
                    let path = req.uri().path().to_owned();
                    let body_bytes =
                        axum::body::to_bytes(axum::body::Body::new(req.into_body()), 64 * 1024)
                            .await
                            .unwrap();
                    assert!(body_bytes.len() >= 5, "short gRPC frame: {}", body_bytes.len());
                    assert_eq!(body_bytes[0], 0, "unexpected compressed gRPC frame");
                    let frame_len = usize::try_from(u32::from_be_bytes([
                        body_bytes[1],
                        body_bytes[2],
                        body_bytes[3],
                        body_bytes[4],
                    ]))
                    .unwrap();
                    assert_eq!(body_bytes.len(), 5 + frame_len);
                    let payload = &body_bytes[5..];
                    let reply_bytes = match path.as_str() {
                        "/serialmint.admin.v1.AdminService/ListPermissions" => {
                            let decoded: crate::proto::admin::ListPermissionsRequest =
                                prost::Message::decode(payload).unwrap();
                            captured.lock().unwrap().push(decoded);
                            let msg = crate::proto::admin::ListPermissionsResponse::default();
                            prost::Message::encode_to_vec(&msg)
                        },
                        other => {
                            return Ok(tonic::Status::unimplemented(other).into_http());
                        },
                    };
                    let mut framed = Vec::with_capacity(5 + reply_bytes.len());
                    framed.push(0);
                    framed.extend_from_slice(
                        &u32::try_from(reply_bytes.len()).unwrap().to_be_bytes(),
                    );
                    framed.extend_from_slice(&reply_bytes);
                    let response = tonic::codegen::http::Response::builder()
                        .status(200)
                        .header("content-type", "application/grpc")
                        .header("grpc-status", "0")
                        .body(tonic::body::Body::new(axum::body::Body::from(framed)))
                        .unwrap();
                    Ok(response)
                })
            }
        }

        let dir = test_directory("permissions-status-mock");
        let token_path = dir.join("session.token");
        crate::admin_cli::write_session_token(&token_path, "test-token").unwrap();

        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = PermissionsMock { captured: std::sync::Arc::clone(&captured) };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(mock)
                .serve_with_incoming_shutdown(incoming, async { stopped.await.unwrap() })
                .await
        });

        let endpoint: crate::admin_cli::AdminEndpoint = addr.to_string().parse().unwrap();
        let uid = "01955555-5555-7555-8555-555555555555";

        for args in [
            &["permissions", "list", uid][..],
            &["permissions", "list", uid, "--status", "all"][..],
            &["permissions", "list", uid, "--status", "live"][..],
            &["permissions", "list", uid, "--status", "past"][..],
            &["permissions", "list", uid, "--after", "12", "--status", "live"][..],
        ] {
            let (_, _, exit) =
                run_cli_with_exit_code(&endpoint, &token_path, args, "").await.unwrap();
            assert_eq!(exit, std::process::ExitCode::SUCCESS);
        }

        shutdown.send(()).unwrap();
        server.await.unwrap().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 5);
        for request in requests.iter() {
            assert_eq!(request.public_id, uid);
        }
        assert_eq!(requests[0].after, None);
        assert!(requests[0].status.is_none());
        assert_eq!(requests[1].after, None);
        assert!(matches!(
            requests[1].status.as_ref().and_then(|status| status.kind.as_ref()),
            Some(crate::proto::admin::permission_status::Kind::All(())),
        ));
        assert_eq!(requests[2].after, None);
        assert!(matches!(
            requests[2].status.as_ref().and_then(|status| status.kind.as_ref()),
            Some(crate::proto::admin::permission_status::Kind::Live(())),
        ));
        assert_eq!(requests[3].after, None);
        assert!(matches!(
            requests[3].status.as_ref().and_then(|status| status.kind.as_ref()),
            Some(crate::proto::admin::permission_status::Kind::Past(())),
        ));
        assert_eq!(requests[4].after, Some(12));
        assert!(matches!(
            requests[4].status.as_ref().and_then(|status| status.kind.as_ref()),
            Some(crate::proto::admin::permission_status::Kind::Live(())),
        ));
    }
}
