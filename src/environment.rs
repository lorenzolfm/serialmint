use std::io::Read as _;
use zeroize::Zeroize as _;
const SIGNAL_HEADERS: [&str; 3] = [
    "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
    "OTEL_EXPORTER_OTLP_LOGS_HEADERS",
    "OTEL_EXPORTER_OTLP_METRICS_HEADERS",
];

static TRACKED_KEYS: std::sync::LazyLock<Vec<zeroize::Zeroizing<String>>> =
    std::sync::LazyLock::new(|| {
        let tracked = parse(SettingsFile::Base, include_str!("../.env"))
            .unwrap_or_else(|_| unreachable!("the embedded .env is checked by the settings tests"));
        tracked
            .into_iter()
            .filter(|(name, _)| {
                name.starts_with("CIPHER_KEY_")
                    || matches!(
                        name.as_str(),
                        "BLIND_INDEX_KEY" | "MINT_SEED" | "LND_MACAROON" | "LND_TLS_CERT"
                    )
            })
            .map(|(_, value)| value)
            .collect()
    });

const FILE_BYTES_MAX: u16 = u16::MAX;

pub(crate) mod listeners {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Listener {
        Grpc,
        Rest,
        AdminGrpc,
        Mcp,
    }

    impl Listener {
        const COUNT: usize = 4;

        pub(crate) const fn variable(self) -> &'static str {
            match self {
                Self::Grpc => "GRPC_SOCKET",
                Self::Rest => "REST_SOCKET",
                Self::AdminGrpc => "ADMIN_GRPC_SOCKET",
                Self::Mcp => "MCP_SOCKET",
            }
        }
    }

    const COLLISIONS_MAX: usize = Listener::COUNT * (Listener::COUNT - 1) / 2;
    const _: () = assert!(COLLISIONS_MAX == 6);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct SocketCollision {
        first: Listener,
        first_address: std::net::SocketAddr,
        second: Listener,
        second_address: std::net::SocketAddr,
    }

    impl std::fmt::Display for SocketCollision {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                formatter,
                "{}={}, {}={}: listener sockets collide",
                self.first.variable(),
                self.first_address,
                self.second.variable(),
                self.second_address,
            )
        }
    }

    pub(crate) struct ParsedListenerSockets {
        pub(crate) grpc: Option<std::net::SocketAddr>,
        pub(crate) rest: Option<std::net::SocketAddr>,
        pub(crate) admin_grpc: Option<std::net::SocketAddr>,
        pub(crate) mcp: Option<std::net::SocketAddr>,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum ListenerSocketsOutcome {
        Valid(ListenerSockets),
        Incomplete,
        Collisions(Vec<SocketCollision>),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct ListenerSockets {
        grpc: std::net::SocketAddr,
        rest: std::net::SocketAddr,
        admin_grpc: std::net::SocketAddr,
        mcp: Option<std::net::SocketAddr>,
    }

    impl ListenerSockets {
        pub(crate) fn from_parsed(parsed: &ParsedListenerSockets) -> ListenerSocketsOutcome {
            let ParsedListenerSockets { grpc, rest, admin_grpc, mcp } = *parsed;
            let entries: [(Listener, Option<std::net::SocketAddr>); Listener::COUNT] = [
                (Listener::Grpc, grpc),
                (Listener::Rest, rest),
                (Listener::AdminGrpc, admin_grpc),
                (Listener::Mcp, mcp),
            ];
            let mut collisions = Vec::with_capacity(COLLISIONS_MAX);
            for (index, &(first, first_address)) in entries.iter().enumerate() {
                let Some(first_address) = first_address else {
                    continue;
                };
                for &(second, second_address) in &entries[index + 1..] {
                    let Some(second_address) = second_address else {
                        continue;
                    };
                    if sockets_collide(first_address, second_address) {
                        assert_ne!(first, second);
                        assert!(collisions.len() < COLLISIONS_MAX);
                        collisions.push(SocketCollision {
                            first,
                            first_address,
                            second,
                            second_address,
                        });
                    }
                }
            }
            assert!(collisions.len() <= COLLISIONS_MAX);
            if !collisions.is_empty() {
                return ListenerSocketsOutcome::Collisions(collisions);
            }
            let (Some(grpc), Some(rest), Some(admin_grpc)) = (grpc, rest, admin_grpc) else {
                return ListenerSocketsOutcome::Incomplete;
            };
            ListenerSocketsOutcome::Valid(Self { grpc, rest, admin_grpc, mcp })
        }

        pub(crate) const fn grpc(self) -> std::net::SocketAddr {
            self.grpc
        }

        pub(crate) const fn rest(self) -> std::net::SocketAddr {
            self.rest
        }

        pub(crate) const fn admin_grpc(self) -> std::net::SocketAddr {
            self.admin_grpc
        }

        pub(crate) const fn mcp(self) -> Option<std::net::SocketAddr> {
            self.mcp
        }
    }

    fn canonical_ip(ip: std::net::IpAddr) -> std::net::IpAddr {
        let canonical = match ip {
            std::net::IpAddr::V4(v4) => std::net::IpAddr::V4(v4),
            std::net::IpAddr::V6(v6) => {
                v6.to_ipv4_mapped().map_or(std::net::IpAddr::V6(v6), std::net::IpAddr::V4)
            },
        };
        if let std::net::IpAddr::V6(v6) = canonical {
            assert!(v6.to_ipv4_mapped().is_none());
        }
        canonical
    }

    fn sockets_collide(first: std::net::SocketAddr, second: std::net::SocketAddr) -> bool {
        if first.port() != second.port() {
            return false;
        }
        if first.port() == 0 {
            return false;
        }
        assert_eq!(first.port(), second.port());
        assert_ne!(first.port(), 0);
        match (canonical_ip(first.ip()), canonical_ip(second.ip())) {
            (std::net::IpAddr::V4(first_ip), std::net::IpAddr::V4(second_ip)) => {
                first_ip == second_ip || first_ip.is_unspecified() || second_ip.is_unspecified()
            },
            (std::net::IpAddr::V6(first_ip), std::net::IpAddr::V6(second_ip)) => {
                if first_ip.is_unspecified() || second_ip.is_unspecified() {
                    return true;
                }
                if first_ip != second_ip {
                    return false;
                }
                match (first, second) {
                    (std::net::SocketAddr::V6(first_v6), std::net::SocketAddr::V6(second_v6))
                        if first_ip.is_unicast_link_local()
                            && first_v6.scope_id() != 0
                            && second_v6.scope_id() != 0 =>
                    {
                        first_v6.scope_id() == second_v6.scope_id()
                    },
                    _ => true,
                }
            },
            (std::net::IpAddr::V6(v6), std::net::IpAddr::V4(_))
            | (std::net::IpAddr::V4(_), std::net::IpAddr::V6(v6)) => v6.is_unspecified(),
        }
    }
}

pub(crate) struct Settings {
    pub(crate) commit: Option<database::queries::admin_logs::Commit>,
    pub(crate) allow_tracked_dev_keys: bool,
    pub(crate) listeners: listeners::ListenerSockets,
    pub(crate) admin_hasher_slots: std::num::NonZeroU8,
    pub(crate) admin_error_floor: handlers::grpc::admin::floor::ErrorFloor,
    pub(crate) trusted_proxies: features::forwarded::TrustedProxies,
    pub(crate) quote_limits: handlers::rest::QuoteLimits,
    pub(crate) relying_party: webauthn::RelyingParty,
    pub(crate) database_url: Secret<database_runtime::Url>,
    pub(crate) database_pools: crate::databases::PoolSizes,
    pub(crate) cipher: seal::Cipher,
    pub(crate) indexes: blind_index::Indexes,
    pub(crate) mint_keys: features::keysets::MintKeys,
    pub(crate) lnd_endpoint: serialmint::lightning::LndEndpoint,
    pub(crate) lnd_tls_certificate: serialmint::lightning::LndTlsCertificate,
    pub(crate) lnd_macaroon: Secret<serialmint::lightning::LndMacaroon>,
    pub(crate) lnd_pay_macaroon: Option<Secret<serialmint::lightning::LndMacaroon>>,
    pub(crate) drain_window: crate::shutdown::DrainWindow,
    pub(crate) migrate_wait: crate::migrate::MigrateWait,
    pub(crate) operator_info: features::info::OperatorInfo,
    pub(crate) mint_limits: features::mint::MintLimits,
    pub(crate) melt_limits: features::melt::MeltLimits,
    pub(crate) telemetry: telemetry::Settings,
}

pub(crate) struct AdminCreateSettings {
    pub(crate) database_url: Secret<database_runtime::Url>,
    pub(crate) cipher: seal::Cipher,
    pub(crate) indexes: blind_index::Indexes,
}

pub(crate) struct AdminSettings {
    pub(crate) database_url: Secret<database_runtime::Url>,
    pub(crate) indexes: blind_index::Indexes,
}

pub(crate) enum OptionalTlsCertificate {
    Unset,
    Valid(database_runtime::TlsCertificate),
    Invalid,
}

pub(crate) struct DoctorSettings {
    pub(crate) errors: Vec<String>,
    pub(crate) allow_tracked_dev_keys: bool,
    pub(crate) relying_party: Option<webauthn::RelyingParty>,
    pub(crate) mint_limits: Option<features::mint::MintLimits>,
    pub(crate) database_url: Option<Secret<database_runtime::Url>>,
    pub(crate) database_tls_certificate: OptionalTlsCertificate,
    pub(crate) database_pools: Option<crate::databases::PoolSizes>,
    pub(crate) cipher: Option<seal::Cipher>,
    pub(crate) indexes: Option<blind_index::Indexes>,
    pub(crate) mint_keys: Option<features::keysets::MintKeys>,
    pub(crate) lnd_endpoint: Option<serialmint::lightning::LndEndpoint>,
    pub(crate) lnd_tls_certificate: Option<serialmint::lightning::LndTlsCertificate>,
    pub(crate) lnd_macaroon: Option<Secret<serialmint::lightning::LndMacaroon>>,
    pub(crate) lnd_pay_macaroon: Option<Secret<serialmint::lightning::LndMacaroon>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AllowTrackedDevKeys(bool);

impl std::str::FromStr for AllowTrackedDevKeys {
    type Err = &'static str;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw {
            "true" => Ok(Self(true)),
            "false" => Ok(Self(false)),
            _ => Err("true or false"),
        }
    }
}

fn read_files() -> Result<std::collections::BTreeMap<String, Entry>, Errors> {
    match (read_entries(SettingsFile::Base), read_entries(SettingsFile::Override)) {
        (Ok(base), Ok(over)) => Ok(layer(base, over)),
        (base, over) => {
            let failed = [base.err(), over.err()].into_iter().flatten();
            let errors: Vec<String> = failed.flat_map(|errors| errors.0).collect();
            assert!(!errors.is_empty(), "a settings file failed without an error");
            Err(Errors(errors))
        },
    }
}

#[expect(clippy::disallowed_methods, reason = "this is the one reader of the environment")]
fn process_var(key: &str) -> Result<String, std::env::VarError> {
    std::env::var(key)
}

#[expect(clippy::disallowed_methods, reason = "this is the one reader of the environment")]
fn process_var_os(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key)
}

#[derive(Debug, Default)]
struct Errors(Vec<String>);

impl From<String> for Errors {
    fn from(error: String) -> Self {
        Self(vec![error])
    }
}

impl From<Errors> for String {
    fn from(errors: Errors) -> Self {
        errors.0.join("\n")
    }
}

impl Errors {
    fn collect<T>(&mut self, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.0.push(error);
                None
            },
        }
    }

    fn push(&mut self, error: String) {
        self.0.push(error);
    }

    fn finish(self) -> Result<(), Self> {
        if self.0.is_empty() { Ok(()) } else { Err(self) }
    }
}

impl Settings {
    pub(crate) fn read() -> Result<Self, String> {
        let files = read_files()?;
        Self::from_sources(Sources::new(files, process_var))
    }

    fn from_sources<P: Process>(sources: Sources<P>) -> Result<Self, String> {
        let parsed = parse_server_sources(sources);
        parsed.errors.finish()?;
        let (
            Some(listeners),
            Some(admin_hasher_slots),
            Some(admin_error_floor),
            Some(trusted_proxies),
            Some(relying_party),
            Some(database_url),
            Some(database_pools),
            Some(cipher),
            Some(indexes),
            Some(mint_keys),
            Some(lnd_endpoint),
            Some(lnd_tls_certificate),
            Some(lnd_macaroon),
            Some(drain_window),
            Some(migrate_wait),
        ) = (
            parsed.listeners,
            parsed.admin_hasher_slots,
            parsed.admin_error_floor,
            parsed.trusted_proxies,
            parsed.relying_party,
            parsed.database_url,
            parsed.database_pools,
            parsed.cipher,
            parsed.indexes,
            parsed.mint_keys,
            parsed.lnd_endpoint,
            parsed.lnd_tls_certificate,
            parsed.lnd_macaroon,
            parsed.drain_window,
            parsed.migrate_wait,
        )
        else {
            unreachable!("errors was empty, so every setting parsed");
        };
        let (
            Some(quote_limits),
            Some(operator_info),
            Some(mint_limits),
            Some(melt_limits),
            Some(telemetry),
        ) = (
            parsed.quote_limits,
            parsed.operator_info,
            parsed.mint_limits,
            parsed.melt_limits,
            parsed.telemetry,
        )
        else {
            unreachable!("errors was empty, so every optional and telemetry setting parsed");
        };

        Ok(Self {
            commit: parsed.commit,
            allow_tracked_dev_keys: parsed.allow_tracked_dev_keys,
            listeners,
            admin_hasher_slots,
            admin_error_floor,
            trusted_proxies,
            quote_limits,
            relying_party,
            database_url,
            database_pools,
            cipher,
            indexes,
            mint_keys,
            lnd_endpoint,
            lnd_tls_certificate,
            lnd_macaroon,
            lnd_pay_macaroon: parsed.lnd_pay_macaroon,
            drain_window,
            migrate_wait,
            operator_info,
            mint_limits,
            melt_limits,
            telemetry,
        })
    }
}

impl DoctorSettings {
    pub(crate) fn read() -> Self {
        match read_files() {
            Ok(files) => Self::from_sources(Sources::new(files, process_var)),
            Err(errors) => Self {
                errors: errors.0,
                allow_tracked_dev_keys: false,
                relying_party: None,
                mint_limits: None,
                database_url: None,
                database_tls_certificate: OptionalTlsCertificate::Unset,
                database_pools: None,
                cipher: None,
                indexes: None,
                mint_keys: None,
                lnd_endpoint: None,
                lnd_tls_certificate: None,
                lnd_macaroon: None,
                lnd_pay_macaroon: None,
            },
        }
    }

    fn from_sources<P: Process>(sources: Sources<P>) -> Self {
        let parsed = parse_server_sources(sources);
        Self {
            errors: parsed.errors.0,
            allow_tracked_dev_keys: parsed.allow_tracked_dev_keys,
            relying_party: parsed.relying_party,
            mint_limits: parsed.mint_limits,
            database_url: parsed.database_url,
            database_tls_certificate: parsed.database_tls_certificate,
            database_pools: parsed.database_pools,
            cipher: parsed.cipher,
            indexes: parsed.indexes,
            mint_keys: parsed.mint_keys,
            lnd_endpoint: parsed.lnd_endpoint,
            lnd_tls_certificate: parsed.lnd_tls_certificate,
            lnd_macaroon: parsed.lnd_macaroon,
            lnd_pay_macaroon: parsed.lnd_pay_macaroon,
        }
    }
}

struct ParsedServerSources {
    commit: Option<database::queries::admin_logs::Commit>,
    errors: Errors,
    allow_tracked_dev_keys: bool,
    listeners: Option<listeners::ListenerSockets>,
    admin_hasher_slots: Option<std::num::NonZeroU8>,
    admin_error_floor: Option<handlers::grpc::admin::floor::ErrorFloor>,
    trusted_proxies: Option<features::forwarded::TrustedProxies>,
    quote_limits: Option<handlers::rest::QuoteLimits>,
    relying_party: Option<webauthn::RelyingParty>,
    database_url: Option<Secret<database_runtime::Url>>,
    database_tls_certificate: OptionalTlsCertificate,
    database_pools: Option<crate::databases::PoolSizes>,
    cipher: Option<seal::Cipher>,
    indexes: Option<blind_index::Indexes>,
    mint_keys: Option<features::keysets::MintKeys>,
    lnd_endpoint: Option<serialmint::lightning::LndEndpoint>,
    lnd_tls_certificate: Option<serialmint::lightning::LndTlsCertificate>,
    lnd_macaroon: Option<Secret<serialmint::lightning::LndMacaroon>>,
    lnd_pay_macaroon: Option<Secret<serialmint::lightning::LndMacaroon>>,
    drain_window: Option<crate::shutdown::DrainWindow>,
    migrate_wait: Option<crate::migrate::MigrateWait>,
    operator_info: Option<features::info::OperatorInfo>,
    mint_limits: Option<features::mint::MintLimits>,
    melt_limits: Option<features::melt::MeltLimits>,
    telemetry: Option<telemetry::Settings>,
}

fn parse_server_sources<P: Process>(mut sources: Sources<P>) -> ParsedServerSources {
    let mut errors = Errors::default();
    sources.read_allow_tracked_dev_keys(&mut errors);
    let allow_tracked_dev_keys = sources.allow_tracked_dev_keys;
    let (listeners, mcp_pool) = sources.listeners(&mut errors);
    let admin_hasher_slots = errors.collect(sources.parse("ADMIN_HASHER_SLOTS"));
    let admin_error_floor = errors.collect(sources.parse("ADMIN_ERROR_FLOOR_MILLIS"));
    let trusted_proxies = errors.collect(sources.parse("TRUSTED_PROXIES"));
    let quote_limits = sources.quote_limits(&mut errors);
    let relying_party = sources.relying_party(&mut errors);
    let (database_url, database_tls_certificate) = sources.database_url(&mut errors);
    let database_pools = sources.database_pools(mcp_pool, &mut errors);
    let cipher = sources.cipher(&mut errors);
    let indexes = errors
        .collect(sources.key("BLIND_INDEX_KEY"))
        .map(|key| blind_index::Indexes::new(key.expose()));
    let mint_keys = errors.collect(sources.key("MINT_SEED")).and_then(|seed| {
        errors.collect(
            features::keysets::MintKeys::new(seed.into_exposed())
                .map_err(|error| format!("MINT_SEED: {error}")),
        )
    });
    let lnd_endpoint = errors
        .collect(sources.secret::<serialmint::lightning::LndEndpoint>("LND_ENDPOINT"))
        .map(Secret::into_exposed);
    let lnd_tls_certificate = errors.collect(sources.key("LND_TLS_CERT")).map(Secret::into_exposed);
    let lnd_macaroon = errors.collect(sources.key("LND_MACAROON"));
    let lnd_pay_macaroon = errors.collect(sources.key_if_set("LND_PAY_MACAROON")).flatten();
    if let (Some(Secret(macaroon)), Some(Secret(pay_macaroon))) = (&lnd_macaroon, &lnd_pay_macaroon)
        && macaroon == pay_macaroon
    {
        errors.push(
            "LND_MACAROON, LND_PAY_MACAROON: the same macaroon, so payments aren't separate"
                .to_owned(),
        );
    }
    let drain_window = errors.collect(sources.parse("DRAIN_SECONDS"));
    let migrate_wait = errors.collect(sources.parse("MIGRATE_WAIT_SECONDS"));
    let name = errors.collect(sources.parse_if_set("MINT_NAME"));
    let description = errors.collect(sources.parse_if_set("MINT_DESCRIPTION"));
    let description_long = errors.collect(sources.parse_if_set("MINT_DESCRIPTION_LONG"));
    let contact = errors.collect(sources.parse_if_set("MINT_CONTACT"));
    let motd = errors.collect(sources.parse_if_set("MINT_MOTD"));
    let icon_url = errors.collect(sources.parse_if_set("MINT_ICON_URL"));
    let urls = errors.collect(sources.parse_if_set("MINT_URLS"));
    let tos_url = errors.collect(sources.parse_if_set("MINT_TOS_URL"));
    let mint_limits = sources.mint_limits(&mut errors);
    let melt_limits = sources.melt_limits(&mut errors);
    let service_version =
        errors.collect(sources.take("SERVICE_VERSION")).map(|value| value.as_str().to_owned());
    let commit = errors.collect(sources.commit(service_version.as_deref())).flatten();
    let stdout = errors.collect(sources.parse("RUST_LOG"));
    let protocol = errors
        .collect(sources.optional("OTEL_EXPORTER_OTLP_PROTOCOL"))
        .map(Option::unwrap_or_default);
    let otlp_endpoint = errors.collect(sources.optional_endpoint("OTEL_EXPORTER_OTLP_ENDPOINT"));
    let traces_endpoint =
        errors.collect(sources.optional_endpoint("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"));
    let logs = sources.logs(&mut errors);
    let metrics_endpoint =
        errors.collect(sources.optional_endpoint("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT"));
    let headers = errors
        .collect(sources.optional_secret("OTEL_EXPORTER_OTLP_HEADERS"))
        .map(|headers| headers.map_or_else(telemetry::Headers::default, Secret::into_exposed));
    let resource =
        errors.collect(sources.optional("OTEL_RESOURCE_ATTRIBUTES")).map(Option::unwrap_or_default);
    for key in SIGNAL_HEADERS {
        if let Some(Some(_)) = errors.collect(sources.optional_text(key)) {
            errors.push(format!("{key}: every signal's headers are OTEL_EXPORTER_OTLP_HEADERS"));
        }
    }
    sources.finish(&mut errors);
    let operator_info =
        match (name, description, description_long, contact, motd, icon_url, urls, tos_url) {
            (
                Some(name),
                Some(description),
                Some(description_long),
                Some(contact),
                Some(motd),
                Some(icon_url),
                Some(urls),
                Some(tos_url),
            ) => Some(features::info::OperatorInfo {
                name,
                description,
                description_long,
                contact,
                motd,
                icon_url,
                urls,
                tos_url,
            }),
            _ => None,
        };
    let telemetry = match (
        service_version,
        stdout,
        protocol,
        otlp_endpoint,
        traces_endpoint,
        logs,
        metrics_endpoint,
        headers,
        resource,
    ) {
        (
            Some(service_version),
            Some(stdout),
            Some(protocol),
            Some(otlp_endpoint),
            Some(traces_endpoint),
            Some(logs),
            Some(metrics_endpoint),
            Some(headers),
            Some(resource),
        ) => Some(telemetry::Settings {
            service_name: env!("CARGO_PKG_NAME").to_owned(),
            service_version,
            stdout,
            protocol,
            endpoints: telemetry::Endpoints::new(
                otlp_endpoint.as_ref(),
                traces_endpoint,
                logs,
                metrics_endpoint,
            ),
            headers,
            resource,
        }),
        _ => None,
    };
    ParsedServerSources {
        commit,
        errors,
        allow_tracked_dev_keys,
        listeners,
        admin_hasher_slots,
        admin_error_floor,
        trusted_proxies,
        quote_limits,
        relying_party,
        database_url,
        database_tls_certificate,
        database_pools,
        cipher,
        indexes,
        mint_keys,
        lnd_endpoint,
        lnd_tls_certificate,
        lnd_macaroon,
        lnd_pay_macaroon,
        drain_window,
        migrate_wait,
        operator_info,
        mint_limits,
        melt_limits,
        telemetry,
    }
}

impl AdminCreateSettings {
    pub(crate) fn read() -> Result<Self, String> {
        let files = read_files()?;
        Self::from_sources(Sources::new(files, process_var))
    }

    fn from_sources<P: Process>(mut sources: Sources<P>) -> Result<Self, String> {
        let mut errors = Errors::default();
        sources.read_allow_tracked_dev_keys(&mut errors);
        let (database_url, _) = sources.database_url(&mut errors);
        let cipher = sources.cipher(&mut errors);
        let indexes = errors
            .collect(sources.key("BLIND_INDEX_KEY"))
            .map(|key| blind_index::Indexes::new(key.expose()));
        errors.finish()?;
        let (Some(database_url), Some(cipher), Some(indexes)) = (database_url, cipher, indexes)
        else {
            unreachable!("errors was empty, so every admin create setting parsed");
        };
        Ok(Self { database_url, cipher, indexes })
    }
}

impl AdminSettings {
    pub(crate) fn read() -> Result<Self, String> {
        let files = read_files()?;
        Self::from_sources(Sources::new(files, process_var))
    }

    fn from_sources<P: Process>(mut sources: Sources<P>) -> Result<Self, String> {
        let mut errors = Errors::default();
        sources.read_allow_tracked_dev_keys(&mut errors);
        let (database_url, _) = sources.database_url(&mut errors);
        let indexes = errors
            .collect(sources.key("BLIND_INDEX_KEY"))
            .map(|key| blind_index::Indexes::new(key.expose()));
        errors.finish()?;
        let (Some(database_url), Some(indexes)) = (database_url, indexes) else {
            unreachable!("errors was empty, so every admin setting parsed");
        };
        Ok(Self { database_url, indexes })
    }
}

pub(crate) const fn key_setting(id: seal::KeyId) -> &'static str {
    match id {
        seal::KeyId::Sensitive => "CIPHER_KEY_SENSITIVE",
        seal::KeyId::Regular => "CIPHER_KEY_REGULAR",
        seal::KeyId::Totp => "CIPHER_KEY_TOTP",
        seal::KeyId::AdminLog => "CIPHER_KEY_ADMIN_LOG",
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SettingsFile {
    Base,
    Override,
}

impl SettingsFile {
    const fn path(self) -> &'static str {
        match self {
            Self::Base => ".env",
            Self::Override => ".env.override",
        }
    }
}

impl std::fmt::Display for SettingsFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.path())
    }
}

#[cfg_attr(test, derive(Debug, PartialEq))]
struct Entry {
    value: zeroize::Zeroizing<String>,
    file: SettingsFile,
}

trait Public: std::str::FromStr<Err: std::fmt::Display> {}

impl Public for std::net::SocketAddr {}
impl Public for std::num::NonZeroU8 {}
impl Public for features::forwarded::TrustedProxies {}
impl Public for telemetry::Filter {}
impl Public for telemetry::Protocol {}
impl Public for telemetry::ResourceAttributes {}
impl Public for telemetry::LogsExporter {}
impl Public for crate::shutdown::DrainWindow {}
impl Public for crate::migrate::MigrateWait {}
impl Public for handlers::grpc::admin::floor::ErrorFloor {}

pub(crate) struct Secret<T>(T);

impl<T: zeroize::ZeroizeOnDrop> zeroize::ZeroizeOnDrop for Secret<T> {}

const _: fn(&Settings, &AdminCreateSettings, &AdminSettings, &DoctorSettings, &Entry) =
    |settings, admin_create, admin, doctor, entry| {
        let Settings {
            commit: _,
            allow_tracked_dev_keys: _,
            listeners: _,
            admin_hasher_slots: _,
            admin_error_floor: _,
            trusted_proxies: _,
            quote_limits: _,
            relying_party: _,
            database_url,
            database_pools: _,
            cipher,
            indexes,
            mint_keys,
            lnd_endpoint: _,
            lnd_tls_certificate: _,
            lnd_macaroon,
            lnd_pay_macaroon,
            drain_window: _,
            migrate_wait: _,
            operator_info: _,
            mint_limits: _,
            melt_limits: _,
            telemetry:
                telemetry::Settings {
                    service_name: _,
                    service_version: _,
                    stdout: _,
                    protocol: _,
                    endpoints: _,
                    headers: _,
                    resource: _,
                },
        } = settings;
        let AdminCreateSettings {
            database_url: admin_create_database_url,
            cipher: admin_create_cipher,
            indexes: admin_create_indexes,
        } = admin_create;
        let AdminSettings { database_url: admin_database_url, indexes: admin_indexes } = admin;
        let DoctorSettings {
            errors: _,
            allow_tracked_dev_keys: _,
            relying_party: _,
            mint_limits: _,
            database_url: doctor_database_url,
            database_tls_certificate: _,
            database_pools: _,
            cipher: doctor_cipher,
            indexes: doctor_indexes,
            mint_keys: doctor_mint_keys,
            lnd_endpoint: _,
            lnd_tls_certificate: _,
            lnd_macaroon: doctor_lnd_macaroon,
            lnd_pay_macaroon: doctor_lnd_pay_macaroon,
        } = doctor;
        let Entry { value, file: _ } = entry;
        wipes(database_url);
        wipes(cipher);
        wipes(indexes);
        wipes(mint_keys);
        wipes(lnd_macaroon);
        wipes(admin_create_database_url);
        wipes(admin_create_cipher);
        wipes(admin_create_indexes);
        wipes(admin_database_url);
        wipes(admin_indexes);
        if let Some(url) = doctor_database_url {
            wipes(url);
        }
        if let Some(cipher) = doctor_cipher {
            wipes(cipher);
        }
        if let Some(indexes) = doctor_indexes {
            wipes(indexes);
        }
        if let Some(mint_keys) = doctor_mint_keys {
            wipes(mint_keys);
        }
        for macaroon in
            [lnd_pay_macaroon, doctor_lnd_macaroon, doctor_lnd_pay_macaroon].into_iter().flatten()
        {
            wipes(macaroon);
        }
        wipes(value);
    };

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

impl<T> Secret<T> {
    pub(crate) const fn expose(&self) -> &T {
        &self.0
    }

    pub(crate) fn into_exposed(self) -> T {
        self.0
    }
}

impl<T> std::fmt::Debug for Secret<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

trait Process: FnMut(&str) -> Result<String, std::env::VarError> {}

impl<P: FnMut(&str) -> Result<String, std::env::VarError>> Process for P {}

struct Sources<P> {
    files: std::collections::BTreeMap<String, Entry>,
    process: P,
    allow_tracked_dev_keys: bool,
}

impl<P: Process> Sources<P> {
    const fn new(files: std::collections::BTreeMap<String, Entry>, process: P) -> Self {
        Self { files, process, allow_tracked_dev_keys: false }
    }

    fn read_allow_tracked_dev_keys(&mut self, errors: &mut Errors) {
        if let Some(Some(AllowTrackedDevKeys(allowed))) =
            errors.collect(self.parse_if_set::<AllowTrackedDevKeys>("ALLOW_TRACKED_DEV_KEYS"))
        {
            self.allow_tracked_dev_keys = allowed;
        }
    }

    fn listeners(
        &mut self,
        errors: &mut Errors,
    ) -> (Option<listeners::ListenerSockets>, crate::databases::McpPool) {
        let grpc = errors.collect(self.parse(listeners::Listener::Grpc.variable()));
        let rest = errors.collect(self.parse(listeners::Listener::Rest.variable()));
        let admin_grpc = errors.collect(self.parse(listeners::Listener::AdminGrpc.variable()));
        let mcp = errors.collect(self.parse_if_set(listeners::Listener::Mcp.variable())).flatten();
        let mcp_pool = match mcp {
            None => crate::databases::McpPool::Unset,
            Some(_) => crate::databases::McpPool::Opened,
        };
        let parsed = listeners::ParsedListenerSockets { grpc, rest, admin_grpc, mcp };
        let sockets = match listeners::ListenerSockets::from_parsed(&parsed) {
            listeners::ListenerSocketsOutcome::Valid(sockets) => Some(sockets),
            listeners::ListenerSocketsOutcome::Incomplete => None,
            listeners::ListenerSocketsOutcome::Collisions(collisions) => {
                assert_ne!(collisions.len(), 0);
                for collision in collisions {
                    errors.push(collision.to_string());
                }
                None
            },
        };
        (sockets, mcp_pool)
    }

    fn database_url(
        &mut self,
        errors: &mut Errors,
    ) -> (Option<Secret<database_runtime::Url>>, OptionalTlsCertificate) {
        let url = errors.collect(self.secret::<database_runtime::Url>("DATABASE_URL"));
        let certificate =
            self.parse_if_set::<database_runtime::TlsCertificate>("DATABASE_TLS_CERT");
        match errors.collect(certificate) {
            None => (url, OptionalTlsCertificate::Invalid),
            Some(None) => (url, OptionalTlsCertificate::Unset),
            Some(Some(certificate)) => {
                let url =
                    url.map(|Secret(url)| Secret(url.with_tls_certificate(certificate.clone())));
                (url, OptionalTlsCertificate::Valid(certificate))
            },
        }
    }

    fn parse<T: Public>(&mut self, key: &str) -> Result<T, String> {
        let value = self.take(key)?;
        value.parse().map_err(|error| format!("{key}={}: {error}", value.as_str()))
    }

    fn key<T: std::str::FromStr<Err: std::fmt::Display>>(
        &mut self,
        key: &str,
    ) -> Result<Secret<T>, String> {
        let value = self.take(key)?;
        self.parse_key(key, &value)
    }

    fn key_if_set<T: std::str::FromStr<Err: std::fmt::Display>>(
        &mut self,
        key: &str,
    ) -> Result<Option<Secret<T>>, String> {
        self.lookup(key)?.map(|value| self.parse_key(key, &value)).transpose()
    }

    fn parse_key<T: std::str::FromStr<Err: std::fmt::Display>>(
        &self,
        key: &str,
        value: &zeroize::Zeroizing<String>,
    ) -> Result<Secret<T>, String> {
        if !self.allow_tracked_dev_keys && TRACKED_KEYS.contains(value) {
            return Err(format!(
                "{key}: uses a tracked development key from {}, which is blocked by default: set \
                 your own in {} or the process environment, or set ALLOW_TRACKED_DEV_KEYS=true \
                 for isolated local development",
                SettingsFile::Base,
                SettingsFile::Override,
            ));
        }
        value.parse().map(Secret).map_err(|error| format!("{key}: {error}"))
    }

    fn secret<T: std::str::FromStr<Err: std::fmt::Display>>(
        &mut self,
        key: &str,
    ) -> Result<Secret<T>, String> {
        let value = self.take(key)?;
        value.parse().map(Secret).map_err(|error| format!("{key}: {error}"))
    }

    fn optional<T: Public>(&mut self, key: &str) -> Result<Option<T>, String> {
        let Some(value) = self.optional_text(key)? else {
            return Ok(None);
        };
        value.parse().map(Some).map_err(|error| format!("{key}={}: {error}", value.as_str()))
    }

    fn parse_if_set<T: std::str::FromStr<Err: std::fmt::Display>>(
        &mut self,
        key: &str,
    ) -> Result<Option<T>, String> {
        match self.lookup(key)? {
            None => Ok(None),
            Some(value) if value.is_empty() => Err(format!("{key}: empty")),
            Some(value) => value.parse().map(Some).map_err(|error| format!("{key}: {error}")),
        }
    }

    fn optional_secret<T: std::str::FromStr<Err: std::fmt::Display>>(
        &mut self,
        key: &str,
    ) -> Result<Option<Secret<T>>, String> {
        let Some(value) = self.optional_text(key)? else {
            return Ok(None);
        };
        value.parse().map(|value| Some(Secret(value))).map_err(|error| format!("{key}: {error}"))
    }

    fn optional_endpoint(&mut self, key: &str) -> Result<Option<telemetry::Endpoint>, String> {
        let endpoint = self.optional_secret::<telemetry::Endpoint>(key)?;
        Ok(endpoint.map(Secret::into_exposed))
    }

    fn mint_limits(&mut self, errors: &mut Errors) -> Option<features::mint::MintLimits> {
        let min_amount = errors.collect(self.parse_if_set::<u64>("MINT_MIN_AMOUNT"));
        let max_amount = errors.collect(self.parse_if_set::<u64>("MINT_MAX_AMOUNT"));
        let quote_life_seconds =
            errors.collect(self.parse_if_set::<u64>("MINT_QUOTE_LIFE_SECONDS"));
        let liabilities_max =
            errors.collect(self.parse_if_set::<std::num::NonZeroU64>("MINT_LIABILITIES_MAX"));
        let (Some(min_amount), Some(max_amount), Some(quote_life_seconds), Some(liabilities_max)) =
            (min_amount, max_amount, quote_life_seconds, liabilities_max)
        else {
            return None;
        };
        let min_amount = min_amount.unwrap_or(features::mint::AMOUNT_MIN);
        let max_amount = max_amount.unwrap_or(features::mint::AMOUNT_MAX);
        let quote_life = std::time::Duration::from_secs(
            quote_life_seconds.unwrap_or_else(|| features::mint::QUOTE_LIFE.as_secs()),
        );
        let limits =
            features::mint::MintLimits::new(min_amount, max_amount, quote_life).map_err(|error| {
                let setting = match error {
                    features::mint::MintLimitsError::MinAmountZero => "MINT_MIN_AMOUNT",
                    features::mint::MintLimitsError::MinExceedsMax => {
                        "MINT_MIN_AMOUNT, MINT_MAX_AMOUNT"
                    },
                    features::mint::MintLimitsError::MaxAmountOverflow => "MINT_MAX_AMOUNT",
                    features::mint::MintLimitsError::QuoteLifeOutOfRange => {
                        "MINT_QUOTE_LIFE_SECONDS"
                    },
                };
                format!("{setting}: {error}")
            });
        errors.collect(limits).map(|limits| limits.with_liabilities_max(liabilities_max))
    }

    fn melt_limits(&mut self, errors: &mut Errors) -> Option<features::melt::MeltLimits> {
        let min_amount = errors.collect(self.parse_if_set::<u64>("MELT_MIN_AMOUNT"));
        let max_amount = errors.collect(self.parse_if_set::<u64>("MELT_MAX_AMOUNT"));
        let quote_life_seconds =
            errors.collect(self.parse_if_set::<u64>("MELT_QUOTE_LIFE_SECONDS"));
        let fee_reserve_min = errors.collect(self.parse_if_set::<u64>("MELT_FEE_RESERVE_MIN"));
        let fee_reserve_percent_divisor =
            errors.collect(self.parse_if_set::<u64>("MELT_FEE_RESERVE_PERCENT_DIVISOR"));
        let (
            Some(min_amount),
            Some(max_amount),
            Some(quote_life_seconds),
            Some(fee_reserve_min),
            Some(fee_reserve_percent_divisor),
        ) = (
            min_amount,
            max_amount,
            quote_life_seconds,
            fee_reserve_min,
            fee_reserve_percent_divisor,
        )
        else {
            return None;
        };
        let min_amount = min_amount.unwrap_or(features::melt::AMOUNT_MIN);
        let max_amount = max_amount.unwrap_or(features::melt::AMOUNT_MAX);
        let quote_life = std::time::Duration::from_secs(
            quote_life_seconds.unwrap_or_else(|| features::melt::QUOTE_LIFE.as_secs()),
        );
        let fee_reserve_min = fee_reserve_min.unwrap_or(features::melt::FEE_RESERVE_MIN);
        let fee_reserve_percent_divisor =
            fee_reserve_percent_divisor.unwrap_or(features::melt::FEE_RESERVE_PERCENT_DIVISOR);
        errors.collect(
            features::melt::MeltLimits::new(
                min_amount,
                max_amount,
                quote_life,
                fee_reserve_min,
                fee_reserve_percent_divisor,
            )
            .map_err(|error| {
                let setting = match error {
                    features::melt::MeltLimitsError::MinAmountZero => "MELT_MIN_AMOUNT",
                    features::melt::MeltLimitsError::MinExceedsMax => {
                        "MELT_MIN_AMOUNT, MELT_MAX_AMOUNT"
                    },
                    features::melt::MeltLimitsError::MaxAmountOverflow => "MELT_MAX_AMOUNT",
                    features::melt::MeltLimitsError::QuoteLifeOutOfRange => {
                        "MELT_QUOTE_LIFE_SECONDS"
                    },
                    features::melt::MeltLimitsError::FeeReserveDivisorZero => {
                        "MELT_FEE_RESERVE_PERCENT_DIVISOR"
                    },
                    features::melt::MeltLimitsError::FeeReserveOverflow => {
                        "MELT_MAX_AMOUNT, MELT_FEE_RESERVE_MIN, MELT_FEE_RESERVE_PERCENT_DIVISOR"
                    },
                };
                format!("{setting}: {error}")
            }),
        )
    }

    fn logs(&mut self, errors: &mut Errors) -> Option<telemetry::Logs> {
        let exporter = errors.collect(self.optional("OTEL_LOGS_EXPORTER"));
        let endpoint = errors.collect(self.optional_endpoint("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"));
        let (Some(exporter), Some(endpoint)) = (exporter, endpoint) else {
            return None;
        };
        match (exporter.unwrap_or_default(), endpoint) {
            (telemetry::LogsExporter::Otlp, endpoint) => Some(telemetry::Logs::Otlp(endpoint)),
            (telemetry::LogsExporter::None, None) => Some(telemetry::Logs::Off),
            (telemetry::LogsExporter::None, Some(_)) => {
                errors.push(
                    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT: set, and OTEL_LOGS_EXPORTER=none sends no \
                     logs"
                        .to_owned(),
                );
                None
            },
        }
    }

    fn relying_party(&mut self, errors: &mut Errors) -> Option<webauthn::RelyingParty> {
        let id = errors.collect(self.take("WEBAUTHN_RELYING_PARTY_ID"));
        let origin = errors.collect(self.take("WEBAUTHN_ORIGIN"));
        let (Some(id), Some(origin)) = (id, origin) else {
            return None;
        };
        errors.collect(webauthn::RelyingParty::new(&id, &origin).map_err(|error| {
            format!(
                "WEBAUTHN_RELYING_PARTY_ID={}, WEBAUTHN_ORIGIN={}: {error}",
                id.as_str(),
                origin.as_str()
            )
        }))
    }

    fn cipher(&mut self, errors: &mut Errors) -> Option<seal::Cipher> {
        let sensitive = errors.collect(self.key(key_setting(seal::KeyId::Sensitive)));
        let regular = errors.collect(self.key(key_setting(seal::KeyId::Regular)));
        let totp = errors.collect(self.key(key_setting(seal::KeyId::Totp)));
        let admin_log = errors.collect(self.key(key_setting(seal::KeyId::AdminLog)));
        let (Some(sensitive), Some(regular), Some(totp), Some(admin_log)) =
            (sensitive, regular, totp, admin_log)
        else {
            return None;
        };
        errors.collect(
            seal::Cipher::new(seal::Keys {
                sensitive: sensitive.into_exposed(),
                regular: regular.into_exposed(),
                totp: totp.into_exposed(),
                admin_log: admin_log.into_exposed(),
            })
            .map_err(|error @ seal::SameKeys(first, second)| {
                format!("{}, {}: {error}", key_setting(first), key_setting(second))
            }),
        )
    }

    fn quote_limits(&mut self, errors: &mut Errors) -> Option<handlers::rest::QuoteLimits> {
        let default = handlers::rest::QuoteLimits::DEFAULT;
        let per_ip_entries_max =
            errors.collect(self.per_ip_entries_max(default.mint.per_ip_entries_max()));
        let mint = self.quote_endpoint_limits(
            "MINT_QUOTE_RATE_LIMIT",
            default.mint,
            per_ip_entries_max,
            errors,
        );
        let melt = self.quote_endpoint_limits(
            "MELT_QUOTE_RATE_LIMIT",
            default.melt,
            per_ip_entries_max,
            errors,
        );
        let melt_payment = self.quote_endpoint_limits(
            "MELT_RATE_LIMIT",
            default.melt_payment,
            per_ip_entries_max,
            errors,
        );
        let requests = self.quote_endpoint_limits(
            "REQUEST_RATE_LIMIT",
            default.requests,
            per_ip_entries_max,
            errors,
        );
        Some(handlers::rest::QuoteLimits {
            mint: mint?,
            melt: melt?,
            melt_payment: melt_payment?,
            requests: requests?,
        })
    }

    fn per_ip_entries_max(
        &mut self,
        default: handlers::rest::PerIpEntriesMax,
    ) -> Result<handlers::rest::PerIpEntriesMax, String> {
        let key = "QUOTE_RATE_LIMIT_PER_IP_ENTRIES_MAX";
        let Some(value) = self.parse_if_set::<std::num::NonZeroUsize>(key)? else {
            return Ok(default);
        };
        handlers::rest::PerIpEntriesMax::try_new(value)
            .map_err(|error| format!("{key}={value}: {error}"))
    }

    fn quote_endpoint_limits(
        &mut self,
        prefix: &str,
        default: handlers::rest::EndpointQuoteLimits,
        per_ip_entries_max: Option<handlers::rest::PerIpEntriesMax>,
        errors: &mut Errors,
    ) -> Option<handlers::rest::EndpointQuoteLimits> {
        let per_ip_burst_key = format!("{prefix}_PER_IP_BURST");
        let per_ip_refill_key = format!("{prefix}_PER_IP_REFILL_MILLIS");
        let global_burst_key = format!("{prefix}_GLOBAL_BURST");
        let global_refill_key = format!("{prefix}_GLOBAL_REFILL_MILLIS");
        let per_ip_burst = errors
            .collect(self.parse_if_set::<std::num::NonZeroU32>(&per_ip_burst_key))
            .map(|value| value.unwrap_or(default.per_ip().burst()));
        let per_ip_refill = errors
            .collect(self.parse_if_set::<std::num::NonZeroU64>(&per_ip_refill_key))
            .map(|value| {
                value.map_or(default.per_ip().refill_interval(), |millis| {
                    std::time::Duration::from_millis(millis.get())
                })
            });
        let global_burst = errors
            .collect(self.parse_if_set::<std::num::NonZeroU32>(&global_burst_key))
            .map(|value| value.unwrap_or(default.global().burst()));
        let global_refill = errors
            .collect(self.parse_if_set::<std::num::NonZeroU64>(&global_refill_key))
            .map(|value| {
                value.map_or(default.global().refill_interval(), |millis| {
                    std::time::Duration::from_millis(millis.get())
                })
            });
        let per_ip = handlers::rest::BucketConfig::new(per_ip_burst?, per_ip_refill?);
        let global = handlers::rest::BucketConfig::new(global_burst?, global_refill?);
        let checked = errors.collect(
            handlers::rest::EndpointQuoteLimits::try_new(
                per_ip,
                global,
                per_ip_entries_max.unwrap_or(default.per_ip_entries_max()),
            )
            .map_err(|error| format!("{per_ip_burst_key}, {global_burst_key}: {error}")),
        );
        per_ip_entries_max?;
        checked
    }

    fn database_pools(
        &mut self,
        mcp: crate::databases::McpPool,
        errors: &mut Errors,
    ) -> Option<crate::databases::PoolSizes> {
        let pods_max = errors
            .collect(self.parse_if_set::<std::num::NonZeroU16>("PODS_MAX"))
            .map(|value| value.unwrap_or(crate::databases::PODS_MAX_DEFAULT));
        let public =
            errors.collect(self.pool_size("DB_POOL_PUBLIC_MAX", crate::databases::PUBLIC_DEFAULT));
        let admin =
            errors.collect(self.pool_size("DB_POOL_ADMIN_MAX", crate::databases::ADMIN_DEFAULT));
        let outbox =
            errors.collect(self.pool_size("DB_POOL_OUTBOX_MAX", crate::databases::OUTBOX_DEFAULT));
        let crons =
            errors.collect(self.pool_size("DB_POOL_CRONS_MAX", crate::databases::CRONS_DEFAULT));
        Some(crate::databases::PoolSizes {
            pods_max: pods_max?,
            public: public?,
            admin: admin?,
            outbox: outbox?,
            crons: crons?,
            mcp,
        })
    }

    fn pool_size<const MIN: u16>(
        &mut self,
        key: &str,
        default: crate::databases::PoolSize<MIN>,
    ) -> Result<crate::databases::PoolSize<MIN>, String> {
        let Some(value) = self.parse_if_set::<std::num::NonZeroU16>(key)? else {
            return Ok(default);
        };
        crate::databases::PoolSize::try_new(value)
            .map_err(|error| format!("{key}={value}: {error}"))
    }

    fn commit(
        &mut self,
        version: Option<&str>,
    ) -> Result<Option<database::queries::admin_logs::Commit>, String> {
        let key = "SERIALMINT_COMMIT";
        let commit = self
            .lookup(key)?
            .map(|text| database::queries::admin_logs::Commit::new(&text))
            .transpose()
            .map_err(|error| format!("{key}: {error}"))?;
        if let Some(revision) =
            version.and_then(|value| database::queries::admin_logs::Commit::new(value).ok())
            && commit != Some(revision)
        {
            return Err(format!("{key}: must match the release's SERVICE_VERSION"));
        }
        Ok(commit)
    }

    fn take(&mut self, key: &str) -> Result<zeroize::Zeroizing<String>, String> {
        match self.lookup(key)? {
            None => Err(format!("{key}: not set")),
            Some(value) if value.is_empty() => Err(format!("{key}: empty")),
            Some(found) => Ok(found),
        }
    }

    fn optional_text(&mut self, key: &str) -> Result<Option<zeroize::Zeroizing<String>>, String> {
        assert!(key.starts_with("OTEL_"), "{key}: empty is unset for the spec's variables alone");
        Ok(self.lookup(key)?.filter(|value| !value.is_empty()))
    }

    fn lookup(&mut self, key: &str) -> Result<Option<zeroize::Zeroizing<String>>, String> {
        let file = self.files.remove(key);
        let process = match (self.process)(key) {
            Ok(value) => Some(zeroize::Zeroizing::new(value)),
            Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(value)) => {
                value.into_encoded_bytes().zeroize();
                return Err(format!("{key}: not UTF-8"));
            },
        };
        match (file, process) {
            (_, Some(value)) | (Some(Entry { value, .. }), None) => Ok(Some(value)),
            (None, None) => Ok(None),
        }
    }

    fn finish(self, errors: &mut Errors) {
        for (key, Entry { file, .. }) in self.files {
            errors.push(format!("{file}: {key}: unknown or misspelled setting"));
        }
    }
}

fn read_entries(
    file: SettingsFile,
) -> Result<std::collections::BTreeMap<String, zeroize::Zeroizing<String>>, Errors> {
    let handle = match std::fs::File::open(std::path::Path::new(file.path())) {
        Ok(handle) => handle,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(std::collections::BTreeMap::new());
        },
        Err(error) => return Err(format!("{file}: {error}").into()),
    };

    let read_bytes_max = u64::from(FILE_BYTES_MAX) + 1;
    let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(usize::from(FILE_BYTES_MAX) + 1));
    let capacity = bytes.capacity();
    assert!(
        u64::try_from(capacity).is_ok_and(|capacity| capacity >= read_bytes_max),
        "{file}: {capacity} bytes of room, under the {read_bytes_max} read",
    );
    handle
        .take(read_bytes_max)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{file}: {error}"))?;
    assert_eq!(bytes.capacity(), capacity, "{file}: the buffer grew as it was read");
    if bytes.len() > usize::from(FILE_BYTES_MAX) {
        return Err(format!("{file}: over {FILE_BYTES_MAX} bytes").into());
    }
    let text = str::from_utf8(&bytes).map_err(|_| format!("{file}: not UTF-8"))?;
    parse(file, text)
}

fn parse(
    file: SettingsFile,
    text: &str,
) -> Result<std::collections::BTreeMap<String, zeroize::Zeroizing<String>>, Errors> {
    assert!(text.len() <= usize::from(FILE_BYTES_MAX), "{file}: {} bytes", text.len());

    let mut errors = Errors::default();
    let mut keys = std::collections::BTreeSet::new();
    let mut entries = std::collections::BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            errors.push(format!("{file}:{number}: not KEY=value"));
            continue;
        };
        let mut bytes = key.bytes();
        let first_valid =
            bytes.next().is_some_and(|byte| byte.is_ascii_uppercase() || byte == b'_');
        let rest_valid =
            bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
        let key_valid = first_valid && rest_valid;
        if !key_valid {
            errors.push(format!(
                "{file}:{number}: a key is A-Z, 0-9 and _, and doesn't start with a digit"
            ));
            continue;
        }

        if !keys.insert(key) {
            errors.push(format!("{file}:{number}: {key}: set twice"));
        }
        match unquote(value) {
            Ok(value) => drop(entries.insert(key.to_owned(), value)),
            Err(error) => errors.push(format!("{file}:{number}: {key}: {error}")),
        }
    }
    errors.finish()?;
    assert_eq!(entries.len(), keys.len(), "{file}: a key without its value");
    Ok(entries)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueError {
    Plain,
    SingleQuoted,
    Unclosed,
    PastQuote,
    Dollar,
    Escape,
}

impl std::fmt::Display for ValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let problem = match self {
            Self::Plain => {
                return formatter.write_str(
                    "a value with whitespace, \", #, $ or \\ goes in '...', \
                     and one with a ' in \"...\"",
                );
            },
            Self::SingleQuoted => {
                return formatter.write_str(
                    "a value that starts with ' ends its line with ' and holds no other ', \
                     so one with a ' goes in \"...\"",
                );
            },
            Self::Unclosed => "no closing \"",
            Self::PastQuote => "text or whitespace after the closing \"",
            Self::Dollar => "an unescaped $",
            Self::Escape => "an unknown escape",
        };
        write!(
            formatter,
            "{problem}: in \"...\", write \" as \\\", \\ as \\\\, $ as \\$ and a line break as \\n"
        )
    }
}

fn unquote(raw: &str) -> Result<zeroize::Zeroizing<String>, ValueError> {
    if let Some(quoted) = raw.strip_prefix('"') {
        return unescape(quoted);
    }
    if let Some(quoted) = raw.strip_prefix('\'') {
        return quoted
            .strip_suffix('\'')
            .filter(|inner| !inner.contains('\''))
            .map(|inner| zeroize::Zeroizing::new(inner.to_owned()))
            .ok_or(ValueError::SingleQuoted);
    }
    let special = |character: char| {
        character.is_whitespace() || matches!(character, '\'' | '"' | '#' | '$' | '\\')
    };
    if raw.contains(special) {
        return Err(ValueError::Plain);
    }
    Ok(zeroize::Zeroizing::new(raw.to_owned()))
}

fn unescape(quoted: &str) -> Result<zeroize::Zeroizing<String>, ValueError> {
    let mut value = zeroize::Zeroizing::new(String::with_capacity(quoted.len()));
    let capacity = value.capacity();
    let mut characters = quoted.chars();
    loop {
        let character = match characters.next().ok_or(ValueError::Unclosed)? {
            '"' if characters.as_str().is_empty() => break,
            '"' => return Err(ValueError::PastQuote),
            '$' => return Err(ValueError::Dollar),
            '\\' => match characters.next().ok_or(ValueError::Unclosed)? {
                escaped @ ('"' | '\\' | '$') => escaped,
                'n' => '\n',
                _ => return Err(ValueError::Escape),
            },
            literal => literal,
        };
        value.push(character);
    }
    assert_eq!(value.capacity(), capacity, "the buffer grew as a value was unescaped");
    Ok(value)
}

fn layer(
    base: std::collections::BTreeMap<String, zeroize::Zeroizing<String>>,
    over: std::collections::BTreeMap<String, zeroize::Zeroizing<String>>,
) -> std::collections::BTreeMap<String, Entry> {
    let base_count = base.len();
    let over_count = over.len();
    let mut layered: std::collections::BTreeMap<_, _> = base
        .into_iter()
        .map(|(key, value)| (key, Entry { value, file: SettingsFile::Base }))
        .collect();
    for (key, value) in over {
        layered.insert(key, Entry { value, file: SettingsFile::Override });
    }
    assert!(layered.len() >= base_count);
    assert!(layered.len() <= base_count + over_count);
    layered
}

pub(crate) fn read_admin_grpc_socket() -> Result<std::net::SocketAddr, String> {
    read_admin_grpc_socket_with(process_var("ADMIN_GRPC_SOCKET"), read_files)
}

fn read_admin_grpc_socket_with(
    process: Result<String, std::env::VarError>,
    load_files: impl FnOnce() -> Result<std::collections::BTreeMap<String, Entry>, Errors>,
) -> Result<std::net::SocketAddr, String> {
    let files = match &process {
        Err(std::env::VarError::NotPresent) => load_files()?,
        Ok(_) | Err(std::env::VarError::NotUnicode(_)) => std::collections::BTreeMap::new(),
    };
    let mut process = Some(process);
    Sources::new(files, |_: &str| process.take().unwrap_or(Err(std::env::VarError::NotPresent)))
        .parse("ADMIN_GRPC_SOCKET")
}

pub(crate) fn read_admin_endpoint() -> Result<Option<String>, String> {
    read_admin_endpoint_with(process_var("SERIALMINT_ADMIN_ENDPOINT"))
}

fn read_admin_endpoint_with(
    process: Result<String, std::env::VarError>,
) -> Result<Option<String>, String> {
    match process {
        Ok(value) if value.is_empty() => Err("SERIALMINT_ADMIN_ENDPOINT: empty".to_owned()),
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err("SERIALMINT_ADMIN_ENDPOINT: not UTF-8".to_owned())
        },
    }
}

pub(crate) fn default_admin_ca_cert_path() -> Result<Option<std::path::PathBuf>, String> {
    default_admin_ca_cert_path_with(process_var_os)
}

fn default_admin_ca_cert_path_with(
    read: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Option<std::path::PathBuf>, String> {
    match read("SERIALMINT_ADMIN_CA_CERT") {
        Some(path) if path.is_empty() => Err("SERIALMINT_ADMIN_CA_CERT: empty".to_owned()),
        Some(path) => Ok(Some(std::path::PathBuf::from(path))),
        None => Ok(None),
    }
}

pub(crate) fn default_admin_session_path() -> Result<std::path::PathBuf, String> {
    default_admin_session_path_with(process_var_os)
}

fn default_admin_session_path_with(
    read: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<std::path::PathBuf, String> {
    if let Some(path) = read("SERIALMINT_ADMIN_SESSION")
        && !path.is_empty()
    {
        return Ok(std::path::PathBuf::from(path));
    }
    if let Some(dir) = read("XDG_RUNTIME_DIR")
        && !dir.is_empty()
    {
        return Ok(std::path::PathBuf::from(dir).join("serialmint-admin.token"));
    }
    if let Some(dir) = read("HOME")
        && !dir.is_empty()
    {
        return Ok(std::path::PathBuf::from(dir).join(".config/serialmint/admin.token"));
    }
    Err("set --session-file, SERIALMINT_ADMIN_SESSION, XDG_RUNTIME_DIR, or HOME".to_owned())
}

#[cfg(test)]
mod tests {
    fn process(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Result<String, std::env::VarError> {
        let pairs: std::collections::BTreeMap<String, String> =
            pairs.iter().map(|&(key, value)| (key.to_owned(), value.to_owned())).collect();
        move |key| pairs.get(key).cloned().ok_or(std::env::VarError::NotPresent)
    }

    fn entry(value: &str, file: crate::environment::SettingsFile) -> crate::environment::Entry {
        crate::environment::Entry { value: zeroize::Zeroizing::new(value.to_owned()), file }
    }

    fn files(text: &str) -> std::collections::BTreeMap<String, crate::environment::Entry> {
        crate::environment::layer(
            crate::environment::parse(crate::environment::SettingsFile::Base, text).unwrap(),
            std::collections::BTreeMap::new(),
        )
    }

    fn secret<P: crate::environment::Process>(
        sources: &mut crate::environment::Sources<P>,
        key: &str,
    ) -> Result<String, String> {
        sources.secret::<String>(key).map(|secret| secret.0)
    }

    #[test]
    fn the_tracked_file_and_a_database_url_are_every_setting() {
        let files = files(include_str!("../.env"));
        let process = process(&[
            ("DATABASE_URL", "postgres://localhost/serialmint"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ]);

        let settings = crate::environment::Settings::from_sources(
            crate::environment::Sources::new(files, process),
        )
        .unwrap();
        assert!(settings.allow_tracked_dev_keys);
        assert_eq!(format!("{:?}", settings.database_url), "Secret(..)");
        assert_eq!(settings.telemetry.service_name, "serialmint");
        assert_eq!(settings.telemetry.endpoints, telemetry::Endpoints::default());
        assert_eq!(settings.trusted_proxies, features::forwarded::TrustedProxies::none());
        assert_eq!(settings.relying_party.id(), "localhost");
        assert_eq!(settings.relying_party.origin(), "http://localhost");
    }

    #[test]
    fn the_operator_info_is_unset_unless_set_and_read_whole_when_set() {
        let read = |pairs: &[(&str, &str)]| {
            let base = [
                ("DATABASE_URL", "postgres://localhost/serialmint"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
            ];
            let pairs: Vec<_> = base.iter().chain(pairs).copied().collect();
            crate::environment::Settings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&pairs),
            ))
            .map(|settings| settings.operator_info)
        };

        assert_eq!(read(&[]).unwrap(), features::info::OperatorInfo::default());
        let every = [
            ("MINT_NAME", "Example Mint"),
            ("MINT_DESCRIPTION", "A Cashu mint"),
            ("MINT_DESCRIPTION_LONG", "A Cashu mint, on Lightning, for sats\nSecond line"),
            ("MINT_CONTACT", "email:operator@example.com,nostr:npub1operator"),
            ("MINT_MOTD", "Maintenance at noon\nBack at 13:00 UTC"),
            ("MINT_ICON_URL", "https://mint.example.com/icon.svg"),
            ("MINT_URLS", "https://mint.example.com,http://mintxyz.onion"),
            ("MINT_TOS_URL", "https://mint.example.com/tos"),
        ];
        let expected = features::info::OperatorInfo {
            name: Some("Example Mint".parse().unwrap()),
            description: Some("A Cashu mint".parse().unwrap()),
            description_long: Some(
                "A Cashu mint, on Lightning, for sats\nSecond line".parse().unwrap(),
            ),
            contact: Some("email:operator@example.com,nostr:npub1operator".parse().unwrap()),
            motd: Some("Maintenance at noon\nBack at 13:00 UTC".parse().unwrap()),
            icon_url: Some("https://mint.example.com/icon.svg".parse().unwrap()),
            urls: Some("https://mint.example.com,http://mintxyz.onion".parse().unwrap()),
            tos_url: Some("https://mint.example.com/tos".parse().unwrap()),
        };
        assert_eq!(read(&every).unwrap(), expected);

        for (key, _) in every {
            assert_eq!(read(&[(key, "")]).unwrap_err(), format!("{key}: empty"));
        }
        for (key, value) in [
            ("MINT_NAME", "line\nfeed"),
            ("MINT_DESCRIPTION", "line\nfeed"),
            ("MINT_DESCRIPTION_LONG", "line\r\nfeed"),
            ("MINT_MOTD", "line\r\nfeed"),
        ] {
            assert_eq!(
                read(&[(key, value)]).unwrap_err(),
                format!("{key}: {}", features::info::InfoError::Control),
                "{key}"
            );
        }
    }

    #[test]
    fn an_operator_info_setting_past_its_bound_fails_the_boot() {
        let over = |bytes_max: usize| "x".repeat(bytes_max + 1);
        let long_url = format!("https://example.com/{}", over(features::info::URL_BYTES_MAX));
        let many_urls = (0..=features::info::URLS_MAX)
            .map(|index| format!("https://example.com/{index}"))
            .collect::<Vec<_>>()
            .join(",");
        let many_contacts = (0..=features::info::CONTACTS_MAX)
            .map(|index| format!("email:{index}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        let refused = [
            ("MINT_NAME", over(features::info::NAME_BYTES_MAX)),
            ("MINT_DESCRIPTION", over(features::info::DESCRIPTION_BYTES_MAX)),
            ("MINT_DESCRIPTION_LONG", over(features::info::DESCRIPTION_LONG_BYTES_MAX)),
            ("MINT_MOTD", over(features::info::MOTD_BYTES_MAX)),
            ("MINT_ICON_URL", long_url.clone()),
            ("MINT_TOS_URL", long_url.clone()),
            ("MINT_URLS", long_url),
            ("MINT_URLS", many_urls),
            ("MINT_CONTACT", many_contacts),
            ("MINT_CONTACT", format!("email:{}", over(features::info::CONTACT_INFO_BYTES_MAX))),
        ];
        for (key, value) in refused {
            let pairs = [
                ("DATABASE_URL", "postgres://localhost/serialmint"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
                (key, &value),
            ];
            let error = crate::environment::Settings::from_sources(
                crate::environment::Sources::new(files(include_str!("../.env")), process(&pairs)),
            )
            .err()
            .unwrap();
            assert!(error.starts_with(&format!("{key}: ")), "{error}");
            assert!(error.contains(" at most "), "{error}");
        }
    }

    #[test]
    fn an_invalid_database_url_is_refused_in_settings_without_printing_it() {
        let bad_url = "postgres://postgres:hunter2@127.0.0.1:not-a-port/serialmint";
        let error = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&[("DATABASE_URL", bad_url), ("ALLOW_TRACKED_DEV_KEYS", "true")]),
        ))
        .err()
        .unwrap();
        assert!(error.starts_with("DATABASE_URL: "), "{error}");
        assert!(!error.contains("hunter2"), "{error}");
    }

    #[test]
    fn the_relying_party_is_its_id_and_an_origin_on_it_and_a_bad_pair_is_named() {
        let relying_party = |text: &str| {
            let mut sources = crate::environment::Sources::new(files(text), process(&[]));
            let mut errors = crate::environment::Errors::default();
            let value = sources.relying_party(&mut errors);
            errors.finish().map(|()| value.unwrap()).map_err(String::from)
        };

        let read = relying_party(
            "WEBAUTHN_RELYING_PARTY_ID=example.com\nWEBAUTHN_ORIGIN=https://admin.example.com",
        )
        .unwrap();
        assert_eq!((read.id(), read.origin()), ("example.com", "https://admin.example.com"));
        let error = relying_party(
            "WEBAUTHN_RELYING_PARTY_ID=example.com\nWEBAUTHN_ORIGIN=https://example.org",
        )
        .unwrap_err();
        assert_eq!(
            error,
            format!(
                "WEBAUTHN_RELYING_PARTY_ID=example.com, WEBAUTHN_ORIGIN=https://example.org: {}",
                webauthn::NotARelyingParty
            )
        );
        let missing = relying_party("WEBAUTHN_RELYING_PARTY_ID=example.com").unwrap_err();
        assert_eq!(missing, "WEBAUTHN_ORIGIN: not set");
        let both_missing = relying_party("").unwrap_err();
        assert_eq!(both_missing, "WEBAUTHN_RELYING_PARTY_ID: not set\nWEBAUTHN_ORIGIN: not set");
    }

    #[test]
    fn an_opentelemetry_setting_is_unset_where_it_is_missing_or_empty() {
        let files = || files("OTEL_IN_FILE=otlp\nOTEL_EMPTY_IN_FILE=");
        let mut sources = crate::environment::Sources::new(
            files(),
            process(&[("OTEL_IN_PROCESS", "none"), ("OTEL_EMPTY_IN_PROCESS", "")]),
        );
        assert_eq!(sources.optional("OTEL_IN_FILE"), Ok(Some(telemetry::LogsExporter::Otlp)));
        assert_eq!(sources.optional("OTEL_IN_PROCESS"), Ok(Some(telemetry::LogsExporter::None)));
        for unset in ["OTEL_EMPTY_IN_FILE", "OTEL_EMPTY_IN_PROCESS", "OTEL_IN_NEITHER"] {
            assert_eq!(sources.optional::<telemetry::LogsExporter>(unset), Ok(None), "{unset}");
        }
        let mut errors = crate::environment::Errors::default();
        sources.finish(&mut errors);
        errors.finish().unwrap();

        let mut sources = crate::environment::Sources::new(
            files(),
            process(&[("OTEL_IN_FILE", "none"), ("OTEL_EMPTY_IN_FILE", "")]),
        );
        assert_eq!(sources.optional("OTEL_IN_FILE"), Ok(Some(telemetry::LogsExporter::None)));
        assert_eq!(sources.optional::<telemetry::LogsExporter>("OTEL_EMPTY_IN_FILE"), Ok(None));

        let mut sources =
            crate::environment::Sources::new(files(), process(&[("OTEL_BAD", "console")]));
        let error = sources.optional::<telemetry::LogsExporter>("OTEL_BAD").unwrap_err();
        assert_eq!(error, "OTEL_BAD=console: otlp or none");
    }

    #[test]
    fn the_exporters_headers_are_a_secret() {
        let mut sources = crate::environment::Sources::new(
            files("OTEL_BAD=authorization=hunter2%\nOTEL_GOOD=authorization=Basic%20hunter2"),
            process(&[]),
        );
        let error = sources.optional_secret::<telemetry::Headers>("OTEL_BAD").unwrap_err();
        assert_eq!(error, "OTEL_BAD: a % in a value is two hex digits of UTF-8");
        let headers = sources.optional_secret::<telemetry::Headers>("OTEL_GOOD").unwrap().unwrap();
        assert_eq!(format!("{headers:?}"), "Secret(..)");
        assert!(matches!(sources.optional_secret::<telemetry::Headers>("OTEL_UNSET"), Ok(None)));

        let text = include_str!("../.env").replace(
            "OTEL_EXPORTER_OTLP_HEADERS=\n",
            "OTEL_EXPORTER_OTLP_HEADERS=authorization=Basic%20hunter2\n",
        );
        let process = process(&[
            ("DATABASE_URL", "postgres://serialmint:hunter2@localhost/serialmint"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ]);
        let settings = crate::environment::Settings::from_sources(
            crate::environment::Sources::new(files(&text), process),
        )
        .unwrap();
        let shown = format!("{:?} {:?}", settings.database_url, settings.telemetry);
        assert!(shown.contains(r#"headers: Headers(["authorization"])"#), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    #[test]
    fn a_signals_own_headers_are_refused() {
        let database = ("DATABASE_URL", "postgres://localhost/serialmint");
        let allow = ("ALLOW_TRACKED_DEV_KEYS", "true");
        for key in crate::environment::SIGNAL_HEADERS {
            let pairs = [database, allow, (key, "authorization=Basic%20hunter2")];
            let environment = process(&pairs);
            let sources =
                crate::environment::Sources::new(files(include_str!("../.env")), environment);
            let Err(error) = crate::environment::Settings::from_sources(sources) else {
                panic!("{key}")
            };
            assert_eq!(
                error,
                format!("{key}: every signal's headers are OTEL_EXPORTER_OTLP_HEADERS")
            );

            let pairs = [database, allow, (key, "")];
            let environment = process(&pairs);
            let sources =
                crate::environment::Sources::new(files(include_str!("../.env")), environment);
            assert!(crate::environment::Settings::from_sources(sources).is_ok(), "{key}");
        }
    }

    #[test]
    fn logs_that_are_off_have_no_endpoint_of_their_own() {
        let logs = |exporter: &str, own: &str| {
            let text = include_str!("../.env")
                .replace("OTEL_LOGS_EXPORTER=otlp\n", &format!("OTEL_LOGS_EXPORTER={exporter}\n"))
                .replace(
                    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT=\n",
                    &format!("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT={own}\n"),
                );
            let mut sources = crate::environment::Sources::new(files(&text), process(&[]));
            let mut errors = crate::environment::Errors::default();
            let value = sources.logs(&mut errors);
            errors.finish().map(|()| value.unwrap()).map_err(String::from)
        };
        let loki: telemetry::Endpoint = "http://loki/otlp".parse().unwrap();
        assert_eq!(logs("otlp", ""), Ok(telemetry::Logs::Otlp(None)));
        assert_eq!(logs("otlp", "http://loki/otlp"), Ok(telemetry::Logs::Otlp(Some(loki))));
        assert_eq!(logs("none", ""), Ok(telemetry::Logs::Off));
        assert_eq!(
            logs("none", "http://loki/otlp").unwrap_err(),
            "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT: set, and OTEL_LOGS_EXPORTER=none sends no logs",
        );
    }

    #[test]
    #[should_panic = "GRPC_SOCKET: empty is unset for the spec's variables alone"]
    fn only_a_spec_variable_may_be_unset() {
        let mut sources = crate::environment::Sources::new(files("GRPC_SOCKET="), process(&[]));
        let _unread = sources.optional::<std::net::SocketAddr>("GRPC_SOCKET");
    }

    #[test]
    fn a_line_is_empty_a_comment_or_a_key_and_its_value() {
        let text = "\
# a comment
A=plain

B='with spaces, # and $HOME and \\ and \"'
C=
D=postgres://host/db?options=-c%20x=y
#E=commented out
";
        let entries =
            crate::environment::parse(crate::environment::SettingsFile::Base, text).unwrap();
        let values: Vec<_> =
            entries.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
        assert_eq!(
            values,
            [
                ("A", "plain"),
                ("B", "with spaces, # and $HOME and \\ and \""),
                ("C", ""),
                ("D", "postgres://host/db?options=-c%20x=y"),
            ],
        );
    }

    #[test]
    fn a_double_quoted_value_is_its_text_with_the_escapes_read() {
        let long = "x".repeat(4096);
        let read = [
            (r#""secret""#, "secret"),
            (r#""""#, ""),
            (r#""Alice's Mint""#, "Alice's Mint"),
            (r#""a \"quoted\" \$var \\ path""#, r#"a "quoted" $var \ path"#),
            (r#"" # not a comment = `é` 🥜 ""#, " # not a comment = `é` 🥜 "),
            (r#""first\nsecond""#, "first\nsecond"),
            (r#""\\n""#, r"\n"),
            (r#""\\""#, r"\"),
            (r#""\"""#, "\""),
            (&format!("\"{long}\""), &long),
        ];
        for (raw, expected) in read {
            for ending in ["", "\n", "\r\n"] {
                let entries = crate::environment::parse(
                    crate::environment::SettingsFile::Override,
                    &format!("A={raw}{ending}"),
                )
                .unwrap();
                assert_eq!(entries["A"].as_str(), expected, "{raw}{ending:?}");
            }
        }
    }

    #[test]
    fn a_line_that_could_mean_two_things_is_refused() {
        let refused = [
            ("A", "1: not KEY=value"),
            (" A=1", "1: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
            ("=1", "1: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
            ("a=1", "1: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
            ("1A=1", "1: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
            ("export A=1", "1: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
            ("A =1", "1: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
        ];
        for (line, error) in refused {
            assert_eq!(
                crate::environment::parse(crate::environment::SettingsFile::Override, line)
                    .unwrap_err()
                    .0,
                [format!("{}:{error}", crate::environment::SettingsFile::Override)],
                "{line}"
            );
        }

        let refused = [
            ("secret ", crate::environment::ValueError::Plain),
            (" secret", crate::environment::ValueError::Plain),
            (" \"secret\"", crate::environment::ValueError::Plain),
            ("se\tcret", crate::environment::ValueError::Plain),
            ("secret#x", crate::environment::ValueError::Plain),
            ("$secret", crate::environment::ValueError::Plain),
            ("se\\cret", crate::environment::ValueError::Plain),
            ("se'cret", crate::environment::ValueError::Plain),
            ("secret'", crate::environment::ValueError::Plain),
            ("secret\"", crate::environment::ValueError::Plain),
            ("'secret", crate::environment::ValueError::SingleQuoted),
            ("'sec'ret'", crate::environment::ValueError::SingleQuoted),
            ("'secret' # why", crate::environment::ValueError::SingleQuoted),
            ("'secret\"", crate::environment::ValueError::SingleQuoted),
            ("'", crate::environment::ValueError::SingleQuoted),
            ("\"", crate::environment::ValueError::Unclosed),
            ("\"secret", crate::environment::ValueError::Unclosed),
            ("\"secret'", crate::environment::ValueError::Unclosed),
            ("\"secret\\\"", crate::environment::ValueError::Unclosed),
            ("\"secret\\", crate::environment::ValueError::Unclosed),
            ("\"sec\"ret\"", crate::environment::ValueError::PastQuote),
            ("\"secret\" # why", crate::environment::ValueError::PastQuote),
            ("\"secret\" ", crate::environment::ValueError::PastQuote),
            ("\"\"\"", crate::environment::ValueError::PastQuote),
            ("\"$secret\"", crate::environment::ValueError::Dollar),
            ("\"${SECRET}\"", crate::environment::ValueError::Dollar),
            ("\"$(secret)\"", crate::environment::ValueError::Dollar),
            ("\"secret$\"", crate::environment::ValueError::Dollar),
            ("\"\\\\$secret\"", crate::environment::ValueError::Dollar),
            ("\"se\\qcret\"", crate::environment::ValueError::Escape),
            ("\"se\\'cret\"", crate::environment::ValueError::Escape),
            ("\"se\\Ncret\"", crate::environment::ValueError::Escape),
            ("\"se\\tcret\"", crate::environment::ValueError::Escape),
            ("\"se\\rcret\"", crate::environment::ValueError::Escape),
        ];
        for (value, error) in refused {
            assert_eq!(crate::environment::unquote(value).unwrap_err(), error, "{value}");
            assert!(!error.to_string().contains("cret"), "{error}");
        }
    }

    #[test]
    fn a_refused_value_is_told_how_to_be_written() {
        let escapes = r#"in "...", write " as \", \ as \\, $ as \$ and a line break as \n"#;
        for (error, expected) in [
            (
                crate::environment::ValueError::Plain,
                r#"a value with whitespace, ", #, $ or \ goes in '...', and one with a ' in "...""#
                    .to_owned(),
            ),
            (
                crate::environment::ValueError::SingleQuoted,
                "a value that starts with ' ends its line with ' and holds no other ', \
                 so one with a ' goes in \"...\""
                    .to_owned(),
            ),
            (crate::environment::ValueError::Unclosed, format!("no closing \": {escapes}")),
            (
                crate::environment::ValueError::PastQuote,
                format!("text or whitespace after the closing \": {escapes}"),
            ),
            (crate::environment::ValueError::Dollar, format!("an unescaped $: {escapes}")),
            (crate::environment::ValueError::Escape, format!("an unknown escape: {escapes}")),
        ] {
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn every_wrong_line_of_a_file_is_named() {
        let text = "# first\nA=1\nB=two words\n\nC\nd=4\nE=\"$5\"\nF='6'\nB=7\nE=8 8";
        let errors = crate::environment::parse(crate::environment::SettingsFile::Override, text)
            .unwrap_err();
        let file = crate::environment::SettingsFile::Override;
        let plain = crate::environment::ValueError::Plain;
        let dollar = crate::environment::ValueError::Dollar;
        let expected = [
            format!("{file}:3: B: {plain}"),
            format!("{file}:5: not KEY=value"),
            format!("{file}:6: a key is A-Z, 0-9 and _, and doesn't start with a digit"),
            format!("{file}:7: E: {dollar}"),
            format!("{file}:9: B: set twice"),
            format!("{file}:10: E: set twice"),
            format!("{file}:10: E: {plain}"),
        ];
        assert_eq!(errors.0, expected);
        assert_eq!(String::from(errors), expected.join("\n"));
    }

    #[test]
    fn a_key_set_twice_in_a_file_is_refused() {
        let errors =
            crate::environment::parse(crate::environment::SettingsFile::Base, "A=1\nB=2\nA=1")
                .unwrap_err();
        assert_eq!(
            errors.0,
            [format!("{}:3: A: set twice", crate::environment::SettingsFile::Base)]
        );
    }

    #[test]
    fn an_override_changes_base_keys_and_can_define_new_keys() {
        let base =
            crate::environment::parse(crate::environment::SettingsFile::Base, "A=1\nB=2").unwrap();
        let over = crate::environment::parse(
            crate::environment::SettingsFile::Override,
            "B=3\nDATABASE_URL=postgres://localhost/serialmint",
        )
        .unwrap();

        let layered = crate::environment::layer(base, over);
        assert_eq!(
            layered.into_iter().collect::<Vec<_>>(),
            [
                ("A".to_owned(), entry("1", crate::environment::SettingsFile::Base)),
                ("B".to_owned(), entry("3", crate::environment::SettingsFile::Override)),
                (
                    "DATABASE_URL".to_owned(),
                    entry(
                        "postgres://localhost/serialmint",
                        crate::environment::SettingsFile::Override,
                    ),
                ),
            ],
        );
    }

    #[test]
    fn process_environment_overrides_override_file_and_base_file() {
        let base = crate::environment::parse(
            crate::environment::SettingsFile::Base,
            "ONLY_BASE=1\nOVERRIDDEN=2\nALL_THREE=3",
        )
        .unwrap();
        let over = crate::environment::parse(
            crate::environment::SettingsFile::Override,
            "OVERRIDDEN=20\nALL_THREE=30\nONLY_OVER=40",
        )
        .unwrap();
        let mut sources = crate::environment::Sources::new(
            crate::environment::layer(base, over),
            process(&[("ALL_THREE", "300"), ("ONLY_PROCESS", "500")]),
        );

        assert_eq!(secret(&mut sources, "ONLY_BASE").unwrap(), "1");
        assert_eq!(secret(&mut sources, "OVERRIDDEN").unwrap(), "20");
        assert_eq!(secret(&mut sources, "ALL_THREE").unwrap(), "300");
        assert_eq!(secret(&mut sources, "ONLY_OVER").unwrap(), "40");
        assert_eq!(secret(&mut sources, "ONLY_PROCESS").unwrap(), "500");
        assert_eq!(secret(&mut sources, "IN_NEITHER").unwrap_err(), "IN_NEITHER: not set");
        let mut errors = crate::environment::Errors::default();
        sources.finish(&mut errors);
        errors.finish().unwrap();

        let not_unicode = |_: &str| Err(std::env::VarError::NotUnicode("\u{FFFD}".into()));
        let mut sources = crate::environment::Sources::new(files("IN_FILE=1"), not_unicode);
        assert_eq!(secret(&mut sources, "IN_FILE").unwrap_err(), "IN_FILE: not UTF-8");
        let mut errors = crate::environment::Errors::default();
        sources.finish(&mut errors);
        errors.finish().unwrap();
    }

    #[test]
    fn an_empty_value_is_refused_from_either_source() {
        let mut sources =
            crate::environment::Sources::new(files("IN_FILE="), process(&[("IN_PROCESS", "")]));
        assert_eq!(secret(&mut sources, "IN_FILE").unwrap_err(), "IN_FILE: empty");
        assert_eq!(secret(&mut sources, "IN_PROCESS").unwrap_err(), "IN_PROCESS: empty");
    }

    #[test]
    fn a_setting_is_read_into_its_type_and_a_bad_value_is_named() {
        let mut sources = crate::environment::Sources::new(
            files("ADDRESS=127.0.0.1:80\nBAD=eighty"),
            process(&[]),
        );

        assert_eq!(
            sources.parse::<std::net::SocketAddr>("ADDRESS").unwrap(),
            std::net::SocketAddr::from(([127, 0, 0, 1], 80))
        );
        let error = sources.parse::<std::net::SocketAddr>("BAD").unwrap_err();
        assert_eq!(error, "BAD=eighty: invalid socket address syntax");
    }

    #[test]
    fn a_secret_is_never_printed() {
        let mut sources =
            crate::environment::Sources::new(files("PORT=hunter2\nURL=hunter2"), process(&[]));

        let error = sources.key::<u16>("PORT").unwrap_err();
        assert_eq!(error, "PORT: invalid digit found in string");
        let read = sources.secret::<String>("URL").unwrap();
        assert_eq!(format!("{read:?}"), "Secret(..)");
    }

    #[test]
    fn tracked_keys_are_public_even_when_assigned_to_a_different_setting() {
        let tracked = files(include_str!("../.env"));
        for (key, other) in [
            ("CIPHER_KEY_TOTP", "CIPHER_KEY_REGULAR"),
            ("MINT_SEED", "BLIND_INDEX_KEY"),
            ("BLIND_INDEX_KEY", "MINT_SEED"),
        ] {
            let value = tracked[other].value.as_str();
            let pairs = [(key, value)];
            let mut sources = crate::environment::Sources::new(files(""), process(&pairs));
            let error = sources.key::<String>(key).unwrap_err();
            assert!(error.contains("tracked development key"), "{error}");
            assert!(!error.contains(value));
        }
    }

    #[test]
    fn a_tracked_dev_key_is_refused_across_all_sources_unless_opted_in() {
        assert_eq!(
            "true".parse::<crate::environment::AllowTrackedDevKeys>(),
            Ok(crate::environment::AllowTrackedDevKeys(true))
        );
        assert_eq!(
            "false".parse::<crate::environment::AllowTrackedDevKeys>(),
            Ok(crate::environment::AllowTrackedDevKeys(false))
        );
        assert_eq!(
            "maybe".parse::<crate::environment::AllowTrackedDevKeys>(),
            Err("true or false")
        );

        let tracked = crate::environment::parse(
            crate::environment::SettingsFile::Base,
            include_str!("../.env"),
        )
        .unwrap();
        for key in [
            "CIPHER_KEY_SENSITIVE",
            "CIPHER_KEY_REGULAR",
            "CIPHER_KEY_TOTP",
            "CIPHER_KEY_ADMIN_LOG",
            "BLIND_INDEX_KEY",
            "MINT_SEED",
            "LND_MACAROON",
            "LND_TLS_CERT",
        ] {
            let value = tracked[key].as_str();
            let expected = format!(
                "{key}: uses a tracked development key from {}, which is blocked by default: set \
                 your own in {} or the process environment, or set ALLOW_TRACKED_DEV_KEYS=true \
                 for isolated local development",
                crate::environment::SettingsFile::Base,
                crate::environment::SettingsFile::Override,
            );

            let pairs = [(key, value)];
            let mut sources = crate::environment::Sources::new(
                std::collections::BTreeMap::new(),
                process(&pairs),
            );
            assert_eq!(sources.key::<String>(key).unwrap_err(), expected, "{key} process");

            let text = format!("{key}={value}");
            let mut sources = crate::environment::Sources::new(files(&text), process(&[]));
            assert_eq!(sources.key::<String>(key).unwrap_err(), expected, "{key} base");

            let over = crate::environment::parse(crate::environment::SettingsFile::Override, &text)
                .unwrap();
            let mut sources = crate::environment::Sources::new(
                crate::environment::layer(std::collections::BTreeMap::new(), over),
                process(&[]),
            );
            assert_eq!(sources.key::<String>(key).unwrap_err(), expected, "{key} override");

            let mut sources = crate::environment::Sources::new(
                files(&text),
                process(&[("ALLOW_TRACKED_DEV_KEYS", "false")]),
            );
            let mut errors = crate::environment::Errors::default();
            sources.read_allow_tracked_dev_keys(&mut errors);
            errors.finish().unwrap();
            assert_eq!(sources.key::<String>(key).unwrap_err(), expected, "{key} opt-out");

            let mut sources = crate::environment::Sources::new(
                files(&text),
                process(&[("ALLOW_TRACKED_DEV_KEYS", "true")]),
            );
            let mut errors = crate::environment::Errors::default();
            sources.read_allow_tracked_dev_keys(&mut errors);
            errors.finish().unwrap();
            assert_eq!(sources.key::<String>(key).unwrap().0, value, "{key} opt-in");

            let own = format!("{value}x");
            let pairs = [(key, own.as_str())];
            let mut sources = crate::environment::Sources::new(
                std::collections::BTreeMap::new(),
                process(&pairs),
            );
            assert_eq!(sources.key::<String>(key).unwrap().0, own, "{key} custom");
        }
    }

    #[test]
    fn a_key_in_a_file_that_nothing_reads_is_refused() {
        let base = crate::environment::parse(
            crate::environment::SettingsFile::Base,
            "READ=1\nUNREAD_BASE=2\nUNREAD_OVERRIDE=3",
        )
        .unwrap();
        let over = crate::environment::parse(
            crate::environment::SettingsFile::Override,
            "UNREAD_OVERRIDE=4",
        )
        .unwrap();
        let mut sources =
            crate::environment::Sources::new(crate::environment::layer(base, over), process(&[]));

        secret(&mut sources, "READ").unwrap();
        assert_eq!(secret(&mut sources, "READ").unwrap_err(), "READ: not set");
        let mut errors = crate::environment::Errors::default();
        sources.finish(&mut errors);
        assert_eq!(
            errors.finish().unwrap_err().0,
            [
                format!(
                    "{}: UNREAD_BASE: unknown or misspelled setting",
                    crate::environment::SettingsFile::Base
                ),
                format!(
                    "{}: UNREAD_OVERRIDE: unknown or misspelled setting",
                    crate::environment::SettingsFile::Override
                ),
            ]
        );

        let mut sources = crate::environment::Sources::new(files("READ=1"), process(&[]));
        secret(&mut sources, "READ").unwrap();
        let mut errors = crate::environment::Errors::default();
        sources.finish(&mut errors);
        errors.finish().unwrap();
    }

    #[test]
    fn all_missing_and_invalid_settings_are_reported_together_without_leaking_secrets() {
        let sources = crate::environment::Sources::new(
            std::collections::BTreeMap::new(),
            process(&[
                ("GRPC_SOCKET", "not-a-socket"),
                ("DATABASE_URL", "postgres://user:supersecret@127.0.0.1:badport/db"),
                ("BLIND_INDEX_KEY", "alsosecret"),
                ("PODS_MAX", "0"),
                ("DB_POOL_OUTBOX_MAX", "1"),
                ("DB_POOL_CRONS_MAX", "1"),
            ]),
        );

        let error = crate::environment::Settings::from_sources(sources).err().unwrap();
        assert!(error.contains("GRPC_SOCKET=not-a-socket:"), "{error}");
        assert!(error.contains("REST_SOCKET: not set"), "{error}");
        assert!(error.contains("DATABASE_URL: "), "{error}");
        assert!(error.contains("BLIND_INDEX_KEY: "), "{error}");
        assert!(error.contains("PODS_MAX: "), "{error}");
        assert!(error.contains("DB_POOL_OUTBOX_MAX=1: at least "), "{error}");
        assert!(error.contains("DB_POOL_CRONS_MAX=1: at least "), "{error}");
        assert!(error.contains("MINT_SEED: not set"), "{error}");
        assert!(!error.contains("supersecret"), "{error}");
        assert!(!error.contains("alsosecret"), "{error}");
    }

    #[test]
    fn admin_loaders_read_only_their_scoped_variables() {
        let blind_index_key = concat!(
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
            "gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+Pw=="
        );
        let base_pairs = [
            ("DATABASE_URL", "postgres://localhost/serialmint"),
            ("BLIND_INDEX_KEY", blind_index_key),
        ];
        let admin =
            crate::environment::AdminSettings::from_sources(crate::environment::Sources::new(
                std::collections::BTreeMap::new(),
                process(&base_pairs),
            ))
            .unwrap();
        assert_eq!(format!("{:?}", admin.database_url), "Secret(..)");

        let create_pairs = [
            base_pairs[0],
            base_pairs[1],
            ("CIPHER_KEY_SENSITIVE", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="),
            ("CIPHER_KEY_REGULAR", "HxwdHB0bGhkYFxYVFBMSERAPDg0MCwoJCAcGBQQDAgE="),
            ("CIPHER_KEY_TOTP", "VFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFQ="),
            ("CIPHER_KEY_ADMIN_LOG", "TExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTEw="),
        ];
        let created = crate::environment::AdminCreateSettings::from_sources(
            crate::environment::Sources::new(
                std::collections::BTreeMap::new(),
                process(&create_pairs),
            ),
        )
        .unwrap();
        assert_eq!(format!("{:?}", created.database_url), "Secret(..)");

        let missing = crate::environment::AdminCreateSettings::from_sources(
            crate::environment::Sources::new(std::collections::BTreeMap::new(), process(&[])),
        )
        .err()
        .unwrap();
        assert!(missing.contains("DATABASE_URL: not set"), "{missing}");
        assert!(missing.contains("CIPHER_KEY_SENSITIVE: not set"), "{missing}");
        assert!(missing.contains("BLIND_INDEX_KEY: not set"), "{missing}");
    }

    #[test]
    fn database_pool_sizes_default_and_accept_valid_overrides() {
        let default_settings =
            crate::environment::Settings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&[
                    ("DATABASE_URL", "postgres://localhost/serialmint"),
                    ("ALLOW_TRACKED_DEV_KEYS", "true"),
                ]),
            ))
            .unwrap();
        assert_eq!(default_settings.database_pools, crate::databases::PoolSizes::default());

        let custom = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&[
                ("DATABASE_URL", "postgres://localhost/serialmint"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
                ("PODS_MAX", "2"),
                ("DB_POOL_PUBLIC_MAX", "1"),
                ("DB_POOL_ADMIN_MAX", "1"),
                ("DB_POOL_OUTBOX_MAX", "24"),
                ("DB_POOL_CRONS_MAX", "10"),
            ]),
        ))
        .unwrap();
        assert_eq!(custom.database_pools.pods_max.get(), 2);
        assert_eq!(custom.database_pools.public.get().get(), 1);
        assert_eq!(custom.database_pools.admin.get().get(), 1);
        assert_eq!(custom.database_pools.outbox.get().get(), 24);
        assert_eq!(custom.database_pools.crons.get().get(), 10);

        let max = database_runtime::CONNECTIONS_MAX.to_string();
        let at_max = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&[
                ("DATABASE_URL", "postgres://localhost/serialmint"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
                ("DB_POOL_PUBLIC_MAX", &max),
            ]),
        ))
        .unwrap();
        assert_eq!(at_max.database_pools.public.get().get(), database_runtime::CONNECTIONS_MAX);

        let over = (database_runtime::CONNECTIONS_MAX + 1).to_string();
        let error = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&[
                ("DATABASE_URL", "postgres://localhost/serialmint"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
                ("DB_POOL_PUBLIC_MAX", &over),
            ]),
        ))
        .err()
        .unwrap();
        assert!(
            error.contains(&format!(
                "DB_POOL_PUBLIC_MAX={over}: at most {}",
                database_runtime::CONNECTIONS_MAX
            )),
            "{error}"
        );
    }

    #[test]
    fn the_mcp_listener_and_its_pool_exist_only_where_its_socket_is_set() {
        let read = |mcp_socket: &[(&'static str, &str)]| {
            let mut pairs = vec![
                ("DATABASE_URL", "postgres://localhost/serialmint"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
            ];
            pairs.extend_from_slice(mcp_socket);
            crate::environment::Settings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&pairs),
            ))
        };

        let unset = read(&[]).unwrap();
        assert_eq!(unset.listeners.mcp(), None);
        assert_eq!(unset.database_pools.mcp, crate::databases::McpPool::Unset);
        let required = unset.database_pools.connections_required();

        let set = read(&[("MCP_SOCKET", "127.0.0.1:4003")]).unwrap();
        assert_eq!(set.listeners.mcp(), Some("127.0.0.1:4003".parse().unwrap()));
        assert_eq!(set.database_pools.mcp, crate::databases::McpPool::Opened);
        assert_eq!(set.database_pools.connections_required(), required + 2);

        for malformed in ["", "localhost", "127.0.0.1", "mcp:4003"] {
            let error = read(&[("MCP_SOCKET", malformed)]).err().unwrap();
            assert!(error.contains("MCP_SOCKET"), "{error}");
        }
    }

    #[test]
    fn a_bad_lnd_endpoint_never_echoes_embedded_credentials() {
        let pairs = [("LND_ENDPOINT", "https://user:supersecret@127.0.0.1:10009")];
        let mut sources =
            crate::environment::Sources::new(std::collections::BTreeMap::new(), process(&pairs));
        let error =
            sources.secret::<serialmint::lightning::LndEndpoint>("LND_ENDPOINT").unwrap_err();
        assert_eq!(error, "LND_ENDPOINT: must not contain embedded credentials");
        assert!(!error.contains("supersecret"), "{error}");
    }

    #[test]
    fn read_admin_grpc_socket_prefers_process_env_and_falls_back_to_files() {
        let addr: std::net::SocketAddr = "127.0.0.1:50052".parse().unwrap();
        let parse_error = "not-a-socket".parse::<std::net::SocketAddr>().unwrap_err();
        let expected_parse_error = format!("ADMIN_GRPC_SOCKET=not-a-socket: {parse_error}");
        let from_env = crate::environment::read_admin_grpc_socket_with(
            Ok("127.0.0.1:50052".to_owned()),
            || panic!("files should not be read when env is set"),
        );
        assert_eq!(from_env, Ok(addr));
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(Ok(String::new()), || {
                panic!("files should not be read when env is empty")
            }),
            Err("ADMIN_GRPC_SOCKET: empty".to_owned()),
        );
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(Ok("not-a-socket".to_owned()), || {
                panic!("files should not be read when env is invalid")
            }),
            Err(expected_parse_error.clone()),
        );
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(
                Err(std::env::VarError::NotUnicode(std::ffi::OsString::from("bad"))),
                || panic!("files should not be read when env is not UTF-8"),
            ),
            Err("ADMIN_GRPC_SOCKET: not UTF-8".to_owned()),
        );
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(
                Err(std::env::VarError::NotPresent),
                || Ok(files("GRPC_SOCKET=127.0.0.1:50051\nADMIN_GRPC_SOCKET=127.0.0.1:50052")),
            ),
            Ok(addr),
        );
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(
                Err(std::env::VarError::NotPresent),
                || Ok(files("ADMIN_GRPC_SOCKET=not-a-socket")),
            ),
            Err(expected_parse_error),
        );
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(
                Err(std::env::VarError::NotPresent),
                || Ok(files("ADMIN_GRPC_SOCKET=")),
            ),
            Err("ADMIN_GRPC_SOCKET: empty".to_owned()),
        );
        assert_eq!(
            crate::environment::read_admin_grpc_socket_with(
                Err(std::env::VarError::NotPresent),
                || Ok(std::collections::BTreeMap::new()),
            ),
            Err("ADMIN_GRPC_SOCKET: not set".to_owned()),
        );
        let socket = crate::environment::read_admin_grpc_socket().unwrap();
        assert_ne!(socket.port(), 0);
    }

    #[test]
    fn default_admin_session_path_checks_explicit_then_xdg_then_home() {
        let read = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs.iter().find_map(|(k, v)| (*k == key).then(|| std::ffi::OsString::from(*v)))
            }
        };
        assert_eq!(
            crate::environment::default_admin_session_path_with(read(&[
                ("SERIALMINT_ADMIN_SESSION", "/custom/tok"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("HOME", "/home/op"),
            ])),
            Ok(std::path::PathBuf::from("/custom/tok")),
        );
        assert_eq!(
            crate::environment::default_admin_session_path_with(read(&[
                ("SERIALMINT_ADMIN_SESSION", ""),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("HOME", "/home/op"),
            ])),
            Ok(std::path::PathBuf::from("/run/user/1000/serialmint-admin.token")),
        );
        assert_eq!(
            crate::environment::default_admin_session_path_with(read(&[
                ("XDG_RUNTIME_DIR", ""),
                ("HOME", "/home/op"),
            ])),
            Ok(std::path::PathBuf::from("/home/op/.config/serialmint/admin.token")),
        );
        assert!(
            crate::environment::default_admin_session_path_with(read(&[("HOME", "")])).is_err()
        );
        let resolved = crate::environment::default_admin_session_path().unwrap();
        assert!(!resolved.as_os_str().is_empty());
    }

    const CHILD_ENV_MARKER: &str = "SERIALMINT_ENV_CHILD_TEST";

    fn run_child_test(name: &str, set: Option<(&str, &str)>, remove: &str) {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--ignored", "--nocapture"])
            .env(CHILD_ENV_MARKER, "1")
            .env_remove(remove);
        if let Some((key, value)) = set {
            command.env(key, value);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "child test {name} failed (status: {}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        );
        assert!(
            stdout.contains("1 passed"),
            "child test {name} did not run:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    #[test]
    #[ignore = "the child process of a test, which runs it with its environment"]
    fn child_read_admin_endpoint_unset() {
        if crate::environment::process_var_os(CHILD_ENV_MARKER).is_none() {
            return;
        }
        assert_eq!(crate::environment::read_admin_endpoint(), Ok(None));
    }

    #[test]
    #[ignore = "the child process of a test, which runs it with its environment"]
    fn child_read_admin_endpoint_set() {
        if crate::environment::process_var_os(CHILD_ENV_MARKER).is_none() {
            return;
        }
        assert_eq!(
            crate::environment::read_admin_endpoint(),
            Ok(Some("https://mint.example.com:443".to_owned())),
        );
    }

    #[test]
    #[ignore = "the child process of a test, which runs it with its environment"]
    fn child_default_admin_ca_cert_path_unset() {
        if crate::environment::process_var_os(CHILD_ENV_MARKER).is_none() {
            return;
        }
        assert_eq!(crate::environment::default_admin_ca_cert_path(), Ok(None));
    }

    #[test]
    #[ignore = "the child process of a test, which runs it with its environment"]
    fn child_default_admin_ca_cert_path_set() {
        if crate::environment::process_var_os(CHILD_ENV_MARKER).is_none() {
            return;
        }
        assert_eq!(
            crate::environment::default_admin_ca_cert_path(),
            Ok(Some(std::path::PathBuf::from("/etc/ssl/mint-ca.pem"))),
        );
    }

    #[test]
    fn read_admin_endpoint_reads_process_env_and_rejects_empty_or_non_utf8() {
        assert_eq!(
            crate::environment::read_admin_endpoint_with(Ok(
                "https://mint.example.com:443".to_owned()
            )),
            Ok(Some("https://mint.example.com:443".to_owned())),
        );
        assert_eq!(
            crate::environment::read_admin_endpoint_with(Err(std::env::VarError::NotPresent)),
            Ok(None),
        );
        assert_eq!(
            crate::environment::read_admin_endpoint_with(Ok(String::new())),
            Err("SERIALMINT_ADMIN_ENDPOINT: empty".to_owned()),
        );
        assert_eq!(
            crate::environment::read_admin_endpoint_with(Err(std::env::VarError::NotUnicode(
                std::ffi::OsString::from("bad"),
            ))),
            Err("SERIALMINT_ADMIN_ENDPOINT: not UTF-8".to_owned()),
        );
        run_child_test(
            "environment::tests::child_read_admin_endpoint_unset",
            None,
            "SERIALMINT_ADMIN_ENDPOINT",
        );
        run_child_test(
            "environment::tests::child_read_admin_endpoint_set",
            Some(("SERIALMINT_ADMIN_ENDPOINT", "https://mint.example.com:443")),
            "SERIALMINT_ADMIN_ENDPOINT",
        );
    }

    #[test]
    fn default_admin_ca_cert_path_reads_process_env_and_rejects_empty() {
        let read = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs.iter().find_map(|(k, v)| (*k == key).then(|| std::ffi::OsString::from(*v)))
            }
        };
        assert_eq!(
            crate::environment::default_admin_ca_cert_path_with(read(&[(
                "SERIALMINT_ADMIN_CA_CERT",
                "/etc/ssl/mint-ca.pem",
            )])),
            Ok(Some(std::path::PathBuf::from("/etc/ssl/mint-ca.pem"))),
        );
        assert_eq!(crate::environment::default_admin_ca_cert_path_with(read(&[])), Ok(None));
        assert_eq!(
            crate::environment::default_admin_ca_cert_path_with(read(&[(
                "SERIALMINT_ADMIN_CA_CERT",
                "",
            )])),
            Err("SERIALMINT_ADMIN_CA_CERT: empty".to_owned()),
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;

            let raw = std::ffi::OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]);
            let expected = std::path::PathBuf::from(raw.clone());
            assert_eq!(
                crate::environment::default_admin_ca_cert_path_with(|key| {
                    (key == "SERIALMINT_ADMIN_CA_CERT").then(|| raw.clone())
                }),
                Ok(Some(expected)),
            );
        }
        run_child_test(
            "environment::tests::child_default_admin_ca_cert_path_unset",
            None,
            "SERIALMINT_ADMIN_CA_CERT",
        );
        run_child_test(
            "environment::tests::child_default_admin_ca_cert_path_set",
            Some(("SERIALMINT_ADMIN_CA_CERT", "/etc/ssl/mint-ca.pem")),
            "SERIALMINT_ADMIN_CA_CERT",
        );
    }

    #[test]
    fn database_tls_cert_is_optional_and_attaches_to_server_and_admin_settings() {
        let base_pem = "\
-----BEGIN CERTIFICATE-----
MIIB2jCCAYCgAwIBAgICEAEwCgYIKoZIzj0EAwIwRjEfMB0GA1UECgwWbG5kIGF1
dG9nZW5lcmF0ZWQgY2VydDEjMCEGA1UEAwwac2VyaWFsbWludC10ZXN0LWxuZC1w
aW5uZWQwHhcNMjAwMTAxMDAwMDAwWhcNNDkxMjMxMjM1OTU5WjBGMR8wHQYDVQQK
DBZsbmQgYXV0b2dlbmVyYXRlZCBjZXJ0MSMwIQYDVQQDDBpzZXJpYWxtaW50LXRl
c3QtbG5kLXBpbm5lZDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABBIqqQU6jLpB
2YSueBNRjDE+Q7XV1DNIjtkT3pFRXjU96sKix4aJfCY+xE9i+nfs2gqbV4mIkcxt
reTXqEoeMSGjXjBcMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgKkMBoG
A1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAAATAdBgNVHQ4EFgQU/Ii7IkCg+TJDZHvo
Btzl19Pa8F8wCgYIKoZIzj0EAwIDSAAwRQIgOhkh5637I01w0UDiw8lElwsqvbgi
olkbfWkBjr3YAr4CIQD0rAqMtNNuA77AXRtPtbWz1IBQtBs9ihqjzFU6P0vIVg==
-----END CERTIFICATE-----
";
        let cert_b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, base_pem);
        let pairs = [
            ("DATABASE_URL", "postgres://localhost/serialmint?sslmode=require"),
            ("DATABASE_TLS_CERT", cert_b64.as_str()),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ];

        let settings = crate::environment::Settings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&pairs)),
        )
        .unwrap();
        assert!(settings.database_url.expose().tls_certificate().is_some());

        let admin = crate::environment::AdminSettings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&pairs)),
        )
        .unwrap();
        assert!(admin.database_url.expose().tls_certificate().is_some());

        let admin_create = crate::environment::AdminCreateSettings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&pairs)),
        )
        .unwrap();
        assert!(admin_create.database_url.expose().tls_certificate().is_some());

        let bad_pairs = [
            ("DATABASE_URL", "postgres://localhost/serialmint?sslmode=require"),
            ("DATABASE_TLS_CERT", "secret-invalid-ca-value"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ];
        let err = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&bad_pairs),
        ))
        .err()
        .unwrap();
        assert!(err.contains("DATABASE_TLS_CERT"), "{err}");
        assert!(!err.contains("secret-invalid-ca-value"), "{err}");

        let doctor = crate::environment::DoctorSettings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&bad_pairs)),
        );
        assert!(matches!(
            doctor.database_tls_certificate,
            crate::environment::OptionalTlsCertificate::Invalid
        ));
    }

    #[test]
    fn mint_and_melt_limits_default_and_validate_from_env() {
        let base = [
            ("DATABASE_URL", "postgres://localhost/serialmint?sslmode=require"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ];
        let defaults = crate::environment::Settings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&base)),
        )
        .unwrap();
        assert_eq!(defaults.mint_limits, features::mint::MintLimits::DEFAULT);
        assert_eq!(defaults.melt_limits, features::melt::MeltLimits::DEFAULT);

        let mut unset_files = files(include_str!("../.env"));
        for key in [
            "MINT_MIN_AMOUNT",
            "MINT_MAX_AMOUNT",
            "MINT_QUOTE_LIFE_SECONDS",
            "MELT_MIN_AMOUNT",
            "MELT_MAX_AMOUNT",
            "MELT_QUOTE_LIFE_SECONDS",
            "MELT_FEE_RESERVE_MIN",
            "MELT_FEE_RESERVE_PERCENT_DIVISOR",
        ] {
            assert!(unset_files.remove(key).is_some(), "{key}");
        }
        let unset = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            unset_files,
            process(&base),
        ))
        .unwrap();
        assert_eq!(unset.mint_limits, features::mint::MintLimits::DEFAULT);
        assert_eq!(unset.melt_limits, features::melt::MeltLimits::DEFAULT);

        let custom = [
            ("DATABASE_URL", "postgres://localhost/serialmint?sslmode=require"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
            ("MINT_MIN_AMOUNT", "5"),
            ("MINT_MAX_AMOUNT", "50000"),
            ("MINT_QUOTE_LIFE_SECONDS", "120"),
            ("MINT_LIABILITIES_MAX", "500000"),
            ("MELT_MIN_AMOUNT", "10"),
            ("MELT_MAX_AMOUNT", "25000"),
            ("MELT_QUOTE_LIFE_SECONDS", "240"),
            ("MELT_FEE_RESERVE_MIN", "7"),
            ("MELT_FEE_RESERVE_PERCENT_DIVISOR", "50"),
        ];
        let settings = crate::environment::Settings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&custom)),
        )
        .unwrap();
        assert_eq!(settings.mint_limits.min_amount(), 5);
        assert_eq!(settings.mint_limits.max_amount(), 50_000);
        assert_eq!(settings.mint_limits.liabilities_max(), std::num::NonZeroU64::new(500_000));
        assert_eq!(settings.mint_limits.quote_life(), std::time::Duration::from_mins(2));
        assert_eq!(settings.melt_limits.min_amount(), 10);
        assert_eq!(settings.melt_limits.max_amount(), 25_000);
        assert_eq!(settings.melt_limits.quote_life(), std::time::Duration::from_mins(4));
        assert_eq!(settings.melt_limits.fee_reserve(100), 7);
        assert_eq!(settings.melt_limits.fee_reserve(1_000), 20);

        for (key, value, expected_prefix) in [
            ("MINT_MIN_AMOUNT", "0", "MINT_MIN_AMOUNT: minimum amount must be at least 1"),
            (
                "MINT_MIN_AMOUNT",
                "2000000",
                "MINT_MIN_AMOUNT, MINT_MAX_AMOUNT: minimum amount must not exceed maximum amount",
            ),
            (
                "MINT_MAX_AMOUNT",
                "214748364801",
                "MINT_MAX_AMOUNT: maximum amount must not exceed 214748364800",
            ),
            ("MINT_LIABILITIES_MAX", "0", "MINT_LIABILITIES_MAX: "),
            ("MINT_LIABILITIES_MAX", "", "MINT_LIABILITIES_MAX: empty"),
            ("MINT_LIABILITIES_MAX", "none", "MINT_LIABILITIES_MAX: "),
            (
                "MINT_QUOTE_LIFE_SECONDS",
                "0",
                "MINT_QUOTE_LIFE_SECONDS: quote lifetime must be between 10s and 2592000s",
            ),
            (
                "MINT_QUOTE_LIFE_SECONDS",
                "9",
                "MINT_QUOTE_LIFE_SECONDS: quote lifetime must be between 10s and 2592000s",
            ),
            (
                "MINT_QUOTE_LIFE_SECONDS",
                "18446744073709551615",
                "MINT_QUOTE_LIFE_SECONDS: quote lifetime must be between 10s and 2592000s",
            ),
            ("MELT_MIN_AMOUNT", "0", "MELT_MIN_AMOUNT: minimum amount must be at least 1"),
            (
                "MELT_MIN_AMOUNT",
                "2000000",
                "MELT_MIN_AMOUNT, MELT_MAX_AMOUNT: minimum amount must not exceed maximum amount",
            ),
            (
                "MELT_MAX_AMOUNT",
                "214748364801",
                "MELT_MAX_AMOUNT: maximum amount must not exceed 214748364800",
            ),
            (
                "MELT_QUOTE_LIFE_SECONDS",
                "0",
                "MELT_QUOTE_LIFE_SECONDS: quote lifetime must be between 1s and 2592000s",
            ),
            (
                "MELT_QUOTE_LIFE_SECONDS",
                "18446744073709551615",
                "MELT_QUOTE_LIFE_SECONDS: quote lifetime must be between 1s and 2592000s",
            ),
            (
                "MELT_FEE_RESERVE_MIN",
                "214748364800",
                "MELT_MAX_AMOUNT, MELT_FEE_RESERVE_MIN, MELT_FEE_RESERVE_PERCENT_DIVISOR: \
                 maximum amount plus fee reserve must not exceed 214748364800",
            ),
            (
                "MELT_FEE_RESERVE_PERCENT_DIVISOR",
                "0",
                "MELT_FEE_RESERVE_PERCENT_DIVISOR: fee reserve percent divisor must be at least 1",
            ),
        ] {
            let invalid = [
                ("DATABASE_URL", "postgres://localhost/serialmint?sslmode=require"),
                ("ALLOW_TRACKED_DEV_KEYS", "true"),
                (key, value),
            ];
            let err = crate::environment::Settings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&invalid),
            ))
            .err()
            .unwrap();
            assert!(!err.contains("DATABASE_URL"), "{key}={value}: {err}");
            assert!(err.starts_with(expected_prefix), "{key}={value}: {err}");
        }
    }

    #[test]
    fn the_paying_macaroon_is_optional_and_never_empty_malformed_or_the_tracked_one() {
        let read = |allow: &str, pay_macaroon: Option<&str>| {
            let mut pairs = vec![
                ("DATABASE_URL", "postgres://localhost/serialmint?sslmode=require"),
                ("ALLOW_TRACKED_DEV_KEYS", allow),
            ];
            pairs.extend(pay_macaroon.map(|value| ("LND_PAY_MACAROON", value)));
            crate::environment::Settings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&pairs),
            ))
        };
        assert!(read("true", None).unwrap().lnd_pay_macaroon.is_none());
        let set = read("true", Some("0a0b0c0d")).unwrap().lnd_pay_macaroon;
        assert_eq!(format!("{set:?}"), "Some(Secret(..))");
        let refused = |allow, value| read(allow, Some(value)).err().unwrap();
        assert_eq!(refused("true", ""), "LND_PAY_MACAROON: empty");
        let malformed = refused("true", "not-a-macaroon");
        assert!(malformed.starts_with("LND_PAY_MACAROON: "), "{malformed}");
        assert!(!malformed.contains("not-a-macaroon"), "{malformed}");
        assert_eq!(
            refused("true", "00000000000000000000000000000000"),
            "LND_MACAROON, LND_PAY_MACAROON: the same macaroon, so payments aren't separate"
        );
        let tracked = refused("false", "00000000000000000000000000000000");
        assert!(
            tracked.contains("LND_PAY_MACAROON: uses a tracked development key from .env"),
            "{tracked}"
        );
        assert!(tracked.contains("ALLOW_TRACKED_DEV_KEYS=true"), "{tracked}");
        assert!(tracked.contains(".env.override"), "{tracked}");
    }

    #[test]
    fn quote_rate_limits_use_defaults_accept_overrides_and_reject_invalid_values() {
        let base = [
            ("DATABASE_URL", "postgres://localhost/serialmint"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ];
        let defaults = crate::environment::Settings::from_sources(
            crate::environment::Sources::new(files(include_str!("../.env")), process(&base)),
        )
        .unwrap();
        assert_eq!(defaults.quote_limits, handlers::rest::QuoteLimits::DEFAULT);

        let mut unset_files = files(include_str!("../.env"));
        let tracked_count = unset_files.len();
        unset_files.retain(|key, _| !key.contains("RATE_LIMIT_"));
        assert_eq!(tracked_count - unset_files.len(), 17);
        let unset = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            unset_files,
            process(&base),
        ))
        .unwrap();
        assert_eq!(unset.quote_limits, handlers::rest::QuoteLimits::DEFAULT);

        let overrides = [
            ("DATABASE_URL", "postgres://localhost/serialmint"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
            ("MINT_QUOTE_RATE_LIMIT_PER_IP_BURST", "3"),
            ("MINT_QUOTE_RATE_LIMIT_PER_IP_REFILL_MILLIS", "1500"),
            ("MINT_QUOTE_RATE_LIMIT_GLOBAL_BURST", "9"),
            ("MINT_QUOTE_RATE_LIMIT_GLOBAL_REFILL_MILLIS", "400"),
            ("MELT_QUOTE_RATE_LIMIT_PER_IP_BURST", "4"),
            ("MELT_QUOTE_RATE_LIMIT_PER_IP_REFILL_MILLIS", "800"),
            ("MELT_QUOTE_RATE_LIMIT_GLOBAL_BURST", "12"),
            ("MELT_QUOTE_RATE_LIMIT_GLOBAL_REFILL_MILLIS", "200"),
            ("MELT_RATE_LIMIT_PER_IP_BURST", "5"),
            ("MELT_RATE_LIMIT_PER_IP_REFILL_MILLIS", "7000"),
            ("MELT_RATE_LIMIT_GLOBAL_BURST", "15"),
            ("MELT_RATE_LIMIT_GLOBAL_REFILL_MILLIS", "600"),
            ("REQUEST_RATE_LIMIT_PER_IP_BURST", "50"),
            ("REQUEST_RATE_LIMIT_PER_IP_REFILL_MILLIS", "90"),
            ("REQUEST_RATE_LIMIT_GLOBAL_BURST", "500"),
            ("REQUEST_RATE_LIMIT_GLOBAL_REFILL_MILLIS", "3"),
            ("QUOTE_RATE_LIMIT_PER_IP_ENTRIES_MAX", "256"),
        ];
        let custom = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&overrides),
        ))
        .unwrap();
        assert_eq!(custom.quote_limits.mint.per_ip().burst().get(), 3);
        assert_eq!(
            custom.quote_limits.mint.per_ip().refill_interval(),
            std::time::Duration::from_millis(1_500)
        );
        assert_eq!(custom.quote_limits.mint.global().burst().get(), 9);
        assert_eq!(
            custom.quote_limits.mint.global().refill_interval(),
            std::time::Duration::from_millis(400)
        );
        assert_eq!(custom.quote_limits.melt.per_ip().burst().get(), 4);
        assert_eq!(
            custom.quote_limits.melt.per_ip().refill_interval(),
            std::time::Duration::from_millis(800)
        );
        assert_eq!(custom.quote_limits.melt.global().burst().get(), 12);
        assert_eq!(
            custom.quote_limits.melt.global().refill_interval(),
            std::time::Duration::from_millis(200)
        );
        assert_eq!(custom.quote_limits.mint.per_ip_entries_max().get(), 256);
        assert_eq!(custom.quote_limits.melt.per_ip_entries_max().get(), 256);
        for (limits, per_ip, global) in [
            (custom.quote_limits.melt_payment, (5, 7_000), (15, 600)),
            (custom.quote_limits.requests, (50, 90), (500, 3)),
        ] {
            let set = |bucket: handlers::rest::BucketConfig| {
                (bucket.burst().get(), bucket.refill_interval().as_millis())
            };
            assert_eq!(set(limits.per_ip()), per_ip);
            assert_eq!(set(limits.global()), global);
            assert_eq!(limits.per_ip_entries_max().get(), 256);
        }

        let over_entries = (handlers::rest::PER_IP_ENTRIES_LIMIT_MAX.get() + 1).to_string();
        let invalid = [
            ("DATABASE_URL", "postgres://localhost/serialmint"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
            ("MINT_QUOTE_RATE_LIMIT_PER_IP_BURST", "30"),
            ("MINT_QUOTE_RATE_LIMIT_GLOBAL_BURST", "10"),
            ("QUOTE_RATE_LIMIT_PER_IP_ENTRIES_MAX", over_entries.as_str()),
        ];
        let err = crate::environment::Settings::from_sources(crate::environment::Sources::new(
            files(include_str!("../.env")),
            process(&invalid),
        ))
        .err()
        .unwrap();
        assert!(err.contains("MINT_QUOTE_RATE_LIMIT_PER_IP_BURST"), "{err}");
        assert!(
            err.contains(&format!(
                "QUOTE_RATE_LIMIT_PER_IP_ENTRIES_MAX={over_entries}: at most {}",
                handlers::rest::PER_IP_ENTRIES_LIMIT_MAX
            )),
            "{err}"
        );
    }

    #[test]
    fn listener_socket_collisions_are_rejected_and_distinct_bindings_are_allowed() {
        let base = [
            ("DATABASE_URL", "postgres://localhost/serialmint"),
            ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ];
        let settings_with = |overrides: &[(&str, &str)]| {
            let pairs: Vec<_> = base.iter().chain(overrides).copied().collect();
            crate::environment::Settings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&pairs),
            ))
        };
        let doctor_with = |overrides: &[(&str, &str)]| {
            let pairs: Vec<_> = base.iter().chain(overrides).copied().collect();
            crate::environment::DoctorSettings::from_sources(crate::environment::Sources::new(
                files(include_str!("../.env")),
                process(&pairs),
            ))
        };

        let colliding_cases: [(&[(&str, &str)], &str); 21] = [
            (
                &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "127.0.0.1:8080")],
                "GRPC_SOCKET=127.0.0.1:8080, REST_SOCKET=127.0.0.1:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::1]:8080"), ("REST_SOCKET", "[::1]:8080")],
                "GRPC_SOCKET=[::1]:8080, REST_SOCKET=[::1]:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "0.0.0.0:8080"), ("REST_SOCKET", "127.0.0.1:8080")],
                "GRPC_SOCKET=0.0.0.0:8080, REST_SOCKET=127.0.0.1:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "0.0.0.0:8080")],
                "GRPC_SOCKET=127.0.0.1:8080, REST_SOCKET=0.0.0.0:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::]:8080"), ("REST_SOCKET", "[::1]:8080")],
                "GRPC_SOCKET=[::]:8080, REST_SOCKET=[::1]:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::1]:8080"), ("REST_SOCKET", "[::]:8080")],
                "GRPC_SOCKET=[::1]:8080, REST_SOCKET=[::]:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::]:8080"), ("REST_SOCKET", "127.0.0.1:8080")],
                "GRPC_SOCKET=[::]:8080, REST_SOCKET=127.0.0.1:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "[::]:8080")],
                "GRPC_SOCKET=127.0.0.1:8080, REST_SOCKET=[::]:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::]:8080"), ("REST_SOCKET", "0.0.0.0:8080")],
                "GRPC_SOCKET=[::]:8080, REST_SOCKET=0.0.0.0:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "0.0.0.0:8080"), ("REST_SOCKET", "[::]:8080")],
                "GRPC_SOCKET=0.0.0.0:8080, REST_SOCKET=[::]:8080: listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::ffff:127.0.0.1]:8080"), ("REST_SOCKET", "127.0.0.1:8080")],
                "GRPC_SOCKET=[::ffff:127.0.0.1]:8080, REST_SOCKET=127.0.0.1:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "[::ffff:127.0.0.1]:8080")],
                "GRPC_SOCKET=127.0.0.1:8080, REST_SOCKET=[::ffff:127.0.0.1]:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::ffff:127.0.0.1]:8080"), ("REST_SOCKET", "0.0.0.0:8080")],
                "GRPC_SOCKET=[::ffff:127.0.0.1]:8080, REST_SOCKET=0.0.0.0:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::ffff:0.0.0.0]:8080"), ("REST_SOCKET", "127.0.0.1:8080")],
                "GRPC_SOCKET=[::ffff:0.0.0.0]:8080, REST_SOCKET=127.0.0.1:8080: \
                 listener sockets collide",
            ),
            (
                &[
                    ("GRPC_SOCKET", "[::ffff:0.0.0.0]:8080"),
                    ("REST_SOCKET", "[::ffff:127.0.0.1]:8080"),
                ],
                "GRPC_SOCKET=[::ffff:0.0.0.0]:8080, REST_SOCKET=[::ffff:127.0.0.1]:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::ffff:127.0.0.1]:8080"), ("REST_SOCKET", "[::]:8080")],
                "GRPC_SOCKET=[::ffff:127.0.0.1]:8080, REST_SOCKET=[::]:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[fe80::1%1]:8080"), ("REST_SOCKET", "[fe80::1%1]:8080")],
                "GRPC_SOCKET=[fe80::1%1]:8080, REST_SOCKET=[fe80::1%1]:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[fe80::1]:8080"), ("REST_SOCKET", "[fe80::1%1]:8080")],
                "GRPC_SOCKET=[fe80::1]:8080, REST_SOCKET=[fe80::1%1]:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[fe80::1%1]:8080"), ("REST_SOCKET", "[fe80::1]:8080")],
                "GRPC_SOCKET=[fe80::1%1]:8080, REST_SOCKET=[fe80::1]:8080: \
                 listener sockets collide",
            ),
            (
                &[("GRPC_SOCKET", "[::1%1]:8080"), ("REST_SOCKET", "[::1%2]:8080")],
                "GRPC_SOCKET=[::1%1]:8080, REST_SOCKET=[::1%2]:8080: listener sockets collide",
            ),
            (
                &[("ADMIN_GRPC_SOCKET", "127.0.0.1:50052"), ("MCP_SOCKET", "0.0.0.0:50052")],
                "ADMIN_GRPC_SOCKET=127.0.0.1:50052, MCP_SOCKET=0.0.0.0:50052: \
                 listener sockets collide",
            ),
        ];

        for (overrides, expected) in colliding_cases {
            let error = settings_with(overrides).err().unwrap();
            assert_eq!(error, expected, "{overrides:?}");
            let doctor = doctor_with(overrides);
            assert_eq!(doctor.errors, vec![expected.to_owned()], "{overrides:?}");
        }

        let all_four_colliding = [
            ("GRPC_SOCKET", "127.0.0.1:9000"),
            ("REST_SOCKET", "127.0.0.1:9000"),
            ("ADMIN_GRPC_SOCKET", "127.0.0.1:9000"),
            ("MCP_SOCKET", "127.0.0.1:9000"),
        ];
        let expected_six = vec![
            "GRPC_SOCKET=127.0.0.1:9000, REST_SOCKET=127.0.0.1:9000: listener sockets collide"
                .to_owned(),
            "GRPC_SOCKET=127.0.0.1:9000, ADMIN_GRPC_SOCKET=127.0.0.1:9000: \
             listener sockets collide"
                .to_owned(),
            "GRPC_SOCKET=127.0.0.1:9000, MCP_SOCKET=127.0.0.1:9000: listener sockets collide"
                .to_owned(),
            "REST_SOCKET=127.0.0.1:9000, ADMIN_GRPC_SOCKET=127.0.0.1:9000: \
             listener sockets collide"
                .to_owned(),
            "REST_SOCKET=127.0.0.1:9000, MCP_SOCKET=127.0.0.1:9000: listener sockets collide"
                .to_owned(),
            "ADMIN_GRPC_SOCKET=127.0.0.1:9000, MCP_SOCKET=127.0.0.1:9000: \
             listener sockets collide"
                .to_owned(),
        ];
        let doctor = doctor_with(&all_four_colliding);
        assert_eq!(doctor.errors, expected_six);
        assert_eq!(settings_with(&all_four_colliding).err().unwrap(), expected_six.join("\n"));

        let syntax_and_collision = [
            ("GRPC_SOCKET", "not-a-socket"),
            ("REST_SOCKET", "127.0.0.1:50052"),
            ("ADMIN_GRPC_SOCKET", "127.0.0.1:50052"),
        ];
        let error = settings_with(&syntax_and_collision).err().unwrap();
        assert!(error.contains("GRPC_SOCKET=not-a-socket:"), "{error}");
        assert!(
            error.contains(
                "REST_SOCKET=127.0.0.1:50052, ADMIN_GRPC_SOCKET=127.0.0.1:50052: \
                 listener sockets collide"
            ),
            "{error}"
        );
        let doctor = doctor_with(&syntax_and_collision);
        assert_eq!(doctor.errors.len(), 2, "{:?}", doctor.errors);
        assert!(doctor.errors[0].starts_with("GRPC_SOCKET=not-a-socket:"), "{:?}", doctor.errors);
        assert_eq!(
            doctor.errors[1],
            "REST_SOCKET=127.0.0.1:50052, ADMIN_GRPC_SOCKET=127.0.0.1:50052: \
             listener sockets collide"
        );

        let allowed_cases: [&[(&str, &str)]; 14] = [
            &[
                ("GRPC_SOCKET", "127.0.0.1:0"),
                ("REST_SOCKET", "127.0.0.1:0"),
                ("ADMIN_GRPC_SOCKET", "0.0.0.0:0"),
                ("MCP_SOCKET", "[::]:0"),
            ],
            &[("GRPC_SOCKET", "127.0.0.1:0"), ("REST_SOCKET", "127.0.0.1:8080")],
            &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "127.0.0.1:0")],
            &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "[::1]:8080")],
            &[("GRPC_SOCKET", "[::1]:8080"), ("REST_SOCKET", "127.0.0.1:8080")],
            &[("GRPC_SOCKET", "0.0.0.0:8080"), ("REST_SOCKET", "[::1]:8080")],
            &[("GRPC_SOCKET", "[::1]:8080"), ("REST_SOCKET", "0.0.0.0:8080")],
            &[("GRPC_SOCKET", "[::ffff:127.0.0.1]:8080"), ("REST_SOCKET", "[::1]:8080")],
            &[("GRPC_SOCKET", "[::ffff:0.0.0.0]:8080"), ("REST_SOCKET", "[::1]:8080")],
            &[("GRPC_SOCKET", "127.0.0.1:8080"), ("REST_SOCKET", "127.0.0.2:8080")],
            &[("GRPC_SOCKET", "[::1]:8080"), ("REST_SOCKET", "[::2]:8080")],
            &[("GRPC_SOCKET", "0.0.0.0:8080"), ("REST_SOCKET", "0.0.0.0:8081")],
            &[("GRPC_SOCKET", "[::]:8080"), ("REST_SOCKET", "[::]:8081")],
            &[("GRPC_SOCKET", "[fe80::1%1]:8080"), ("REST_SOCKET", "[fe80::1%2]:8080")],
        ];

        for overrides in allowed_cases {
            assert!(settings_with(overrides).is_ok(), "{overrides:?}");
            let doctor = doctor_with(overrides);
            assert!(doctor.errors.is_empty(), "{overrides:?}: {:?}", doctor.errors);
        }

        let explicit = settings_with(&[
            ("GRPC_SOCKET", "127.0.0.1:6001"),
            ("REST_SOCKET", "127.0.0.1:6002"),
            ("ADMIN_GRPC_SOCKET", "127.0.0.1:6003"),
            ("MCP_SOCKET", "127.0.0.1:6004"),
        ])
        .unwrap();
        assert_eq!(explicit.listeners.grpc(), "127.0.0.1:6001".parse().unwrap());
        assert_eq!(explicit.listeners.rest(), "127.0.0.1:6002".parse().unwrap());
        assert_eq!(explicit.listeners.admin_grpc(), "127.0.0.1:6003".parse().unwrap());
        assert_eq!(explicit.listeners.mcp(), Some("127.0.0.1:6004".parse().unwrap()));
    }
}
