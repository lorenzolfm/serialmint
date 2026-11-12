//! The binary, booted on ports of its own choosing, signalled as a deployment does, and how it
//! ended, for the tests of what it exports and of how it stops.

use std::{
    net::SocketAddr,
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    sync::oneshot,
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};
use tonic::transport::Channel;

use super::{
    BLIND_INDEX, DRAIN, LOG, MIGRATE_WAIT, REGULAR, SENSITIVE, WAIT_MAX, binary, connect, directory,
};

// The times of the shutdown, as `src/shutdown.rs` says, written again and not shared: they are
// what a deployment counts on, and so what these tests check the binary against. A constant that
// both read would let a wrong change to it pass here too.

/// From the signal to the exit, at most, as `src/shutdown.rs` says.
pub const SHUTDOWN_MAX: Duration = Duration::from_secs(25);

/// From the signal, when every task is to have finished, as `src/shutdown.rs` says.
pub const FINISHED_BY: Duration = Duration::from_secs(20);

/// What `SERVICE_VERSION` is in these tests, so that the resource shows that it is read.
pub const VERSION: &str = "1.2.3-test";

/// What a sample's secret starts with, as [`sample_json`] gives it, which a test may not find in
/// what is exported or written.
pub const SAMPLE_SECRET: &str = "the-secret-of-a-sample";

/// What a sample's note is, as [`sample_json`] gives it, which a test may not find in what is
/// exported or written either.
pub const SAMPLE_NOTE: &str = "the-note-of-a-sample";

/// The binary, booted with its stdout and stderr read as they come, as a pipe that fills would
/// stop it at its next line.
pub struct Booted {
    child: Child,
    /// The database that [`Booted::start_on_its_own`] made, which lasts as long as the binary.
    _test_database: Option<database::testing::TestDatabase>,
    pub grpc_address: SocketAddr,
    pub rest_address: SocketAddr,
    /// Each line of stdout as it comes, for a test that waits for one while the binary runs.
    lines: Arc<Mutex<Vec<String>>>,
    stdout: JoinHandle<String>,
    stderr: JoinHandle<String>,
}

/// How a booted binary ended.
pub struct Ended {
    pub status: ExitStatus,
    /// From the signal that the test sent last, or that it names, to the exit.
    pub took: Duration,
    pub stdout: String,
    pub stderr: String,
}

impl Booted {
    /// The binary in a directory of `name`'s, with no settings file, with `environment` and the
    /// settings that no test here is about, once both of its servers serve. On port 0, and at the
    /// ports that it says it bound, so that no test can take another's between a port's choice and
    /// its bind. A binary that exits first fails the test at once, with its exit status and what
    /// it wrote.
    pub async fn start(name: &str, database_url: &str, environment: &[(&str, &str)]) -> Self {
        let mut command = command(name, database_url, environment);
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let (bound, addresses) = oneshot::channel();
        let lines = Arc::default();
        let stdout = read_bound(child.stdout.take().unwrap(), bound, Arc::clone(&lines));
        let stderr = read_all(child.stderr.take().unwrap());
        // The sender goes with stdout, which closes when the binary exits.
        let Ok((grpc_address, rest_address)) = timeout(WAIT_MAX, addresses).await.unwrap() else {
            let status = child.wait().await.unwrap();
            let (stdout, stderr) = (stdout.await.unwrap(), stderr.await.unwrap());
            panic!("exited before both servers listened, {status}: {stdout}{stderr}");
        };
        connect(&mut child, grpc_address).await;
        Self { child, _test_database: None, grpc_address, rest_address, lines, stdout, stderr }
    }

    /// The binary, as [`Booted::start`] runs it, where its boot fails: how it ended, once it has,
    /// with 1, and before either server listened.
    pub async fn refused(name: &str, database_url: &str, environment: &[(&str, &str)]) -> Ended {
        let started = Instant::now();
        let output = timeout(WAIT_MAX, command(name, database_url, environment).output()).await;
        let output = output.unwrap().unwrap();
        let took = started.elapsed();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{}: {stdout}{stderr}", output.status);
        assert!(!stdout.contains(" listening "), "{stdout}");
        Ended { status: output.status, took, stdout, stderr }
    }

    /// As [`Booted::start`], on a database of its own, as each boot migrates, and leads. For a test
    /// that doesn't look at the database.
    pub async fn start_on_its_own(name: &str, environment: &[(&str, &str)]) -> Self {
        let test_database = database::testing::test_database().await;
        let booted = Self::start(name, test_database.url(), environment).await;
        Self { _test_database: Some(test_database), ..booted }
    }

    /// The next line of stdout, from when it started, that holds `text`, once one does, as the
    /// lines come.
    pub async fn line(&self, text: &str) -> String {
        let waited = timeout(WAIT_MAX, async {
            loop {
                if let Some(line) = self.lines().into_iter().find(|line| line.contains(text)) {
                    return line;
                }
                sleep(Duration::from_millis(20)).await;
            }
        });
        let lines = self.lines().join("\n");
        waited.await.unwrap_or_else(|_| panic!("no line with {text:?} in:\n{lines}"))
    }

    /// The lines of stdout so far.
    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub async fn channel(&mut self) -> Channel {
        connect(&mut self.child, self.grpc_address).await
    }

    /// Whether it still runs.
    pub fn runs(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// `signal`, such as `TERM`, as `kill -TERM` sends it, and when.
    pub async fn signal(&self, signal: &str) -> Instant {
        let pid = self.child.id().unwrap().to_string();
        let sent = Instant::now();
        let kill_status = Command::new("kill").args([&format!("-{signal}"), &pid]).status().await;
        assert!(kill_status.unwrap().success());
        sent
    }

    /// SIGTERM, as a deployment sends, and how the binary ended.
    pub async fn terminate(self) -> Ended {
        let signalled = self.signal("TERM").await;
        self.ended(signalled).await
    }

    /// How the binary ended, and how long after `since` it did.
    pub async fn ended(mut self, since: Instant) -> Ended {
        let status = timeout(WAIT_MAX, self.child.wait()).await.unwrap().unwrap();
        let took = since.elapsed();
        let stdout = self.stdout.await.unwrap();
        let stderr = self.stderr.await.unwrap();
        Ended { status, took, stdout, stderr }
    }
}

impl Ended {
    /// It exited 0 within its time, with nothing on stderr.
    pub fn well(&self) {
        assert!(self.status.success(), "{}: {}{}", self.status, self.stdout, self.stderr);
        assert!(self.took < SHUTDOWN_MAX, "{:?}", self.took);
        assert_eq!(self.stderr, "");
    }
}

/// The binary in a directory of `name`'s, as [`Booted::start`] says, with `environment` laid over
/// the settings that no test here is about.
fn command(name: &str, database_url: &str, environment: &[(&str, &str)]) -> Command {
    let mut all = vec![
        ("GRPC_SOCKET", "127.0.0.1:0"),
        ("REST_SOCKET", "127.0.0.1:0"),
        ("DATABASE_URL", database_url),
        SENSITIVE,
        REGULAR,
        BLIND_INDEX,
        ("SERVICE_VERSION", VERSION),
    ];
    for default in [LOG, DRAIN, MIGRATE_WAIT] {
        if !environment.iter().any(|(key, _)| *key == default.0) {
            all.push(default);
        }
    }
    all.extend_from_slice(environment);
    binary(&directory(name), &all)
}

/// Everything that `pipe`, the binary's stdout, gives, to its end, each line into `lines` as it
/// comes, and on `bound`, once both lines that say where its servers listen have come, the two
/// addresses.
fn read_bound(
    pipe: impl AsyncRead + Unpin + Send + 'static,
    bound: oneshot::Sender<(SocketAddr, SocketAddr)>,
    lines_so_far: Arc<Mutex<Vec<String>>>,
) -> JoinHandle<String> {
    tokio::spawn(async move {
        let mut lines = BufReader::new(pipe).lines();
        let (mut grpc, mut rest, mut bound) = (None, None, Some(bound));
        let mut text = String::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            let address = |server: &str| {
                let (_, after) = line.split_once(&format!(" {server} listening address="))?;
                after.split_whitespace().next()?.parse::<SocketAddr>().ok()
            };
            grpc = grpc.or_else(|| address("gRPC"));
            rest = rest.or_else(|| address("REST"));
            if let (Some(grpc), Some(rest)) = (grpc, rest)
                && let Some(bound) = bound.take()
            {
                // The test may have given up waiting.
                let _gone = bound.send((grpc, rest));
            }
            text.push_str(&line);
            text.push('\n');
            lines_so_far.lock().unwrap_or_else(PoisonError::into_inner).push(line);
        }
        text
    })
}

/// Everything that `pipe` gives, to its end.
fn read_all(mut pipe: impl AsyncRead + Unpin + Send + 'static) -> JoinHandle<String> {
    tokio::spawn(async move {
        let mut text = String::new();
        pipe.read_to_string(&mut text).await.unwrap();
        text
    })
}

/// The whole response of the binary's REST socket to `method path`, with `headers` and `body`.
/// By hand, as the test has no HTTP client, and HTTP/1.1's `Connection: close` ends the response
/// with the connection.
pub async fn rest(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> String {
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: scaffold\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.extend([name, ": ", value, "\r\n"]);
    }
    if !body.is_empty() {
        request.push_str("Content-Type: application/json\r\n");
    }
    let length = body.len().to_string();
    request.extend(["Content-Length: ", &length, "\r\n\r\n", body]);

    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    timeout(WAIT_MAX, stream.read_to_string(&mut response)).await.unwrap().unwrap();
    response
}

/// A sample's body as REST takes it, with `text` as its `non_empty_text`, a secret of that text's
/// own, as the column's unique index refuses a second sample with the first's, and a note.
pub fn sample_json(text: &str) -> String {
    let values = [
        r#""non_empty_bytea":"AA==""#,
        r#""positive_smallint":1,"positive_integer":1,"positive_bigint":1"#,
        r#""non_negative_smallint":0,"non_negative_integer":0,"non_negative_bigint":0"#,
        r#""tautology":true,"uuidv7":"0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b""#,
        &format!(r#""secret":"{SAMPLE_SECRET} of {text}""#),
        &format!(r#""note":"{SAMPLE_NOTE}""#),
    ];
    format!(r#"{{"non_empty_text":"{text}",{}}}"#, values.join(","))
}
