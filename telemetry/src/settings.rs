//! The types of the OTLP exporter's settings, each read from the text of its variable as the
//! OpenTelemetry specification writes it. Each is parsed whole before the process starts, so a
//! value that doesn't parse stops the boot, where the SDK would drop it and say nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Debug, Display},
    str::FromStr,
};

use http::{HeaderMap, HeaderName, HeaderValue, Uri, uri::Scheme};

/// `OTEL_EXPORTER_OTLP_PROTOCOL`: the one protocol that the exporter speaks, OTLP over HTTP with
/// protobuf, the spec's default for an SDK, and the one transport that Loki, Tempo and Mimir all
/// take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protocol {
    #[default]
    HttpProtobuf,
}

impl FromStr for Protocol {
    type Err = SettingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "http/protobuf" => Ok(Self::HttpProtobuf),
            _ => Err(SettingError("the exporter speaks only http/protobuf")),
        }
    }
}

/// `OTEL_LOGS_EXPORTER`: whether logs go over OTLP, or stay on stdout alone, as for a deployment
/// that collects stdout and would otherwise store each line twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogsExporter {
    #[default]
    Otlp,
    None,
}

impl FromStr for LogsExporter {
    type Err = SettingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "otlp" => Ok(Self::Otlp),
            "none" => Ok(Self::None),
            _ => Err(SettingError("otlp or none")),
        }
    }
}

/// Why a setting's text isn't its type. Its text never holds the value, as a header's can be a
/// secret, so a caller names the value where it may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingError(&'static str);

impl Display for SettingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for SettingError {}

/// Where an OTLP receiver listens: an `http` URL, with a host and maybe a path. Not `https`, as
/// the exporter has no TLS, so it would fail every export. Nothing in front of the host, as a
/// credential there would be printed where an endpoint is: it goes in the headers.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint(Uri);

impl Endpoint {
    /// The URL that a signal is sent to when its endpoint comes from the endpoint of all signals,
    /// as the spec says: the signal's path, `v1/traces` and the others, after the endpoint's own.
    fn join(&self, signal: &str) -> Self {
        let base = self.0.to_string();
        let separator = if base.ends_with('/') { "" } else { "/" };
        let joined = format!("{base}{separator}{signal}");
        let joined = joined.parse::<Uri>();
        #[expect(clippy::expect_used, reason = "a path of letters after a valid URL is valid")]
        let joined = joined.expect("an endpoint with a signal's path after it");
        Self(joined)
    }
}

impl FromStr for Endpoint {
    type Err = SettingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let uri = text.parse::<Uri>().map_err(|_| SettingError("not a URL"))?;
        if uri.scheme() == Some(&Scheme::HTTPS) {
            return Err(SettingError("https needs TLS, which the exporter has none of"));
        }
        if uri.scheme() != Some(&Scheme::HTTP) {
            return Err(SettingError("an endpoint is an http:// URL"));
        }
        let Some(authority) = uri.authority() else {
            return Err(SettingError("an endpoint names a host"));
        };
        if authority.as_str().contains('@') {
            return Err(SettingError("a credential goes in OTEL_EXPORTER_OTLP_HEADERS"));
        }
        if uri.query().is_some() {
            return Err(SettingError("an endpoint has no query"));
        }
        Ok(Self(uri))
    }
}

impl Display for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, formatter)
    }
}

impl Debug for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Endpoint({})", self.0)
    }
}

/// Whether logs go over OTLP, and to which endpoint of their own if any, as `OTEL_LOGS_EXPORTER`
/// and `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT` say together. Off has no endpoint, as one that is set
/// while logs are off would go unused and say nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Logs {
    /// Over OTLP, to their own endpoint, or under the endpoint of all signals where it is `None`.
    Otlp(Option<Endpoint>),
    /// On stdout alone.
    Off,
}

/// Where each signal goes, if anywhere. One that has no endpoint of its own goes under the endpoint
/// of all signals, and one with neither isn't exported, where the spec would send it to
/// `localhost:4318`: so the process runs with no receiver until one is named. Logs that are off go
/// nowhere, whatever the endpoint of all signals.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Endpoints {
    pub(crate) traces: Option<Endpoint>,
    pub(crate) logs: Option<Endpoint>,
    pub(crate) metrics: Option<Endpoint>,
}

impl Endpoints {
    /// From `OTEL_EXPORTER_OTLP_ENDPOINT`, `all`, and each signal's own, which is taken as it is.
    #[must_use]
    pub fn new(
        all: Option<&Endpoint>,
        traces: Option<Endpoint>,
        logs: Logs,
        metrics: Option<Endpoint>,
    ) -> Self {
        let under_all = |signal| all.map(|all| all.join(signal));
        let logs = match logs {
            Logs::Otlp(own) => own.or_else(|| under_all("v1/logs")),
            Logs::Off => None,
        };
        Self {
            traces: traces.or_else(|| under_all("v1/traces")),
            logs,
            metrics: metrics.or_else(|| under_all("v1/metrics")),
        }
    }
}

/// `OTEL_EXPORTER_OTLP_HEADERS`: what each export request carries, such as a token. Its values are
/// secret, so each is marked sensitive, its `Debug` names the headers and not what they hold, and
/// an error names the entry by its place.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Headers(HeaderMap);

impl Headers {
    /// Each header, as the exporter's client puts it on a request, its value still sensitive.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&HeaderName, &HeaderValue)> {
        self.0.iter()
    }
}

impl FromStr for Headers {
    type Err = SettingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut headers = HeaderMap::new();
        for (key, value) in entries(text)? {
            let name = HeaderName::from_str(&key).map_err(|_| SettingError("not a header name"))?;
            let value = HeaderValue::from_str(&value);
            let mut value = value.map_err(|_| SettingError("a header's value is visible ASCII"))?;
            value.set_sensitive(true);
            if headers.insert(name, value).is_some() {
                return Err(SettingError("a header set twice"));
            }
        }
        Ok(Self(headers))
    }
}

/// The names in order, as a `HeaderMap` holds them in no order of its own.
impl Debug for Headers {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<_> = self.0.keys().map(HeaderName::as_str).collect();
        names.sort_unstable();
        formatter.debug_tuple("Headers").field(&names).finish()
    }
}

/// The resource's attributes that the process names itself, which `OTEL_RESOURCE_ATTRIBUTES` may
/// not set, as one or the other would win and say nothing.
const OWN_ATTRIBUTES: [&str; 3] = ["service.name", "service.version", "service.instance.id"];

/// `OTEL_RESOURCE_ATTRIBUTES`: what the resource of every signal carries besides what the process
/// names itself, such as `service.namespace` and `deployment.environment.name`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResourceAttributes(BTreeMap<String, String>);

impl ResourceAttributes {
    pub(crate) fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value.as_str()))
    }
}

impl FromStr for ResourceAttributes {
    type Err = SettingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut attributes = BTreeMap::new();
        let mut keys = BTreeSet::new();
        for (key, value) in entries(text)? {
            if OWN_ATTRIBUTES.contains(&key.as_str()) {
                return Err(SettingError(
                    "service.name, service.version and service.instance.id are the process's own",
                ));
            }
            if !keys.insert(key.clone()) {
                return Err(SettingError("an attribute set twice"));
            }
            attributes.insert(key, value);
        }
        Ok(Self(attributes))
    }
}

/// The entries of a list as the spec writes `OTEL_EXPORTER_OTLP_HEADERS` and
/// `OTEL_RESOURCE_ATTRIBUTES`: `key=value` pairs between commas, each trimmed, and each value
/// percent-decoded. Every entry must parse, where the SDK drops one that doesn't.
fn entries(text: &str) -> Result<Vec<(String, String)>, SettingError> {
    let mut entries = Vec::new();
    for entry in text.split(',') {
        let Some((key, value)) = entry.split_once('=') else {
            return Err(SettingError("each entry is key=value, between commas"));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(SettingError("an entry with no key"));
        }
        let value = percent_decode(value.trim())
            .ok_or(SettingError("a % in a value is two hex digits of UTF-8"))?;
        entries.push((key.to_owned(), value));
    }
    Ok(entries)
}

/// `text` with each `%` and the two hex digits after it as the byte they stand for, or `None` if a
/// `%` isn't followed by two, or the bytes aren't UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        if byte == b'%' {
            let (&high, &low) = (after.first()?, after.get(1)?);
            // `from_str_radix` would take a sign too.
            let digit = |digit: u8| char::from(digit).to_digit(16);
            let value = digit(high)? * 16 + digit(low)?;
            bytes.push(u8::try_from(value).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::{
        Endpoint, Endpoints, Headers, Logs, LogsExporter, Protocol, ResourceAttributes,
        SettingError, percent_decode,
    };

    fn endpoint(text: &str) -> Endpoint {
        text.parse().unwrap()
    }

    #[test]
    fn the_protocol_is_http_protobuf_alone() {
        assert_eq!("http/protobuf".parse::<Protocol>(), Ok(Protocol::HttpProtobuf));
        for refused in ["grpc", "http/json", "HTTP/PROTOBUF", ""] {
            let error = refused.parse::<Protocol>().unwrap_err();
            assert_eq!(error.to_string(), "the exporter speaks only http/protobuf", "{refused}");
        }
    }

    #[test]
    fn the_logs_exporter_is_otlp_or_none() {
        assert_eq!("otlp".parse::<LogsExporter>(), Ok(LogsExporter::Otlp));
        assert_eq!("none".parse::<LogsExporter>(), Ok(LogsExporter::None));
        for refused in ["console", "otlp,console", "OTLP"] {
            let error = refused.parse::<LogsExporter>().unwrap_err();
            assert_eq!(error, SettingError("otlp or none"), "{refused}");
        }
    }

    #[test]
    fn an_endpoint_is_an_http_url_with_a_host() {
        assert_eq!(endpoint("http://127.0.0.1:4318").to_string(), "http://127.0.0.1:4318/");
        assert_eq!(endpoint("http://alloy/otlp/").to_string(), "http://alloy/otlp/");
        assert_eq!(format!("{:?}", endpoint("http://alloy")), "Endpoint(http://alloy/)");

        let refused = [
            ("https://alloy", "https needs TLS, which the exporter has none of"),
            ("grpc://alloy", "an endpoint is an http:// URL"),
            ("alloy:4318", "an endpoint is an http:// URL"),
            ("/v1/traces", "an endpoint is an http:// URL"),
            ("http://user:token@alloy", "a credential goes in OTEL_EXPORTER_OTLP_HEADERS"),
            ("http://alloy/?token=1", "an endpoint has no query"),
            ("http://al loy", "not a URL"),
        ];
        for (text, error) in refused {
            assert_eq!(text.parse::<Endpoint>().unwrap_err().to_string(), error, "{text}");
        }
    }

    /// The spec's rule: a signal's own endpoint is taken as it is, and the endpoint of all
    /// signals gets the signal's path after its own.
    #[test]
    fn each_signal_goes_to_its_own_endpoint_or_under_that_of_all() {
        let all =
            Endpoints::new(Some(&endpoint("http://alloy:4318")), None, Logs::Otlp(None), None);
        assert_eq!(all.traces, Some(endpoint("http://alloy:4318/v1/traces")));
        assert_eq!(all.logs, Some(endpoint("http://alloy:4318/v1/logs")));
        assert_eq!(all.metrics, Some(endpoint("http://alloy:4318/v1/metrics")));

        let under_a_path =
            Endpoints::new(Some(&endpoint("http://alloy/otlp")), None, Logs::Otlp(None), None);
        assert_eq!(under_a_path.traces, Some(endpoint("http://alloy/otlp/v1/traces")));
        let ends_in_slash =
            Endpoints::new(Some(&endpoint("http://alloy/otlp/")), None, Logs::Otlp(None), None);
        assert_eq!(ends_in_slash.logs, Some(endpoint("http://alloy/otlp/v1/logs")));

        let own = Endpoints::new(
            Some(&endpoint("http://alloy")),
            Some(endpoint("http://tempo:4318/v1/traces")),
            Logs::Otlp(Some(endpoint("http://loki/otlp"))),
            None,
        );
        assert_eq!(own.traces, Some(endpoint("http://tempo:4318/v1/traces")));
        assert_eq!(own.logs, Some(endpoint("http://loki/otlp")));
        assert_eq!(own.metrics, Some(endpoint("http://alloy/v1/metrics")));

        let only_traces =
            Endpoints::new(None, Some(endpoint("http://tempo")), Logs::Otlp(None), None);
        assert_eq!(
            only_traces,
            Endpoints { traces: Some(endpoint("http://tempo")), ..<_>::default() }
        );
        assert_eq!(Endpoints::new(None, None, Logs::Otlp(None), None), Endpoints::default());

        // Logs that are off go nowhere, though every other signal goes under the endpoint of all.
        let logs_off = Endpoints::new(Some(&endpoint("http://alloy")), None, Logs::Off, None);
        assert_eq!(logs_off.logs, None);
        assert_eq!(logs_off.traces, Some(endpoint("http://alloy/v1/traces")));
        assert_eq!(logs_off.metrics, Some(endpoint("http://alloy/v1/metrics")));
    }

    #[test]
    fn headers_are_entries_whose_values_are_decoded_and_never_shown() {
        let headers: Headers =
            " Authorization = Basic%20aHVudGVyMg== ,x-scope-orgid=tenant".parse().unwrap();
        let mut pairs: Vec<_> = headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.to_str().unwrap(), value.is_sensitive()))
            .collect();
        pairs.sort_unstable();
        assert_eq!(
            pairs,
            [("authorization", "Basic aHVudGVyMg==", true), ("x-scope-orgid", "tenant", true)],
        );
        assert_eq!(format!("{headers:?}"), r#"Headers(["authorization", "x-scope-orgid"])"#);

        let refused = [
            ("authorization", "each entry is key=value, between commas"),
            ("a=1,", "each entry is key=value, between commas"),
            ("=hunter2", "an entry with no key"),
            ("bad name=hunter2", "not a header name"),
            ("a=hunter2\u{7f}", "a header's value is visible ASCII"),
            ("a=hunter2%", "a % in a value is two hex digits of UTF-8"),
            ("a=hunter2,A=hunter2", "a header set twice"),
        ];
        for (text, error) in refused {
            let refusal = text.parse::<Headers>().unwrap_err();
            assert_eq!(refusal.to_string(), error, "{text}");
        }
    }

    #[test]
    fn resource_attributes_are_entries_and_leave_the_processs_own_alone() {
        let attributes: ResourceAttributes =
            "service.namespace=homelab, deployment.environment.name=prod%2C%20eu".parse().unwrap();
        let pairs: Vec<_> = attributes.pairs().collect();
        assert_eq!(
            pairs,
            [("deployment.environment.name", "prod, eu"), ("service.namespace", "homelab")],
        );

        let own = "service.name, service.version and service.instance.id are the process's own";
        let refused = [
            ("service.name=other", own),
            ("a=1,service.version=2", own),
            ("service.instance.id=3", own),
            ("a=1,a=2", "an attribute set twice"),
            ("a", "each entry is key=value, between commas"),
            (" =1", "an entry with no key"),
        ];
        for (text, error) in refused {
            let refusal = text.parse::<ResourceAttributes>().unwrap_err();
            assert_eq!(refusal.to_string(), error, "{text}");
        }
    }

    #[test]
    fn a_percent_is_two_hex_digits_of_utf_8() {
        assert_eq!(percent_decode("a%20b%2c%2C"), Some("a b,,".to_owned()));
        assert_eq!(percent_decode("%C3%A9"), Some("é".to_owned()));
        assert_eq!(percent_decode("é"), Some("é".to_owned()));
        for refused in ["%", "%2", "%zz", "%C3", "%+1"] {
            assert_eq!(percent_decode(refused), None, "{refused}");
        }
    }
}
