//! Every setting that the process reads, from three sources in a fixed order. First `.env`, which
//! git tracks and which has a working local value for each key. Then `.env.override`, which git
//! ignores and which may only change a key that `.env` has. Last the process environment, for a
//! key that neither file has, which is how the image gets every setting, as it ships no `.env`.
//!
//! Each setting is taken out by name as it is read, so a key that nothing reads is left over and
//! stops the boot, as does a key in an override that `.env` lacks, a key that a file and the
//! process environment both set, and a line that doesn't parse. Each is a typo, a setting that was
//! renamed or removed, or a source that would win silently. That holds for the files only: the
//! process environment holds much that isn't a setting, so a key there that nothing reads is
//! left alone, and the image, which ships no `.env`, has only that. A setting removed from the
//! code is found there by comparing the deployment's variables with the keys of `.env`.
//!
//! A value is never empty, from either source, as empty would be a second way to say not set.
//!
//! The files are read from the working directory, so a test that runs the binary in a directory of
//! its own gives it the files that it wants.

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

/// The most that either file may hold, in bytes. A file of settings is a few hundred, and this
/// bounds what a mistake, such as the wrong file under the name, makes the boot read.
const FILE_BYTES_MAX: u16 = u16::MAX;

/// What the process reads, each in its type.
pub(crate) struct Settings {
    /// `GRPC_SOCKET`, the address that gRPC listens on.
    pub(crate) grpc_socket: SocketAddr,
    /// `REST_SOCKET`, the address that REST listens on.
    pub(crate) rest_socket: SocketAddr,
    /// `DATABASE_URL`, which can hold a password.
    pub(crate) database_url: Secret<String>,
}

impl Settings {
    /// The settings from the files in the working directory and the process environment. The error
    /// is one line, which names the key or the file and line that is wrong.
    pub(crate) fn read() -> Result<Self, String> {
        let base = read_entries(SettingsFile::Base)?;
        let over = read_entries(SettingsFile::Override)?;
        let files = layer(base, over)?;

        #[expect(clippy::disallowed_methods, reason = "this is the one reader of the environment")]
        let process = |key: &str| env::var(key);
        Self::from_sources(Sources { files, process })
    }

    /// Each setting taken out of `sources`, then nothing left over.
    fn from_sources<P: Process>(mut sources: Sources<P>) -> Result<Self, String> {
        let settings = Self {
            grpc_socket: sources.parse("GRPC_SOCKET")?,
            rest_socket: sources.parse("REST_SOCKET")?,
            database_url: sources.secret("DATABASE_URL")?,
        };
        sources.finish()?;
        Ok(settings)
    }
}

/// One of the two files, which an error names by its path in the working directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsFile {
    /// `.env`, which git tracks.
    Base,
    /// `.env.override`, the personal file, which git ignores.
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

/// A key's value in the files, and the file it came from, which an error names. Not `Debug` but in
/// tests, as the value can be a password, and no error prints one. Made only by `layer`, which
/// knows which file each map came from.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Entry {
    value: String,
    file: SettingsFile,
}

/// A setting's type whose value an error may print. A type that can hold a password has no impl,
/// so `Sources::parse` won't take it, and it goes through `Sources::secret`.
trait Public: FromStr<Err: Display> {}

impl Public for SocketAddr {}

/// A setting that can hold a password, which nothing prints: it has no `Display`, and its `Debug`
/// hides it.
pub(crate) struct Secret<T>(T);

impl<T> Secret<T> {
    /// The value, for what needs it, such as the database's client.
    pub(crate) const fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

/// A key's value in the process environment, as `env::var` gives it.
trait Process: Fn(&str) -> Result<String, VarError> {}

impl<P: Fn(&str) -> Result<String, VarError>> Process for P {}

/// What is left to read: the files, laid over each other, and the process environment.
struct Sources<P> {
    files: BTreeMap<String, Entry>,
    process: P,
}

impl<P: Process> Sources<P> {
    /// `key`'s value as `T`. The error names the key and the value.
    fn parse<T: Public>(&mut self, key: &str) -> Result<T, String> {
        let value = self.take(key)?;
        value.parse().map_err(|error| format!("{key}={value}: {error}"))
    }

    /// `key`'s value as `T`, which can hold a password, so the error names the key and not the
    /// value, and nothing after prints it.
    fn secret<T: FromStr<Err: Display>>(&mut self, key: &str) -> Result<Secret<T>, String> {
        let value = self.take(key)?;
        value.parse().map(Secret).map_err(|error| format!("{key}: {error}"))
    }

    /// `key`'s value from the one source that sets it, taken out of the files. Never empty.
    fn take(&mut self, key: &str) -> Result<String, String> {
        let process = match (self.process)(key) {
            Ok(value) => Some(value),
            Err(VarError::NotPresent) => None,
            Err(VarError::NotUnicode(_)) => return Err(format!("{key}: not UTF-8")),
        };
        let value = match (self.files.remove(key), process) {
            (Some(Entry { value, .. }), None) | (None, Some(value)) => value,
            (Some(Entry { file, .. }), Some(_)) => {
                return Err(format!("{key}: set in {file} and in the process environment"));
            },
            (None, None) => return Err(format!("{key}: not set")),
        };
        if value.is_empty() {
            return Err(format!("{key}: empty"));
        }
        Ok(value)
    }

    /// Nothing is left in the files, as every key there is one that something reads.
    fn finish(self) -> Result<(), String> {
        match self.files.first_key_value() {
            None => Ok(()),
            Some((key, Entry { file, .. })) => Err(format!("{file}: {key}: read by nothing")),
        }
    }
}

/// The keys and values of `file`, or none if there is no such file, which leaves every key to
/// the process environment.
fn read_entries(file: SettingsFile) -> Result<BTreeMap<String, String>, String> {
    let handle = match fs::File::open(Path::new(file.path())) {
        Ok(handle) => handle,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(format!("{file}: {error}")),
    };

    // One byte past the most, so that a file over it is seen to be, and as bytes, so that one cut
    // in the middle of a character reads as too long and not as not UTF-8.
    let mut bytes = Vec::new();
    handle
        .take(u64::from(FILE_BYTES_MAX) + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{file}: {error}"))?;
    if bytes.len() > usize::from(FILE_BYTES_MAX) {
        return Err(format!("{file}: over {FILE_BYTES_MAX} bytes"));
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("{file}: not UTF-8"))?;
    parse(file, &text)
}

/// The keys and values of `text`, the contents of `file`, which is at most `FILE_BYTES_MAX` bytes,
/// so that the lines are bounded.
///
/// Each line is empty, a comment that starts with `#`, or `KEY=value`. A key is upper case letters,
/// digits and `_`, and doesn't start with a digit. A value is either single-quoted, and taken as it
/// is between the quotes, or unquoted, with none of what dotenv would read differently from this:
/// whitespace, which it trims, `#`, which can start a comment, `$`, which it substitutes, `\`,
/// which it escapes, and quotes. So a file means the same to both. No value can hold a `'`, as
/// nothing needs one yet, and an escape for it would be a second meaning of `\`.
///
/// An error names the file, the line and the key if it has one, and never the value, as an
/// override can hold a password.
fn parse(file: SettingsFile, text: &str) -> Result<BTreeMap<String, String>, String> {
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

        if entries.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(format!("{file}:{number}: {key}: set twice"));
        }
    }
    Ok(entries)
}

/// What a value that `unquote` refuses is told. A quote is never the fix for a `'`, so it says so.
const VALUE_RULE: &str =
    "a value with whitespace, \", #, $ or \\ goes in '...', and no value can hold a '";

fn is_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let first = bytes.next().is_some_and(|byte| byte.is_ascii_uppercase() || byte == b'_');
    first && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// What `value` holds: between the quotes if it is single-quoted, or as it is. `None` for a value
/// that dotenv would read differently, and for one that holds a `'`.
fn unquote(value: &str) -> Option<&str> {
    if let Some(quoted) = value.strip_prefix('\'') {
        return quoted.strip_suffix('\'').filter(|inner| !inner.contains('\''));
    }
    let special = |c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '#' | '$' | '\\');
    (!value.contains(special)).then_some(value)
}

/// `over`, the keys and values of `.env.override`, laid on `base`, those of `.env`, each value
/// with the file it came from. A key in `over` that `base` lacks is an error, as it's a typo or a
/// setting that was renamed, so the keys are `base`'s and no more.
fn layer(
    base: BTreeMap<String, String>,
    over: BTreeMap<String, String>,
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

    use super::{
        Entry, Process, Settings,
        SettingsFile::{self, Base, Override},
        Sources, layer, parse,
    };

    /// A process environment that holds `pairs` and nothing else.
    fn process(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Result<String, VarError> {
        let pairs: BTreeMap<String, String> =
            pairs.iter().map(|&(key, value)| (key.to_owned(), value.to_owned())).collect();
        move |key| pairs.get(key).cloned().ok_or(VarError::NotPresent)
    }

    fn entry(value: &str, file: SettingsFile) -> Entry {
        Entry { value: value.to_owned(), file }
    }

    /// `text` as `.env`, with no override.
    fn files(text: &str) -> BTreeMap<String, Entry> {
        layer(parse(Base, text).unwrap(), BTreeMap::new()).unwrap()
    }

    /// `key`'s value as a secret, taken out of the wrapper that keeps it from being printed.
    fn secret<P: Process>(sources: &mut Sources<P>, key: &str) -> Result<String, String> {
        sources.secret::<String>(key).map(|secret| secret.0)
    }

    /// What `dev run` gives a fresh clone: the tracked file, and `DATABASE_URL` from `dev`.
    #[test]
    fn the_tracked_file_and_a_database_url_are_every_setting() {
        let files = files(include_str!("../.env"));
        let process = process(&[("DATABASE_URL", "postgres://localhost/scaffold")]);

        let settings = Settings::from_sources(Sources { files, process }).unwrap();
        assert_eq!(settings.database_url.expose(), "postgres://localhost/scaffold");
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

    /// Each a line that dotenv reads, or reads differently, and this refuses, by the file and line
    /// and never the value.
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

    /// Empty is a second way to say not set, so neither source can give it.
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

    /// A secret's bad value is named by its key alone, and once read, `Debug` doesn't show it.
    #[test]
    fn a_secret_is_never_printed() {
        let mut sources =
            Sources { files: files("PORT=hunter2\nURL=hunter2"), process: process(&[]) };

        let error = sources.secret::<u16>("PORT").unwrap_err();
        assert_eq!(error, "PORT: invalid digit found in string");
        let read = sources.secret::<String>("URL").unwrap();
        assert_eq!(format!("{read:?}"), "Secret(..)");
    }

    /// Each read takes its key out, so what is left is what nothing reads.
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
