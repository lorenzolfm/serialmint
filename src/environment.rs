use std::{
    collections::BTreeMap,
    env::{self, VarError},
    fmt::{self, Display},
    fs,
    io::{self, Read},
    net::SocketAddr,
    path::Path,
    str::FromStr,
};

use blind_index::Indexes;
use seal::{Cipher, KeyId, Keys, SameKeys};
use telemetry::{
    Endpoint, Endpoints, Filter, Headers, Logs, LogsExporter, Protocol, ResourceAttributes,
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{migrate::MigrateWait, shutdown::DrainWindow};

const SIGNAL_HEADERS: [&str; 3] = [
    "OTEL_EXPORTER_OTLP_TRACES_HEADERS",
    "OTEL_EXPORTER_OTLP_LOGS_HEADERS",
    "OTEL_EXPORTER_OTLP_METRICS_HEADERS",
];

const TRACKED: &str = include_str!("../.env");

const FILE_BYTES_MAX: u16 = u16::MAX;

pub(crate) struct Settings {
    pub(crate) grpc_socket: SocketAddr,
    pub(crate) rest_socket: SocketAddr,
    pub(crate) database_url: Secret<Zeroizing<String>>,
    pub(crate) cipher: Cipher,
    pub(crate) indexes: Indexes,
    pub(crate) drain_window: DrainWindow,
    pub(crate) migrate_wait: MigrateWait,
    pub(crate) telemetry: telemetry::Settings,
}

impl Settings {
    pub(crate) fn read() -> Result<Self, String> {
        let base = read_entries(SettingsFile::Base)?;
        let over = read_entries(SettingsFile::Override)?;
        let files = layer(base, over)?;

        #[expect(clippy::disallowed_methods, reason = "this is the one reader of the environment")]
        let process = |key: &str| env::var(key);
        Self::from_sources(Sources { files, process })
    }

    fn from_sources<P: Process>(mut sources: Sources<P>) -> Result<Self, String> {
        let settings = Self {
            grpc_socket: sources.parse("GRPC_SOCKET")?,
            rest_socket: sources.parse("REST_SOCKET")?,
            database_url: sources.secret_text("DATABASE_URL")?,
            cipher: Cipher::new(Keys {
                sensitive: sources.key(key_setting(KeyId::Sensitive))?.into_exposed(),
                regular: sources.key(key_setting(KeyId::Regular))?.into_exposed(),
            })
            .map_err(|error @ SameKeys(first, second)| {
                format!("{}, {}: {error}", key_setting(first), key_setting(second))
            })?,
            indexes: Indexes::new(sources.key("BLIND_INDEX_KEY")?.expose()),
            drain_window: sources.parse("DRAIN_SECONDS")?,
            migrate_wait: sources.parse("MIGRATE_WAIT_SECONDS")?,
            telemetry: telemetry::Settings {
                service_name: env!("CARGO_PKG_NAME").to_owned(),
                service_version: sources.take("SERVICE_VERSION")?.as_str().to_owned(),
                stdout: sources.parse("RUST_LOG")?,
                protocol: sources.optional("OTEL_EXPORTER_OTLP_PROTOCOL")?.unwrap_or_default(),
                endpoints: Endpoints::new(
                    sources.optional_endpoint("OTEL_EXPORTER_OTLP_ENDPOINT")?.as_ref(),
                    sources.optional_endpoint("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")?,
                    sources.logs()?,
                    sources.optional_endpoint("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT")?,
                ),
                headers: sources
                    .optional_secret("OTEL_EXPORTER_OTLP_HEADERS")?
                    .map_or_else(Headers::default, Secret::into_exposed),
                resource: sources.optional("OTEL_RESOURCE_ATTRIBUTES")?.unwrap_or_default(),
            },
        };
        for key in SIGNAL_HEADERS {
            sources.refuse(key, "every signal's headers are OTEL_EXPORTER_OTLP_HEADERS")?;
        }
        sources.finish()?;
        Ok(settings)
    }
}

pub(crate) const fn key_setting(id: KeyId) -> &'static str {
    match id {
        KeyId::Sensitive => "CIPHER_KEY_SENSITIVE",
        KeyId::Regular => "CIPHER_KEY_REGULAR",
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

impl Display for SettingsFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.path())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    File(SettingsFile),
    Process,
}

#[cfg_attr(test, derive(Debug, PartialEq))]
struct Entry {
    value: Zeroizing<String>,
    file: SettingsFile,
}

trait Public: FromStr<Err: Display> {}

impl Public for SocketAddr {}
impl Public for Filter {}
impl Public for Protocol {}
impl Public for ResourceAttributes {}
impl Public for LogsExporter {}
impl Public for DrainWindow {}
impl Public for MigrateWait {}

pub(crate) struct Secret<T>(T);

impl<T: ZeroizeOnDrop> ZeroizeOnDrop for Secret<T> {}

const _: fn(&Settings, &Entry) = |settings, entry| {
    let Settings {
        grpc_socket: _,
        rest_socket: _,
        database_url,
        cipher,
        indexes,
        drain_window: _,
        migrate_wait: _,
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
    let Entry { value, file: _ } = entry;
    wipes(database_url);
    wipes(cipher);
    wipes(indexes);
    wipes(value);
};

const fn wipes<T: ZeroizeOnDrop>(_: &T) {}

impl<T> Secret<T> {
    pub(crate) const fn expose(&self) -> &T {
        &self.0
    }

    pub(crate) fn into_exposed(self) -> T {
        self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

trait Process: Fn(&str) -> Result<String, VarError> {}

impl<P: Fn(&str) -> Result<String, VarError>> Process for P {}

struct Sources<P> {
    files: BTreeMap<String, Entry>,
    process: P,
}

impl<P: Process> Sources<P> {
    fn parse<T: Public>(&mut self, key: &str) -> Result<T, String> {
        let value = self.take(key)?;
        value.parse().map_err(|error| format!("{key}={}: {error}", value.as_str()))
    }

    fn key<T: FromStr<Err: Display>>(&mut self, key: &str) -> Result<Secret<T>, String> {
        let (value, source) = self.take_from(key)?;
        if source == Source::Process && parse(SettingsFile::Base, TRACKED)?.get(key) == Some(&value)
        {
            return Err(format!(
                "{key}: the public key that {} tracks, where a deployment sets its own",
                SettingsFile::Base
            ));
        }
        value.parse().map(Secret).map_err(|error| format!("{key}: {error}"))
    }

    fn secret_text(&mut self, key: &str) -> Result<Secret<Zeroizing<String>>, String> {
        self.take(key).map(Secret)
    }

    fn optional<T: Public>(&mut self, key: &str) -> Result<Option<T>, String> {
        let Some(value) = self.optional_text(key)? else {
            return Ok(None);
        };
        value.parse().map(Some).map_err(|error| format!("{key}={}: {error}", value.as_str()))
    }

    fn optional_secret<T: FromStr<Err: Display>>(
        &mut self,
        key: &str,
    ) -> Result<Option<Secret<T>>, String> {
        let Some(value) = self.optional_text(key)? else {
            return Ok(None);
        };
        value.parse().map(|value| Some(Secret(value))).map_err(|error| format!("{key}: {error}"))
    }

    fn optional_endpoint(&mut self, key: &str) -> Result<Option<Endpoint>, String> {
        let endpoint = self.optional_secret::<Endpoint>(key)?;
        Ok(endpoint.map(Secret::into_exposed))
    }

    fn logs(&mut self) -> Result<Logs, String> {
        let exporter = self.optional("OTEL_LOGS_EXPORTER")?.unwrap_or_default();
        let endpoint = self.optional_endpoint("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT")?;
        match (exporter, endpoint) {
            (LogsExporter::Otlp, endpoint) => Ok(Logs::Otlp(endpoint)),
            (LogsExporter::None, None) => Ok(Logs::Off),
            (LogsExporter::None, Some(_)) => Err(
                "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT: set, and OTEL_LOGS_EXPORTER=none sends no logs"
                    .to_owned(),
            ),
        }
    }

    fn refuse(&mut self, key: &str, why: &str) -> Result<(), String> {
        match self.optional_text(key)? {
            None => Ok(()),
            Some(_) => Err(format!("{key}: {why}")),
        }
    }

    fn take(&mut self, key: &str) -> Result<Zeroizing<String>, String> {
        self.take_from(key).map(|(value, _)| value)
    }

    fn take_from(&mut self, key: &str) -> Result<(Zeroizing<String>, Source), String> {
        match self.lookup(key)? {
            None => Err(format!("{key}: not set")),
            Some((value, _)) if value.is_empty() => Err(format!("{key}: empty")),
            Some(found) => Ok(found),
        }
    }

    fn optional_text(&mut self, key: &str) -> Result<Option<Zeroizing<String>>, String> {
        assert!(key.starts_with("OTEL_"), "{key}: empty is unset for the spec's variables alone");
        Ok(self.lookup(key)?.map(|(value, _)| value).filter(|value| !value.is_empty()))
    }

    fn lookup(&mut self, key: &str) -> Result<Option<(Zeroizing<String>, Source)>, String> {
        let process = match (self.process)(key) {
            Ok(value) => Some(Zeroizing::new(value)),
            Err(VarError::NotPresent) => None,
            Err(VarError::NotUnicode(value)) => {
                value.into_encoded_bytes().zeroize();
                return Err(format!("{key}: not UTF-8"));
            },
        };
        match (self.files.remove(key), process) {
            (Some(Entry { value, file }), None) => Ok(Some((value, Source::File(file)))),
            (None, Some(value)) => Ok(Some((value, Source::Process))),
            (Some(Entry { file, .. }), Some(_)) => {
                Err(format!("{key}: set in {file} and in the process environment"))
            },
            (None, None) => Ok(None),
        }
    }

    fn finish(self) -> Result<(), String> {
        match self.files.first_key_value() {
            None => Ok(()),
            Some((key, Entry { file, .. })) => Err(format!("{file}: {key}: read by nothing")),
        }
    }
}

fn read_entries(file: SettingsFile) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
    let handle = match fs::File::open(Path::new(file.path())) {
        Ok(handle) => handle,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(format!("{file}: {error}")),
    };

    let read_bytes_max = u64::from(FILE_BYTES_MAX) + 1;
    let mut bytes = Zeroizing::new(Vec::with_capacity(usize::from(FILE_BYTES_MAX) + 1));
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
        return Err(format!("{file}: over {FILE_BYTES_MAX} bytes"));
    }
    let text = str::from_utf8(&bytes).map_err(|_| format!("{file}: not UTF-8"))?;
    parse(file, text)
}

fn parse(file: SettingsFile, text: &str) -> Result<BTreeMap<String, Zeroizing<String>>, String> {
    assert!(text.len() <= usize::from(FILE_BYTES_MAX), "{file}: {} bytes", text.len());

    let mut entries = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("{file}:{number}: not KEY=value"));
        };
        if !is_key(key) {
            return Err(format!(
                "{file}:{number}: a key is A-Z, 0-9 and _, and doesn't start with a digit"
            ));
        }
        let Some(value) = unquote(value) else {
            return Err(format!("{file}:{number}: {key}: {VALUE_RULE}"));
        };

        if entries.insert(key.to_owned(), Zeroizing::new(value.to_owned())).is_some() {
            return Err(format!("{file}:{number}: {key}: set twice"));
        }
    }
    Ok(entries)
}

const VALUE_RULE: &str =
    "a value with whitespace, \", #, $ or \\ goes in '...', and no value can hold a '";

fn is_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let first = bytes.next().is_some_and(|byte| byte.is_ascii_uppercase() || byte == b'_');
    first && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn unquote(value: &str) -> Option<&str> {
    if let Some(quoted) = value.strip_prefix('\'') {
        return quoted.strip_suffix('\'').filter(|inner| !inner.contains('\''));
    }
    let special = |character: char| {
        character.is_whitespace() || matches!(character, '\'' | '"' | '#' | '$' | '\\')
    };
    (!value.contains(special)).then_some(value)
}

fn layer(
    base: BTreeMap<String, Zeroizing<String>>,
    over: BTreeMap<String, Zeroizing<String>>,
) -> Result<BTreeMap<String, Entry>, String> {
    let count = base.len();
    let mut layered: BTreeMap<_, _> = base
        .into_iter()
        .map(|(key, value)| (key, Entry { value, file: SettingsFile::Base }))
        .collect();
    for (key, value) in over {
        let Some(slot) = layered.get_mut(&key) else {
            return Err(format!(
                "{}: {key}: not in {}",
                SettingsFile::Override,
                SettingsFile::Base
            ));
        };
        *slot = Entry { value, file: SettingsFile::Override };
    }
    assert_eq!(layered.len(), count);
    Ok(layered)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, env::VarError, net::SocketAddr};

    use telemetry::{Endpoint, Endpoints, Headers, Logs, LogsExporter};
    use zeroize::Zeroizing;

    use super::{
        Entry, Process, SIGNAL_HEADERS, Settings,
        SettingsFile::{self, Base, Override},
        Sources, layer, parse,
    };

    fn process(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Result<String, VarError> {
        let pairs: BTreeMap<String, String> =
            pairs.iter().map(|&(key, value)| (key.to_owned(), value.to_owned())).collect();
        move |key| pairs.get(key).cloned().ok_or(VarError::NotPresent)
    }

    fn entry(value: &str, file: SettingsFile) -> Entry {
        Entry { value: Zeroizing::new(value.to_owned()), file }
    }

    fn files(text: &str) -> BTreeMap<String, Entry> {
        layer(parse(Base, text).unwrap(), BTreeMap::new()).unwrap()
    }

    fn secret<P: Process>(sources: &mut Sources<P>, key: &str) -> Result<String, String> {
        sources.secret_text(key).map(|secret| secret.0.as_str().to_owned())
    }

    #[test]
    fn the_tracked_file_and_a_database_url_are_every_setting() {
        let files = files(include_str!("../.env"));
        let process = process(&[("DATABASE_URL", "postgres://localhost/scaffold")]);

        let settings = Settings::from_sources(Sources { files, process }).unwrap();
        assert_eq!(settings.database_url.expose().as_str(), "postgres://localhost/scaffold");
        assert_eq!(settings.telemetry.service_name, "scaffold");
        assert_eq!(settings.telemetry.endpoints, Endpoints::default());
    }

    #[test]
    fn an_opentelemetry_setting_is_unset_where_it_is_missing_or_empty() {
        let files = || files("OTEL_IN_FILE=otlp\nOTEL_EMPTY_IN_FILE=");
        let mut sources = Sources {
            files: files(),
            process: process(&[("OTEL_IN_PROCESS", "none"), ("OTEL_EMPTY_IN_PROCESS", "")]),
        };
        assert_eq!(sources.optional("OTEL_IN_FILE"), Ok(Some(LogsExporter::Otlp)));
        assert_eq!(sources.optional("OTEL_IN_PROCESS"), Ok(Some(LogsExporter::None)));
        for unset in ["OTEL_EMPTY_IN_FILE", "OTEL_EMPTY_IN_PROCESS", "OTEL_IN_NEITHER"] {
            assert_eq!(sources.optional::<LogsExporter>(unset), Ok(None), "{unset}");
        }
        sources.finish().unwrap();

        let mut sources =
            Sources { files: files(), process: process(&[("OTEL_EMPTY_IN_FILE", "")]) };
        let error = sources.optional::<LogsExporter>("OTEL_EMPTY_IN_FILE").unwrap_err();
        assert_eq!(
            error,
            format!("OTEL_EMPTY_IN_FILE: set in {Base} and in the process environment")
        );

        let mut sources = Sources { files: files(), process: process(&[("OTEL_BAD", "console")]) };
        let error = sources.optional::<LogsExporter>("OTEL_BAD").unwrap_err();
        assert_eq!(error, "OTEL_BAD=console: otlp or none");
    }

    #[test]
    fn the_exporters_headers_are_a_secret() {
        let mut sources = Sources {
            files: files(
                "OTEL_BAD=authorization=hunter2%\nOTEL_GOOD=authorization=Basic%20hunter2",
            ),
            process: process(&[]),
        };
        let error = sources.optional_secret::<Headers>("OTEL_BAD").unwrap_err();
        assert_eq!(error, "OTEL_BAD: a % in a value is two hex digits of UTF-8");
        let headers = sources.optional_secret::<Headers>("OTEL_GOOD").unwrap().unwrap();
        assert_eq!(format!("{headers:?}"), "Secret(..)");
        assert!(matches!(sources.optional_secret::<Headers>("OTEL_UNSET"), Ok(None)));

        let text = include_str!("../.env").replace(
            "OTEL_EXPORTER_OTLP_HEADERS=\n",
            "OTEL_EXPORTER_OTLP_HEADERS=authorization=Basic%20hunter2\n",
        );
        let process =
            process(&[("DATABASE_URL", "postgres://scaffold:hunter2@localhost/scaffold")]);
        let settings = Settings::from_sources(Sources { files: files(&text), process }).unwrap();
        let shown = format!("{:?} {:?}", settings.database_url, settings.telemetry);
        assert!(shown.contains(r#"headers: Headers(["authorization"])"#), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    #[test]
    fn a_signals_own_headers_are_refused() {
        let database = ("DATABASE_URL", "postgres://localhost/scaffold");
        for key in SIGNAL_HEADERS {
            let pairs = [database, (key, "authorization=Basic%20hunter2")];
            let environment = process(&pairs);
            let sources = Sources { files: files(include_str!("../.env")), process: environment };
            let Err(error) = Settings::from_sources(sources) else { panic!("{key}") };
            assert_eq!(
                error,
                format!("{key}: every signal's headers are OTEL_EXPORTER_OTLP_HEADERS")
            );

            let pairs = [database, (key, "")];
            let environment = process(&pairs);
            let sources = Sources { files: files(include_str!("../.env")), process: environment };
            assert!(Settings::from_sources(sources).is_ok(), "{key}");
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
            let mut sources = Sources { files: files(&text), process: process(&[]) };
            sources.logs()
        };
        let loki: Endpoint = "http://loki/otlp".parse().unwrap();
        assert_eq!(logs("otlp", ""), Ok(Logs::Otlp(None)));
        assert_eq!(logs("otlp", "http://loki/otlp"), Ok(Logs::Otlp(Some(loki))));
        assert_eq!(logs("none", ""), Ok(Logs::Off));
        assert_eq!(
            logs("none", "http://loki/otlp").unwrap_err(),
            "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT: set, and OTEL_LOGS_EXPORTER=none sends no logs",
        );
    }

    #[test]
    #[should_panic = "GRPC_SOCKET: empty is unset for the spec's variables alone"]
    fn only_a_spec_variable_may_be_unset() {
        let mut sources = Sources { files: files("GRPC_SOCKET="), process: process(&[]) };
        let _unread = sources.optional::<SocketAddr>("GRPC_SOCKET");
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
        let entries = parse(Base, text).unwrap();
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
            assert_eq!(parse(Override, line).unwrap_err(), format!("{Override}:{error}"), "{line}");
        }

        let value_error =
            "a value with whitespace, \", #, $ or \\ goes in '...', and no value can hold a '";
        for value in [
            "secret ",
            " secret",
            "se\tcret",
            "secret#x",
            "$secret",
            "se\\cret",
            "\"secret\"",
            "se'cret",
            "'secret",
            "secret'",
            "'sec'ret'",
            "'",
        ] {
            let error = parse(Override, &format!("# first\nA_1={value}")).unwrap_err();
            assert_eq!(error, format!("{Override}:2: A_1: {value_error}"), "{value}");
        }
    }

    #[test]
    fn a_key_set_twice_in_a_file_is_refused() {
        let error = parse(Base, "A=1\nB=2\nA=1").unwrap_err();
        assert_eq!(error, format!("{Base}:3: A: set twice"));
    }

    #[test]
    fn an_override_changes_a_key_that_the_tracked_file_has() {
        let base = parse(Base, "A=1\nB=2").unwrap();
        let over = parse(Override, "B=3").unwrap();

        let layered = layer(base, over).unwrap();
        assert_eq!(
            layered.into_iter().collect::<Vec<_>>(),
            [("A".to_owned(), entry("1", Base)), ("B".to_owned(), entry("3", Override))],
        );

        let base = parse(Base, "A=1").unwrap();
        let over = parse(Override, "A=2\nB=3").unwrap();
        assert_eq!(layer(base, over).unwrap_err(), format!("{Override}: B: not in {Base}"));
    }

    #[test]
    fn a_setting_comes_from_one_source() {
        let files = || files("IN_FILE=1");

        let mut sources = Sources { files: files(), process: process(&[("IN_PROCESS", "2")]) };
        assert_eq!(secret(&mut sources, "IN_FILE").unwrap(), "1");
        assert_eq!(secret(&mut sources, "IN_PROCESS").unwrap(), "2");
        assert_eq!(secret(&mut sources, "IN_NEITHER").unwrap_err(), "IN_NEITHER: not set");

        let mut sources = Sources { files: files(), process: process(&[("IN_FILE", "2")]) };
        let error = secret(&mut sources, "IN_FILE").unwrap_err();
        assert_eq!(error, format!("IN_FILE: set in {Base} and in the process environment"));

        let not_unicode = |_: &str| Err(VarError::NotUnicode("\u{FFFD}".into()));
        let mut sources = Sources { files: files(), process: not_unicode };
        assert_eq!(secret(&mut sources, "IN_FILE").unwrap_err(), "IN_FILE: not UTF-8");
    }

    #[test]
    fn an_empty_value_is_refused_from_either_source() {
        let mut sources =
            Sources { files: files("IN_FILE="), process: process(&[("IN_PROCESS", "")]) };
        assert_eq!(secret(&mut sources, "IN_FILE").unwrap_err(), "IN_FILE: empty");
        assert_eq!(secret(&mut sources, "IN_PROCESS").unwrap_err(), "IN_PROCESS: empty");
    }

    #[test]
    fn a_setting_is_read_into_its_type_and_a_bad_value_is_named() {
        let mut sources =
            Sources { files: files("ADDRESS=127.0.0.1:80\nBAD=eighty"), process: process(&[]) };

        assert_eq!(
            sources.parse::<SocketAddr>("ADDRESS").unwrap(),
            SocketAddr::from(([127, 0, 0, 1], 80))
        );
        let error = sources.parse::<SocketAddr>("BAD").unwrap_err();
        assert_eq!(error, "BAD=eighty: invalid socket address syntax");
    }

    #[test]
    fn a_secret_is_never_printed() {
        let mut sources =
            Sources { files: files("PORT=hunter2\nURL=hunter2"), process: process(&[]) };

        let error = sources.key::<u16>("PORT").unwrap_err();
        assert_eq!(error, "PORT: invalid digit found in string");
        let read = sources.secret_text("URL").unwrap();
        assert_eq!(format!("{read:?}"), "Secret(..)");
    }

    #[test]
    fn a_key_from_the_process_environment_is_never_the_tracked_one() {
        let tracked = parse(Base, include_str!("../.env")).unwrap();
        for key in ["CIPHER_KEY_SENSITIVE", "CIPHER_KEY_REGULAR", "BLIND_INDEX_KEY"] {
            let value = tracked[key].as_str();

            let pairs = [(key, value)];
            let mut sources = Sources { files: BTreeMap::new(), process: process(&pairs) };
            let error = sources.key::<String>(key).unwrap_err();
            let expected = format!(
                "{key}: the public key that {Base} tracks, where a deployment sets its own"
            );
            assert_eq!(error, expected);

            let text = format!("{key}={value}");
            let mut sources = Sources { files: files(&text), process: process(&[]) };
            assert_eq!(sources.key::<String>(key).unwrap().0, value, "{key}");

            let own = format!("{value}x");
            let pairs = [(key, own.as_str())];
            let mut sources = Sources { files: BTreeMap::new(), process: process(&pairs) };
            assert_eq!(sources.key::<String>(key).unwrap().0, own, "{key}");
        }
    }

    #[test]
    fn a_key_in_a_file_that_nothing_reads_is_refused() {
        let base = parse(Base, "READ=1\nUNREAD_BASE=2\nUNREAD_OVERRIDE=3").unwrap();
        let over = parse(Override, "UNREAD_OVERRIDE=4").unwrap();
        let mut sources = Sources { files: layer(base, over).unwrap(), process: process(&[]) };

        secret(&mut sources, "READ").unwrap();
        assert_eq!(secret(&mut sources, "READ").unwrap_err(), "READ: not set");
        let error = sources.finish().unwrap_err();
        assert_eq!(error, format!("{Base}: UNREAD_BASE: read by nothing"));

        let mut sources = Sources { files: files("READ=1"), process: process(&[]) };
        secret(&mut sources, "READ").unwrap();
        sources.finish().unwrap();
    }
}
