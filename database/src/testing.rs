//! A database of its own for each test, cloned from a template that holds the migrations, so that a
//! test can commit, and two tests can run at once. [`empty_test_database`] clones one that holds
//! none, for a test of what runs them.
//!
//! `dev test`, `dev mutants` and the package's build start the cluster and build the template, and
//! name it in `DATABASE_URL`. See `test_cluster` in `nix/postgres.nix`. This refuses any other URL,
//! by its name and by how it reaches its server, as tests commit, and the variable in a shell
//! usually names the checkout's own database.
//!
//! A clone stays until its [`TestDatabase`] goes, however that happens: dropped, or with its
//! process killed. The next test to start removes what is left, so there is no second way to clean
//! up.

use std::{env, error::Error as _, fmt};

use tokio_postgres::{Client, Config, Connection, NoTls, Socket, config::Host, tls::NoTlsStream};

/// What `up` in `nix/postgres.nix` names a template: this, and a hash of `migrations/`.
const TEMPLATE_PREFIX: &str = "test_template_";
const TEMPLATE_HASH_LENGTH: usize = 32;

/// A clone's name is this and its id. The id is the backend process of the session that owns the
/// clone, and also the key of the lock which that session holds.
const CLONE_PREFIX: &str = "test_clone_";

/// A template takes no connections, so a clone's owner sits in the one database that every cluster
/// has.
const SERVER_DATABASE: &str = "postgres";

/// The template that every cluster has, which holds nothing that `initdb` didn't put there.
const EMPTY_TEMPLATE: &str = "template0";

/// A new clone of the template. Owns it: another test can remove it once this has dropped, so hold
/// this for as long as anything uses the URL.
pub struct TestDatabase {
    url: String,

    /// The session that holds the lock that keeps the clone from being swept, and its socket. Its
    /// only use is staying open, and a session that ends for any reason gives the lock up. Not
    /// polled once the clone is made: the server keeps a session while its socket is open, which
    /// is as long as this, whichever runtime made it and whether or not that runtime still runs.
    _owner: (Client, Connection<Socket, NoTlsStream>),
}

impl TestDatabase {
    /// With no password, as the cluster has none, so this can be printed.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }
}

/// Clones the template in `DATABASE_URL`, and refuses before connecting if it names anything else.
/// Each call makes a new clone, so a test that needs two connections calls this once and connects
/// to its URL twice.
///
/// Panics and doesn't return an error, as all a test could do with one is panic, and `unwrap` would
/// print the debug form, where this prints what to do. A shell's `DATABASE_URL` usually names the
/// checkout's own database, so a plain `cargo test` gets here.
pub async fn test_database() -> TestDatabase {
    clone(Source::Migrated).await
}

/// As [`test_database`], with none of the migrations run, for a test of what runs them. Still only
/// on the tests' cluster, which `DATABASE_URL` names through its template.
pub async fn empty_test_database() -> TestDatabase {
    clone(Source::Empty).await
}

/// What a clone is made from.
#[derive(Clone, Copy)]
enum Source {
    /// The template in `DATABASE_URL`, which holds the migrations.
    Migrated,
    /// [`EMPTY_TEMPLATE`].
    Empty,
}

#[expect(clippy::panic, reason = "a panic is how a test reports a failure")]
async fn clone(source: Source) -> TestDatabase {
    #[expect(
        clippy::disallowed_methods,
        reason = "the tests' template, which `dev test` sets, and not a setting of the process"
    )]
    let url = env::var("DATABASE_URL");
    let result = match url {
        Ok(url) => clone_template(&url, source).await,
        Err(_) => Err(Error::Unset),
    };
    result.unwrap_or_else(|error| panic!("{error}"))
}

#[derive(Debug)]
enum Error {
    Unset,
    NotATestDatabase { name: Option<String> },
    NoCloneUrl { name: String },
    NotASocket,
    OwnerEnded,
    Postgres(tokio_postgres::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unset => {
                write!(formatter, "DATABASE_URL isn't set to a URL: run the tests with dev test")
            },
            // Never the URL, which can hold another server's password.
            Self::NotATestDatabase { name } => {
                let name = name.as_deref().unwrap_or("no database");
                write!(
                    formatter,
                    "tests commit, so they run only on a template built for them, and \
                     DATABASE_URL names {name}: run the tests with dev test, which sets it"
                )
            },
            Self::NoCloneUrl { name } => write!(
                formatter,
                "DATABASE_URL names {name}, but in a way that a clone's name can't take the place \
                 of, so a clone's URL would still reach the template: run the tests with dev \
                 test, which sets it"
            ),
            Self::NotASocket => write!(
                formatter,
                "tests commit, so they run only on the cluster that dev test starts, which \
                 listens only on a socket, and DATABASE_URL reaches its server some other way: \
                 run the tests with dev test, which sets it"
            ),
            Self::OwnerEnded => write!(
                formatter,
                "the session that would own a test's database ended before the database was made"
            ),
            // Its own text says only "database error", and what the server said is its source.
            Self::Postgres(error) => match error.source() {
                Some(source) => write!(formatter, "{error}: {source}"),
                None => write!(formatter, "{error}"),
            },
        }
    }
}

impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Postgres(error)
    }
}

async fn clone_template(url: &str, source: Source) -> Result<TestDatabase, Error> {
    let template = Template::parse(url)?;

    // Polled only beside the queries that make the clone, and kept unpolled after, so that the
    // session lasts as long as `TestDatabase` and not as long as the task of some runtime. It ends
    // cleanly only once its client has dropped, which it hasn't here.
    let (owner, mut connection) = template.server.connect(NoTls).await?;
    let url = tokio::select! {
        made = make_clone(&owner, &template, source) => made?,
        ended = &mut connection => {
            return Err(ended.map_or_else(Error::Postgres, |()| Error::OwnerEnded));
        },
    };

    Ok(TestDatabase { url, _owner: (owner, connection) })
}

/// The clone's URL, once the lock that `owner` takes for it, and then the clone of `source`, exist.
async fn make_clone(
    owner: &Client,
    template: &Template<'_>,
    source: Source,
) -> Result<String, Error> {
    // Unique among live sessions, and a dead one's clone of the same name is swept below. The lock
    // comes before the clone exists, as a clone with no lock on it reads as a dead one's.
    let id: i32 = owner.query_one("SELECT pg_backend_pid()", &[]).await?.try_get(0)?;
    owner.execute("SELECT pg_advisory_lock($1)", &[&i64::from(id)]).await?;

    sweep(owner).await?;

    // Written into the statement, as this takes no parameters. Both names come from a check: the
    // template's from `Template::parse`, and the clone's is a number.
    //
    // FILE_COPY, as the default WAL_LOG takes twice as long, and writes the whole template into the
    // WAL, which is RAM here.
    let clone = clone_name(id);
    // The checks hold here, where the names are written. `sweep` finds this clone's lock by
    // reading the id back out of its name. The empty template is a constant, which needs none.
    assert_eq!(clone_id(&clone), Some(id), "{clone}");
    let template_name = match source {
        Source::Migrated => {
            assert!(is_template_name(&template.name), "{}", template.name);
            &template.name
        },
        Source::Empty => EMPTY_TEMPLATE,
    };
    owner
        .batch_execute(&format!(
            "CREATE DATABASE {clone} TEMPLATE {template_name} STRATEGY FILE_COPY"
        ))
        .await?;

    // `split_around_name` asked the client about another name in this place, and this is the URL
    // that a test gets. Not printed, as a URL can hold a password.
    let url = template.url_of(&clone);
    let reached = url.parse::<Config>().ok();
    assert_eq!(reached.as_ref().and_then(Config::get_dbname), Some(clone.as_str()), "{clone}");

    Ok(url)
}

/// Removes each clone whose owner has gone, which is what taking its lock shows, so nothing here
/// depends on how it went. Tests that get here at once skip what another holds.
///
/// Bounded by twice `max_connections`. A live clone's owner holds one of those connections, so
/// less than half of a full list is live, and the rest goes, with this sweep or with the one that
/// holds its lock. What doesn't fit goes with the next. The owner's own id can only be a dead
/// session's clone, as this one has yet to make its own, and a session can take its own lock
/// again, so that goes too.
async fn sweep(owner: &Client) -> Result<(), Error> {
    let clones = owner
        .query(
            "SELECT datname::text FROM pg_database WHERE starts_with(datname::text, $1)
             LIMIT 2 * current_setting('max_connections')::int",
            &[&CLONE_PREFIX],
        )
        .await?;

    for row in clones {
        let name: &str = row.try_get(0)?;
        // A database that only shares the prefix, as a test can make one. No session owns it, so
        // it isn't this sweep's to remove.
        let Some(id) = clone_id(name) else {
            continue;
        };
        let key = i64::from(id);

        let free: bool =
            owner.query_one("SELECT pg_try_advisory_lock($1)", &[&key]).await?.try_get(0)?;
        if free {
            // IF EXISTS, as another test can have removed it between the list and the lock. FORCE,
            // as a client that outlived the owner would otherwise keep it.
            let clone = clone_name(id);
            owner.batch_execute(&format!("DROP DATABASE IF EXISTS {clone} WITH (FORCE)")).await?;

            // Taken just above, so this session holds it.
            let unlocked: bool =
                owner.query_one("SELECT pg_advisory_unlock($1)", &[&key]).await?.try_get(0)?;
            assert!(unlocked, "{clone}");
        }
    }

    Ok(())
}

fn clone_name(id: i32) -> String {
    format!("{CLONE_PREFIX}{id}")
}

/// The id in a name that `clone_name` wrote for a backend, and in no other. `007` and `+7` would
/// read as the id of another name, no backend has `0` or `-7`, and `-7` would need quoting where
/// `sweep` writes the name into a statement.
fn clone_id(name: &str) -> Option<i32> {
    name.strip_prefix(CLONE_PREFIX)?
        .parse()
        .ok()
        .filter(|id| *id > 0)
        .filter(|id| clone_name(*id) == name)
}

/// A URL that names a template, split around that name, so that a clone's URL differs in nothing
/// else.
struct Template<'url> {
    name: String,
    url_before_name: &'url str,
    url_after_name: &'url str,
    server: Config,
}

impl<'url> Template<'url> {
    fn parse(url: &'url str) -> Result<Self, Error> {
        // What the client would connect to, as a URL can say it in more than one way. A URL it
        // can't read is refused and not reported, as its error can quote the URL.
        let mut server: Config = url.parse().map_err(|_| Error::NotATestDatabase { name: None })?;
        let Some(name) = server.get_dbname().map(str::to_owned) else {
            return Err(Error::NotATestDatabase { name: None });
        };

        if !is_template_name(&name) {
            return Err(Error::NotATestDatabase { name: Some(name) });
        }
        let Some((url_before_name, url_after_name)) = split_around_name(url, &name) else {
            return Err(Error::NoCloneUrl { name });
        };

        // After the name, so that a shell's URL, which names the checkout's database over loopback,
        // is told what it names.
        if !reaches_only_a_socket(&server) {
            return Err(Error::NotASocket);
        }

        server.dbname(SERVER_DATABASE);
        Ok(Self { name, url_before_name, url_after_name, server })
    }

    fn url_of(&self, database: &str) -> String {
        format!("{}/{database}{}", self.url_before_name, self.url_after_name)
    }
}

/// Exactly what `up` writes. So nothing but a template gets through, and the name is safe to write
/// into a statement.
fn is_template_name(name: &str) -> bool {
    name.strip_prefix(TEMPLATE_PREFIX).is_some_and(|hash| {
        hash.len() == TEMPLATE_HASH_LENGTH
            && hash.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// What comes before and after the name, if another name in that place is what the client would
/// connect to. It takes `?dbname=` over the path, in more than one spelling, and the name can also
/// appear inside something else, so this asks the client and doesn't read the URL itself.
fn split_around_name<'url>(url: &'url str, name: &str) -> Option<(&'url str, &'url str)> {
    let (before, after) = url.split_once(&format!("/{name}"))?;

    // No backend has this id, so it is the name of no clone.
    let probe = clone_name(0);
    let config: Config = format!("{before}/{probe}{after}").parse().ok()?;
    (config.get_dbname() == Some(probe.as_str())).then_some((before, after))
}

/// Every tests' cluster listens only on a socket, in a directory that only its account can enter,
/// so a URL that reaches a server any other way is not one of them, whatever it names.
fn reaches_only_a_socket(server: &Config) -> bool {
    // `hostaddr` outranks `host`, and is always TCP.
    if server.get_hostaddrs().is_empty() {
        // `all` holds for no hosts, and a client with none has nothing to reach.
        let hosts = server.get_hosts();
        !hosts.is_empty() && hosts.iter().all(|host| matches!(host, Host::Unix(_)))
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::{io, net::TcpListener};

    use tokio_postgres::error::SqlState;

    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn template_name() -> String {
        format!("test_template_{HASH}")
    }

    fn refusal(url: &str) -> Error {
        match Template::parse(url) {
            Err(error) => error,
            Ok(_) => panic!("{url} wasn't refused"),
        }
    }

    fn name_refused(url: &str) -> Option<String> {
        match refusal(url) {
            Error::NotATestDatabase { name } => name,
            other => panic!("{url} was refused some other way: {other}"),
        }
    }

    fn clone_url_refused(url: &str) -> String {
        match refusal(url) {
            Error::NoCloneUrl { name } => name,
            other => panic!("{url} was refused some other way: {other}"),
        }
    }

    #[test]
    fn takes_what_up_prints() {
        let name = template_name();
        let url = format!("postgres://postgres@%2Fdev%2Fshm%2Fx:5432/{name}?connect_timeout=10");

        let template = Template::parse(&url).unwrap();

        assert_eq!(template.name, name);
        assert_eq!(template.server.get_dbname(), Some(SERVER_DATABASE));
        assert_eq!(
            template.url_of("test_clone_7"),
            "postgres://postgres@%2Fdev%2Fshm%2Fx:5432/test_clone_7?connect_timeout=10",
        );
    }

    #[test]
    fn refuses_what_names_another_database() {
        // The dev database's URL is what `.envrc` exports, so it is the one a shell usually holds.
        let dev = "postgres://postgres:secret@127.0.0.1:17527/scaffold?connect_timeout=10";
        assert_eq!(name_refused(dev).as_deref(), Some("scaffold"));
        assert_eq!(name_refused("postgres://u@h/postgres").as_deref(), Some("postgres"));

        // A clone, and what a killed run leaves.
        assert_eq!(name_refused("postgres://u@h/test_clone_7").as_deref(), Some("test_clone_7"));
        let building = format!("test_building_{HASH}");
        assert_eq!(name_refused(&format!("postgres://u@h/{building}")), Some(building));
    }

    #[test]
    fn refuses_what_only_looks_like_a_template() {
        for name in [
            "test_template_".to_owned(),
            format!("test_template_{}", &HASH[1..]),
            format!("test_template_{HASH}0"),
            format!("test_template_{}", HASH.to_uppercase()),
            format!("test_template_{}g", &HASH[1..]),
            // `/` and `:` sort just outside the digits, `` ` `` and `g` just outside `a` to `f`.
            format!("test_template_{}/", &HASH[1..]),
            format!("test_template_{}:", &HASH[1..]),
            format!("test_template_{}`", &HASH[1..]),
            format!("xtest_template_{HASH}"),
            HASH.to_owned(),
            // What would otherwise be written into a statement.
            format!("test_template_{}\"; DROP DATABASE scaffold; --", &HASH[1..]),
        ] {
            assert_eq!(name_refused(&format!("postgres://u@h/{name}?")).as_deref(), Some(&*name));
        }
    }

    #[test]
    fn refuses_a_url_that_says_the_name_some_other_way() {
        let name = template_name();

        // The client takes `dbname` over the path, whichever way round the two disagree.
        let url = format!("postgres://u@h/scaffold?dbname={name}");
        assert_eq!(clone_url_refused(&url), name);
        let url = format!("postgres://u@h/{name}?dbname=scaffold");
        assert_eq!(name_refused(&url).as_deref(), Some("scaffold"));

        // The same name twice would leave a clone's URL naming the template, in either spelling.
        let url = format!("postgres://u@h/{name}?dbname={name}");
        assert_eq!(clone_url_refused(&url), name);
        let url = format!("postgres://u@h/{name}?db%6Eame={name}");
        assert_eq!(clone_url_refused(&url), name);

        // Not a URL, so there is nowhere to put a clone's name.
        let url = format!("host=h user=u dbname={name}");
        assert_eq!(clone_url_refused(&url), name);
        let url = format!("host=h user=u options=/{name} dbname={name}");
        assert_eq!(clone_url_refused(&url), name);

        // The name inside something else, here a password.
        let url = format!("postgres://u:/{name}@h/{name}");
        assert_eq!(clone_url_refused(&url), name);
    }

    #[test]
    fn refuses_a_url_that_reaches_its_server_other_than_through_a_socket() {
        let name = template_name();
        for url in [
            format!("postgres://postgres@127.0.0.1:5432/{name}"),
            // `hostaddr` outranks the socket, and is always TCP.
            format!("postgres://postgres@%2Ftmp/{name}?hostaddr=127.0.0.1"),
            // A second host is tried when the first fails.
            format!("postgres://postgres@%2Ftmp,127.0.0.1/{name}"),
            format!("postgres://postgres@%2Ftmp/{name}?host=127.0.0.1"),
            format!("postgres:///{name}"),
        ] {
            assert!(matches!(refusal(&url), Error::NotASocket), "{url}");
        }

        // A socket given as a parameter is one too.
        let url = format!("postgres://postgres@/{name}?host=%2Ftmp");
        assert_eq!(Template::parse(&url).unwrap().name, name);
    }

    /// `sweep` reads a lock's key back out of a name, so only what `clone_name` writes for a
    /// backend has one.
    #[test]
    fn a_clone_id_is_read_only_from_what_clone_name_writes() {
        assert_eq!(clone_id(&clone_name(7)), Some(7));
        assert_eq!(clone_id(&clone_name(i32::MAX)), Some(i32::MAX));
        for name in [
            "test_clone_007",
            "test_clone_+7",
            "test_clone_-7",
            "test_clone_0",
            "test_clone_",
            "test_clone_7x",
            "test_clone_2147483648",
            "xtest_clone_7",
        ] {
            assert_eq!(clone_id(name), None, "{name}");
        }
    }

    #[test]
    fn refuses_a_url_with_no_name_or_that_it_cannot_read() {
        assert_eq!(name_refused("postgres://u@h"), None);
        assert_eq!(name_refused("postgres://u@h/?connect_timeout=10"), None);
        assert_eq!(name_refused("not a url"), None);
        assert_eq!(name_refused("postgres://secret@h:not-a-port/scaffold"), None);
    }

    /// What reaches a person, as `dev migrate` once printed a URL with its password.
    #[test]
    fn a_refusal_prints_no_password() {
        let name = template_name();
        let urls = [
            "postgres://postgres:secret@127.0.0.1:17527/scaffold?connect_timeout=10".to_owned(),
            "postgres://postgres:secret@127.0.0.1:not-a-port/scaffold".to_owned(),
            format!("postgres://postgres:secret@h/scaffold?dbname={name}"),
            format!("postgres://postgres:secret@127.0.0.1:17527/{name}"),
        ];
        for url in urls {
            let Err(error) = Template::parse(&url) else {
                panic!("{url} wasn't refused");
            };

            assert!(!error.to_string().contains("secret"), "{error}");
            assert!(!format!("{error:?}").contains("secret"), "{error:?}");
        }
    }

    /// A listener that would see the connection, on a port that the URL names. Whatever the refusal
    /// is, it has to come before this.
    #[tokio::test]
    async fn refuses_before_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = format!("postgres://postgres@127.0.0.1:{port}");

        let dev = format!("{server}/scaffold?connect_timeout=1");
        let dev = clone_template(&dev, Source::Migrated).await;
        // A template's name, so that only how the URL reaches its server refuses it. An empty
        // clone, so that each source is shown refused before connecting.
        let tcp = format!("{server}/{}?connect_timeout=1", template_name());
        let tcp = clone_template(&tcp, Source::Empty).await;

        assert!(matches!(dev, Err(Error::NotATestDatabase { .. })));
        assert!(matches!(tcp, Err(Error::NotASocket)));
        let accepted = listener.accept().map(|_| ()).map_err(|error| error.kind());
        assert_eq!(accepted, Err(io::ErrorKind::WouldBlock));
    }

    /// A clone that a dead session left, whose id this session now has. It can take its own lock
    /// again, and no other session can take it, so only this sweep can remove this clone. So no
    /// other test or `--jobs` can do the work of a sweep that does nothing.
    #[tokio::test]
    async fn a_sweep_removes_a_clone_that_it_can_lock() {
        let TestDatabase { url, _owner: (owner, connection) } = test_database().await;
        tokio::spawn(connection);

        sweep(&owner).await.unwrap();

        let error = tokio_postgres::connect(&url, NoTls).await.err().unwrap();
        assert_eq!(error.code(), Some(&SqlState::INVALID_CATALOG_NAME));
    }

    /// Far more than a backend takes to see that its client has gone, which ends its session and
    /// gives its lock up.
    const LOCK_WAIT: &str = "1s";

    /// What a `TestDatabase` in a static meets under `cargo test`, where each test has a runtime of
    /// its own, and the first one's ends with it. A wait on the clone's lock would end with the
    /// lock if its session had gone, so only a session that is still there makes the wait run out.
    #[test]
    fn a_database_outlives_the_runtime_that_made_it() {
        let test_database = runtime().block_on(test_database());

        runtime().block_on(async {
            #[expect(clippy::disallowed_methods, reason = "the template that `database` clones")]
            let url = env::var("DATABASE_URL").unwrap();
            let (waiter, connection) =
                Template::parse(&url).unwrap().server.connect(NoTls).await.unwrap();
            tokio::spawn(connection);

            let clone: Config = test_database.url().parse().unwrap();
            let id = clone_id(clone.get_dbname().unwrap()).unwrap();
            waiter.batch_execute(&format!("SET lock_timeout = '{LOCK_WAIT}'")).await.unwrap();
            let locked = waiter.execute("SELECT pg_advisory_lock($1)", &[&i64::from(id)]).await;

            assert_eq!(locked.unwrap_err().code(), Some(&SqlState::LOCK_NOT_AVAILABLE));
        });
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }
}
