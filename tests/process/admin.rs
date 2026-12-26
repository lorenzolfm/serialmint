use tokio::io::AsyncWriteExt as _;

pub(crate) async fn run(
    name: &str,
    database_url: &str,
    keys: [(&str, &str); 6],
    stdin: &str,
) -> std::process::Output {
    run_command(name, "create", database_url, keys, stdin).await
}

pub(crate) async fn run_command(
    name: &str,
    command_name: &str,
    database_url: &str,
    keys: [(&str, &str); 6],
    stdin: &str,
) -> std::process::Output {
    run_command_args(name, &[command_name], database_url, keys, stdin).await
}

pub(crate) async fn run_command_args(
    name: &str,
    command_args: &[&str],
    database_url: &str,
    keys: [(&str, &str); 6],
    stdin: &str,
) -> std::process::Output {
    let directory = crate::directory(name);
    let [sensitive, regular, totp, admin_log, blind_index, _mint_seed] = keys;
    let env: Vec<(&str, &str)> = if command_args.first() == Some(&"create") {
        vec![("DATABASE_URL", database_url), sensitive, regular, totp, admin_log, blind_index]
    } else {
        vec![("DATABASE_URL", database_url), blind_index]
    };
    let mut command = crate::binary(&directory, &env);
    command.arg("admin").args(command_args);
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(stdin.as_bytes()).await.unwrap();
    drop(input);
    child.wait_with_output().await.unwrap()
}

pub(crate) const KEYS: [(&str, &str); 6] = [
    crate::SENSITIVE,
    crate::REGULAR,
    crate::TOTP,
    crate::ADMIN_LOG,
    crate::BLIND_INDEX,
    crate::MINT_SEED,
];

async fn client(database_url: &str) -> tokio_postgres::Client {
    let (client, connection) =
        tokio_postgres::connect(database_url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

async fn admins(client: &tokio_postgres::Client) -> Vec<(String, String, String)> {
    let select = "SELECT public_id::text, password_hash::text, created_on_host::text \
                  FROM admin_users JOIN admin_user_passwords ON admin_user_id = id ORDER BY id";
    let rows = client.query(select, &[]).await.unwrap();
    rows.iter().map(|row| (row.get(0), row.get(1), row.get(2))).collect()
}

fn shown<'text>(stdout: &'text str, label: &str) -> &'text str {
    let prefix = format!("{label}: ");
    let mut lines = stdout.lines().filter_map(|line| line.strip_prefix(&prefix));
    let value = lines.next().unwrap_or_else(|| panic!("no {label} in {stdout:?}"));
    assert_eq!(lines.next(), None, "{label} twice in {stdout:?}");
    value
}

#[tokio::test]
async fn admin_create_makes_an_admin_and_shows_its_password_once() {
    let test_database = database::testing::test_database().await;
    let name = "admin_create_makes_an_admin";

    let made = run(name, test_database.url(), KEYS, "admin@example.com\n").await;

    let stdout = String::from_utf8(made.stdout).unwrap();
    assert_eq!(String::from_utf8(made.stderr).unwrap(), "");
    assert!(made.status.success(), "{:?}", made.status);
    assert_eq!(stdout.lines().count(), 5, "{stdout}");
    let (public_id, password) = (shown(&stdout, "public id"), shown(&stdout, "password"));
    let _: &str = shown(&stdout, "created at");
    let host = shown(&stdout, "created on");
    assert_eq!(shown(&stdout, "granted"), "/serialmint.admin.v1.AdminService/GrantPermission");
    let client = client(test_database.url()).await;
    let [(stored_id, hash, stored_host)] = <[_; 1]>::try_from(admins(&client).await).unwrap();
    assert_eq!(stored_id, public_id);
    assert_eq!(stored_host, host);
    let expected_host = gethostname::gethostname().into_string().unwrap();
    assert_eq!(host, expected_host);
    assert_eq!(password.len(), password::GENERATED_CHARACTERS);
    assert!(!hash.contains(password));

    let refused = run(name, test_database.url(), KEYS, "Admin@Example.com\n").await;

    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(String::from_utf8(refused.stdout).unwrap(), "");
    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert!(stderr.contains("an admin has that email already"), "{stderr}");
    assert!(!stderr.to_lowercase().contains("admin@example.com"), "{stderr}");
    assert_eq!(admins(&client).await.len(), 1);
    let shown = password::Password::try_from(password.to_owned()).unwrap();
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let verified = hasher.slot().unwrap().verify(shown, &hash);
    assert!(matches!(verified, Ok(password::Verified::Current)), "{verified:?}");
}

#[tokio::test]
async fn admin_create_grants_grant_permission_to_the_first_admin_alone() {
    let test_database = database::testing::test_database().await;
    let name = "admin_create_grants_the_first_admin";

    let first = run(name, test_database.url(), KEYS, "first@example.com\n").await;
    let second = run(name, test_database.url(), KEYS, "second@example.com\n").await;

    assert!(first.status.success() && second.status.success(), "{first:?} {second:?}");
    let first = String::from_utf8(first.stdout).unwrap();
    let second = String::from_utf8(second.stdout).unwrap();
    assert_eq!(shown(&first, "granted"), "/serialmint.admin.v1.AdminService/GrantPermission");
    assert_eq!(shown(&second, "granted"), "nothing");
    let client = client(test_database.url()).await;
    let select = "SELECT public_id::text, method::text, granted_by_admin_user_id IS NULL,
                    expires_at IS NULL, revoked_at IS NULL
                  FROM admin_user_permissions JOIN admin_users ON admin_users.id = admin_user_id";
    let rows = client.query(select, &[]).await.unwrap();
    let grants: Vec<(String, String, bool, bool, bool)> = rows
        .iter()
        .map(|row| (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4)))
        .collect();
    let path = "/serialmint.admin.v1.AdminService/GrantPermission".to_owned();
    assert_eq!(grants, [(shown(&first, "public id").to_owned(), path, true, true, true)]);
}

#[tokio::test]
async fn admin_create_refuses_a_database_with_migrations_to_run() {
    let test_database = database::testing::test_database().await;
    let client = client(test_database.url()).await;
    let latest = "DELETE FROM __diesel_schema_migrations
                  WHERE version = (SELECT max(version) FROM __diesel_schema_migrations)
                  RETURNING version";
    let version: String = client.query_one(latest, &[]).await.unwrap().get(0);

    let name = "admin_create_refuses_migrations_to_run";
    let refused = run(name, test_database.url(), KEYS, "a@b\n").await;

    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert!(stderr.contains("the database has migrations to run"), "{stderr}");
    assert!(stderr.contains(&version), "{stderr}");
    let checks: i64 =
        client.query_one("SELECT count(*) FROM key_checks", &[]).await.unwrap().get(0);
    assert_eq!(checks, 0);
    assert_eq!(admins(&client).await.len(), 0);
}

#[tokio::test]
async fn admin_create_refuses_keys_other_than_the_databases() {
    let test_database = database::testing::test_database().await;
    let name = "admin_create_refuses_other_keys";
    let first = run(name, test_database.url(), KEYS, "a@b\n").await;
    assert!(first.status.success(), "{first:?}");

    let other = ("CIPHER_KEY_SENSITIVE", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    let keys = [
        other,
        crate::REGULAR,
        crate::TOTP,
        crate::ADMIN_LOG,
        crate::BLIND_INDEX,
        crate::MINT_SEED,
    ];
    let refused = run(name, test_database.url(), keys, "c@d\n").await;

    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8(refused.stderr).unwrap();
    let said =
        "CIPHER_KEY_SENSITIVE: does not match the encryption key used to initialize this database";
    assert!(stderr.contains(said), "{stderr}");
    assert!(stderr.contains("docs/runbooks/disaster-recovery.md"), "{stderr}");
    assert!(!stderr.contains(other.1), "{stderr}");
    assert_eq!(admins(&client(test_database.url()).await).await.len(), 1);
}

#[tokio::test]
async fn arguments_that_name_no_command_are_refused_with_the_usage() {
    let directory = crate::directory("arguments_that_name_no_command");
    let cases = [
        (&["admin"][..], "admin: missing subcommand", "serialmint admin --help"),
        (
            &["admin", "create", "admin@example.com"],
            "reads admin email from stdin",
            "serialmint admin create --help",
        ),
        (&["serve"], "unknown command 'serve'", "serialmint --help"),
    ];
    for (arguments, reason, help_hint) in cases {
        let refused = crate::binary(&directory, &[]).args(arguments).output().await.unwrap();

        assert_eq!(refused.status.code(), Some(1), "{arguments:?}");
        let stderr = String::from_utf8(refused.stderr).unwrap();
        assert!(stderr.contains(reason), "{arguments:?}: {stderr}");
        assert!(stderr.contains(help_hint), "{arguments:?}: {stderr}");
        assert!(!stderr.contains("admin@example.com"), "{arguments:?}: {stderr}");
    }
}

#[tokio::test]
async fn admin_create_refuses_an_invalid_database_url_before_reading_stdin() {
    let name = "admin_create_refuses_invalid_database_url";
    let bad_url = "postgres://postgres:hunter2@127.0.0.1:not-a-port/serialmint";
    let refused = run(name, bad_url, KEYS, "").await;

    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(String::from_utf8(refused.stdout).unwrap(), "");
    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert!(stderr.contains("DATABASE_URL: "), "{stderr}");
    assert!(!stderr.contains("stdin"), "{stderr}");
    assert!(!stderr.contains("hunter2"), "{stderr}");
}

#[tokio::test]
async fn admin_create_with_nothing_on_stdin_makes_no_admin() {
    let test_database = database::testing::test_database().await;
    let name = "admin_create_with_nothing_on_stdin";

    let refused = run(name, test_database.url(), KEYS, "").await;

    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(String::from_utf8(refused.stdout).unwrap(), "");
    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert!(stderr.contains("admin create: read no email from stdin"), "{stderr}");
    assert_eq!(admins(&client(test_database.url()).await).await.len(), 0);
}

#[tokio::test]
async fn admin_deactivate_deactivates_the_admin_of_the_email_on_stdin() {
    let test_database = database::testing::test_database().await;
    let name = "admin_deactivate_deactivates";
    let made = run(name, test_database.url(), KEYS, "admin@example.com\n").await;
    assert!(made.status.success(), "{made:?}");

    let refused_piped =
        run_command(name, "deactivate", test_database.url(), KEYS, "Admin@Example.com\n").await;
    assert_eq!(refused_piped.status.code(), Some(1));
    assert_eq!(String::from_utf8(refused_piped.stdout).unwrap(), "");
    let piped_stderr = String::from_utf8(refused_piped.stderr).unwrap();
    assert!(piped_stderr.contains("--yes"), "{piped_stderr}");
    assert!(!piped_stderr.contains("example.com"), "{piped_stderr}");
    let client = client(test_database.url()).await;
    let select = "SELECT deactivated_at IS NOT NULL FROM admin_users";
    assert!(!client.query_one(select, &[]).await.unwrap().get::<_, bool>(0));

    let deactivated = run_command_args(
        name,
        &["deactivate", "--yes"],
        test_database.url(),
        KEYS,
        "Admin@Example.com\n",
    )
    .await;

    assert_eq!(String::from_utf8(deactivated.stderr).unwrap(), "");
    assert!(deactivated.status.success(), "{:?}", deactivated.status);
    let stdout = String::from_utf8(deactivated.stdout).unwrap();
    assert_eq!(stdout, "deactivated, and every session of the admin ended\n");
    assert!(client.query_one(select, &[]).await.unwrap().get::<_, bool>(0));

    for (stdin, said) in [
        ("admin@example.com\n", "the admin of that email is deactivated already"),
        ("other@example.com\n", "no admin has that email"),
        ("", "admin deactivate: read no email from stdin"),
    ] {
        let refused =
            run_command_args(name, &["deactivate", "--yes"], test_database.url(), KEYS, stdin)
                .await;

        assert_eq!(refused.status.code(), Some(1), "{stdin:?}");
        assert_eq!(String::from_utf8(refused.stdout).unwrap(), "", "{stdin:?}");
        let stderr = String::from_utf8(refused.stderr).unwrap();
        assert!(stderr.contains(said), "{stdin:?}: {stderr}");
        assert!(!stderr.contains("example.com"), "{stdin:?}: {stderr}");
    }
}

#[tokio::test]
async fn admin_remove_passkeys_clears_the_admin_s_live_passkeys_on_this_host() {
    let test_database = database::testing::test_database().await;
    let name = "admin_remove_passkeys_clears";
    let made = run(name, test_database.url(), KEYS, "admin@example.com\n").await;
    assert!(made.status.success(), "{made:?}");
    let client = client(test_database.url()).await;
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

    let refused_piped =
        run_command(name, "remove-passkeys", test_database.url(), KEYS, "Admin@Example.com\n")
            .await;
    assert_eq!(refused_piped.status.code(), Some(1));
    assert_eq!(String::from_utf8(refused_piped.stdout).unwrap(), "");
    let piped_stderr = String::from_utf8(refused_piped.stderr).unwrap();
    assert!(piped_stderr.contains("--yes"), "{piped_stderr}");
    assert!(!piped_stderr.contains("example.com"), "{piped_stderr}");
    let select = "SELECT removed_on_host IS NOT NULL AND credential_id IS NULL
                  FROM admin_user_passkeys";
    assert!(!client.query_one(select, &[]).await.unwrap().get::<_, bool>(0));

    let removed = run_command_args(
        name,
        &["remove-passkeys", "--yes"],
        test_database.url(),
        KEYS,
        "Admin@Example.com\n",
    )
    .await;

    assert_eq!(String::from_utf8(removed.stderr).unwrap(), "");
    assert!(removed.status.success(), "{:?}", removed.status);
    let stdout = String::from_utf8(removed.stdout).unwrap();
    assert_eq!(stdout, "removed 1 passkeys, and the admin's session ended\n");
    assert!(client.query_one(select, &[]).await.unwrap().get::<_, bool>(0));
    for (stdin, said) in [
        ("admin@example.com\n", "the admin of that email has no live passkey"),
        ("other@example.com\n", "no admin has that email"),
        ("", "admin remove-passkeys: read no email from stdin"),
    ] {
        let refused =
            run_command_args(name, &["remove-passkeys", "--yes"], test_database.url(), KEYS, stdin)
                .await;

        assert_eq!(refused.status.code(), Some(1), "{stdin:?}");
        assert_eq!(String::from_utf8(refused.stdout).unwrap(), "", "{stdin:?}");
        let stderr = String::from_utf8(refused.stderr).unwrap();
        assert!(stderr.contains(said), "{stdin:?}: {stderr}");
        assert!(!stderr.contains("example.com"), "{stdin:?}: {stderr}");
    }
}

#[tokio::test]
async fn admin_sync_permissions_grants_missing_permissions_on_this_host() {
    let test_database = database::testing::test_database().await;
    let name = "admin_sync_permissions_grants";
    let made = run(name, test_database.url(), KEYS, "admin@example.com\n").await;
    assert!(made.status.success(), "{made:?}");

    let refused_piped =
        run_command(name, "sync-permissions", test_database.url(), KEYS, "Admin@Example.com\n")
            .await;
    assert_eq!(refused_piped.status.code(), Some(1));
    assert_eq!(String::from_utf8(refused_piped.stdout).unwrap(), "");
    let piped_stderr = String::from_utf8(refused_piped.stderr).unwrap();
    assert!(piped_stderr.contains("--yes"), "{piped_stderr}");
    assert!(!piped_stderr.contains("example.com"), "{piped_stderr}");

    let client = client(test_database.url()).await;
    let select = "SELECT method::text FROM admin_user_permissions";
    let grant: String = client.query_one(select, &[]).await.unwrap().get(0);
    assert_eq!(grant, "/serialmint.admin.v1.AdminService/GrantPermission");

    let synced = run_command_args(
        name,
        &["sync-permissions", "--yes"],
        test_database.url(),
        KEYS,
        "Admin@Example.com\n",
    )
    .await;

    assert_eq!(String::from_utf8(synced.stderr).unwrap(), "");
    assert!(synced.status.success(), "{:?}", synced.status);
    let stdout = String::from_utf8(synced.stdout).unwrap();
    assert!(stdout.contains("public id: "), "{stdout}");
    assert!(stdout.contains("ListAdmins"), "{stdout}");

    let rerun = run_command_args(
        name,
        &["sync-permissions", "--yes"],
        test_database.url(),
        KEYS,
        "admin@example.com\n",
    )
    .await;
    assert_eq!(String::from_utf8(rerun.stderr).unwrap(), "");
    assert!(rerun.status.success(), "{:?}", rerun.status);
    let rerun_stdout = String::from_utf8(rerun.stdout).unwrap();
    assert!(rerun_stdout.contains("granted: nothing\n"), "{rerun_stdout}");

    for (stdin, said) in [
        ("other@example.com\n", "no admin has that email"),
        ("", "admin sync-permissions: read no email from stdin"),
    ] {
        let refused = run_command_args(
            name,
            &["sync-permissions", "--yes"],
            test_database.url(),
            KEYS,
            stdin,
        )
        .await;

        assert_eq!(refused.status.code(), Some(1), "{stdin:?}");
        assert_eq!(String::from_utf8(refused.stdout).unwrap(), "", "{stdin:?}");
        let stderr = String::from_utf8(refused.stderr).unwrap();
        assert!(stderr.contains(said), "{stdin:?}: {stderr}");
        assert!(!stderr.contains("example.com"), "{stdin:?}: {stderr}");
    }
}

fn open_pty() -> (std::fs::File, std::fs::File) {
    use std::os::unix::ffi::OsStrExt as _;

    let master =
        rustix::pty::openpt(rustix::pty::OpenptFlags::RDWR | rustix::pty::OpenptFlags::NOCTTY)
            .unwrap();
    rustix::pty::grantpt(&master).unwrap();
    rustix::pty::unlockpt(&master).unwrap();
    let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
    let slave = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(std::ffi::OsStr::from_bytes(name.to_bytes()))
        .unwrap();
    (master.into(), slave)
}

#[tokio::test]
async fn local_confirmation_keeps_the_email_out_of_redirected_stderr() {
    use std::io::Write as _;

    let directory = crate::directory("tty_redirected_stderr");
    let (mut master, slave) = open_pty();
    master.write_all(b"admin@example.com\nno\n").unwrap();
    let output =
        crate::binary(&directory, &[("DATABASE_URL", crate::NO_DATABASE), crate::BLIND_INDEX])
            .args(["admin", "deactivate"])
            .stdin(slave)
            .output()
            .await
            .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("--yes"), "{stderr}");
    assert!(!stderr.contains("example.com"), "{stderr}");
}

#[tokio::test]
async fn local_admin_commands_ask_for_the_email_on_a_terminal() {
    let directory = crate::directory("tty_local_admin_email");
    let env = [
        ("DATABASE_URL", crate::NO_DATABASE),
        crate::SENSITIVE,
        crate::REGULAR,
        crate::TOTP,
        crate::ADMIN_LOG,
        crate::BLIND_INDEX,
    ];
    for (args, name) in [
        (&["create"][..], "admin create"),
        (&["create", "--solo"], "admin create --solo"),
        (&["deactivate"], "admin deactivate"),
        (&["remove-passkeys", "--yes"], "admin remove-passkeys"),
        (&["sync-permissions"], "admin sync-permissions"),
    ] {
        let mut command = crate::binary(&directory, &env);
        command.arg("admin").args(args);
        let (status, stdout, shown) = on_a_terminal(command, "\n").await;

        assert_eq!(status.code(), Some(1), "{args:?}");
        assert_eq!(stdout, "", "{args:?}");
        let asked = format!("Admin email: {name}: read no email from stdin");
        assert!(shown.starts_with(&asked), "{args:?}: {shown}");
    }
}

#[tokio::test]
async fn tty_sign_in_hides_secrets_and_remains_interruptible_until_the_reply() {
    use std::io::Write as _;
    use tokio::io::AsyncReadExt as _;

    let directory = crate::directory("tty_sign_in");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    for (after_prompts, signal) in [
        (false, rustix::process::Signal::INT),
        (false, rustix::process::Signal::TERM),
        (true, rustix::process::Signal::INT),
    ] {
        let (mut master, slave) = open_pty();
        let modes = || rustix::termios::tcgetattr(&slave).unwrap().local_modes;
        let original = modes();
        assert!(original.contains(rustix::termios::LocalModes::ECHO));
        let mut child = crate::binary(&directory, &[])
            .args(["admin", "--endpoint", &endpoint, "--session-file", "token"])
            .args(["sign-in", "admin@example.com"])
            .stdin(slave.try_clone().unwrap())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stderr = child.stderr.take().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (_connection, _) = listener.accept().await.unwrap();
            for prompt in ["Password: ", "\nTOTP or recovery code (leave blank if not enrolled): "]
            {
                let mut bytes = vec![0; prompt.len()];
                stderr.read_exact(&mut bytes).await.unwrap();
                assert_eq!(bytes, prompt.as_bytes());
                assert_eq!(modes(), original - rustix::termios::LocalModes::ECHO);
                if !after_prompts {
                    master.write_all(b"partial").unwrap();
                    break;
                }
                master.write_all(b"123456\n").unwrap();
            }
            if after_prompts {
                assert_eq!(stderr.read_u8().await.unwrap(), b'\n');
                assert_eq!(modes(), original);
            }
            let pid =
                rustix::process::Pid::from_raw(child.id().unwrap().try_into().unwrap()).unwrap();
            rustix::process::kill_process(pid, signal).unwrap();
            let output = child.wait_with_output().await.unwrap();
            assert_eq!(output.status.code(), Some(1));
            assert_eq!(output.stdout, b"");
            let mut tail = String::new();
            stderr.take(128).read_to_string(&mut tail).await.unwrap();
            assert_eq!(tail, "\ninterrupted\n");
            assert_eq!(modes(), original);
            assert!(!directory.join("token").exists());
            master.write_all(b"next\n").unwrap();
            let mut next = [0; 5];
            std::io::Read::read_exact(&mut &slave, &mut next).unwrap();
            assert_eq!(&next, b"next\n");
        })
        .await
        .unwrap();
    }
}

async fn on_a_terminal(
    mut command: tokio::process::Command,
    reply: &str,
) -> (std::process::ExitStatus, String, String) {
    use std::io::Write as _;

    let (mut master, slave) = open_pty();
    let mut modes = rustix::termios::tcgetattr(&slave).unwrap();
    modes.local_modes.remove(rustix::termios::LocalModes::ECHO);
    rustix::termios::tcsetattr(&slave, rustix::termios::OptionalActions::Now, &modes).unwrap();
    master.write_all(reply.as_bytes()).unwrap();
    command
        .stdin(slave.try_clone().unwrap())
        .stdout(std::process::Stdio::piped())
        .stderr(slave.try_clone().unwrap());
    let child = command.spawn().unwrap();
    drop(command);
    let output =
        tokio::time::timeout(crate::WAIT_MAX, child.wait_with_output()).await.unwrap().unwrap();
    (&slave).write_all(b"\x04").unwrap();
    let mut shown = Vec::new();
    let mut byte = [0];
    loop {
        std::io::Read::read_exact(&mut master, &mut byte).unwrap();
        if byte == *b"\x04" {
            break;
        }
        shown.extend(byte);
    }
    drop(slave);
    (output.status, String::from_utf8(output.stdout).unwrap(), String::from_utf8(shown).unwrap())
}

struct AdminCli {
    directory: std::path::PathBuf,
    endpoint: String,
}

impl AdminCli {
    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut command = crate::binary(&self.directory, &[]);
        command
            .args(["admin", "--endpoint", &self.endpoint, "--session-file", "token"])
            .args(args)
            .stdout(std::process::Stdio::piped());
        command
    }

    async fn piped(&self, args: &[&str], stdin: &str) -> std::process::Output {
        let mut child = self
            .command(args)
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(stdin.as_bytes()).await.unwrap();
        drop(input);
        tokio::time::timeout(crate::WAIT_MAX, child.wait_with_output()).await.unwrap().unwrap()
    }

    async fn on_a_terminal(
        &self,
        args: &[&str],
        reply: &str,
    ) -> (std::process::ExitStatus, String, String) {
        on_a_terminal(self.command(args), reply).await
    }

    async fn disabled(&self) -> (bool, bool) {
        let output = self.piped(&["controls", "get", "--json"], "").await;
        assert!(output.status.success(), "{output:?}");
        disabled_in(&output.stdout)
    }
}

fn disabled_in(json: &[u8]) -> (bool, bool) {
    let controls: serde_json::Value = serde_json::from_slice(json).unwrap();
    (controls["mint_disabled"].as_bool().unwrap(), controls["melt_disabled"].as_bool().unwrap())
}

async fn solo_admin(
    name: &str,
    database_url: &str,
    environment: &[(&str, &str)],
) -> (crate::booted::Booted, AdminCli, String) {
    let made =
        run_command_args(name, &["create", "--solo"], database_url, KEYS, "admin@example.com\n")
            .await;
    assert!(made.status.success(), "{made:?}");
    let made = String::from_utf8(made.stdout).unwrap();
    let password = shown(&made, "password").to_owned();
    let booted = crate::booted::Booted::start(name, database_url, environment).await;
    let cli = AdminCli {
        directory: crate::directory(&format!("{name}_cli")),
        endpoint: booted.admin_address.to_string(),
    };
    let signed_in = cli.piped(&["sign-in", "admin@example.com"], &format!("{password}\n\n")).await;
    assert!(signed_in.status.success(), "{signed_in:?}");
    (booted, cli, password)
}

#[tokio::test]
async fn crons_disable_asks_on_a_terminal_and_needs_yes_without_one() {
    let test_database = database::testing::test_database().await;
    let (booted, cli, password) = solo_admin("crons_disable_asks", test_database.url(), &[]).await;
    let new_password = "correct horse battery staple 42!";
    let change = format!("{password}\n{new_password}\n{new_password}\n\n");
    let changed = cli.piped(&["change-password"], &change).await;
    assert!(changed.status.success(), "{changed:?}");
    let disable = ["crons", "disable", "settle-pending-melts", "--json"];
    let expected = serde_json::json!({ "key": "settle-pending-melts", "enabled": false });

    let refused = cli.piped(&disable, "").await;
    let (_master, slave) = open_pty();
    let redirected = cli
        .command(&disable)
        .stdin(slave)
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .unwrap();
    for output in [refused, redirected] {
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout, b"");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("pass --yes for non-interactive use"), "{stderr}");
        assert!(!stderr.contains("Type yes"), "{stderr}");
    }

    let (status, stdout, shown) = cli.on_a_terminal(&disable, "yes\n").await;
    assert!(status.success(), "{shown}");
    assert!(shown.contains("Type yes to confirm"), "{shown}");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&stdout).unwrap(), expected);

    let confirmed = cli.piped(&[&disable[..], &["--yes"]].concat(), "").await;
    assert!(confirmed.status.success(), "{confirmed:?}");
    assert_eq!(confirmed.stderr, b"");
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&confirmed.stdout).unwrap(), expected);

    booted.terminate().await.well();
}

#[tokio::test]
async fn controls_show_the_motd_wallets_see_and_doctor_warns_while_stopped() {
    let test_database = database::testing::test_database().await;
    let lnd = crate::lnd::MockLnd::start(crate::LND_MACAROON.1).await;
    let environment = [
        ("LND_ENDPOINT", lnd.endpoint()),
        ("LND_TLS_CERT", lnd.tls_cert_base64()),
        ("MINT_MOTD", "Welcome"),
    ];
    let (booted, cli, password) =
        solo_admin("controls_effective_motd", test_database.url(), &environment).await;
    let new_password = "correct horse battery staple 42!";
    let change = format!("{password}\n{new_password}\n{new_password}\n\n");
    let changed = cli.piped(&["change-password"], &change).await;
    assert!(changed.status.success(), "{changed:?}");
    let proof = format!("{new_password}\n\n");
    let doctor = async |format: &[&str]| {
        let mut command =
            crate::booted::command("controls_doctor", test_database.url(), Some(&lnd), &[]);
        let output = command.arg("doctor").args(format).output();
        let output = tokio::time::timeout(crate::WAIT_MAX, output).await.unwrap().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };

    let from_environment = "motd: <none>\neffective_motd: Welcome (from MINT_MOTD)\n";
    let enabled = ("pass", "minting and melting are enabled");
    let stop = ["controls", "set", "--mint-disabled", "true", "--motd", "Paused", "--yes"];
    let resume = ["controls", "set", "--mint-disabled", "false", "--clear-motd"];
    for (set, motd, effective, text, (status, detail)) in [
        (None, None, "Welcome", from_environment, enabled),
        (
            Some(&stop[..]),
            Some("Paused"),
            "Paused",
            "motd: Paused\neffective_motd: Paused\n",
            ("warn", "active circuit breakers: mint_disabled"),
        ),
        (Some(&resume[..]), None, "Welcome", from_environment, enabled),
    ] {
        let mut reports = Vec::new();
        if let Some(set) = set {
            let shown = cli.piped(set, &proof).await;
            assert!(shown.status.success(), "{shown:?}");
            let shown = String::from_utf8(shown.stdout).unwrap();
            assert!(shown.contains(text), "{shown}");
            reports.push(cli.piped(&[set, &["--json"]].concat(), &proof).await);
        }
        let shown = cli.piped(&["controls", "get"], "").await;
        let shown = String::from_utf8(shown.stdout).unwrap();
        assert!(shown.contains(text), "{shown}");
        reports.push(cli.piped(&["controls", "get", "--json"], "").await);
        for report in reports {
            assert!(report.status.success(), "{report:?}");
            let report: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
            assert_eq!(report["motd"], serde_json::json!(motd));
            assert_eq!(report["effective_motd"], effective);
        }

        let info = crate::booted::rest(booted.rest_address, "GET", "/v1/info", &[], "").await;
        assert!(info.contains(&format!("\"motd\":\"{effective}\"")), "{info}");

        let report: serde_json::Value = serde_json::from_str(&doctor(&["--json"]).await).unwrap();
        assert_eq!(report["ok"], true, "{report}");
        let mut checks = report["checks"].as_array().unwrap().iter();
        let check = checks.find(|check| check["name"] == "operational_controls").unwrap();
        assert_eq!(check["status"], status, "{check}");
        assert_eq!(check["detail"], detail, "{check}");
        let line = format!("[{}] operational_controls: {detail}\n", status.to_uppercase());
        let shown = doctor(&[]).await;
        assert!(shown.contains(&line), "{shown}");
    }

    booted.terminate().await.well();
}

#[tokio::test]
async fn controls_set_asks_before_it_stops_minting_or_melting() {
    let test_database = database::testing::test_database().await;
    let (booted, cli, password) = solo_admin("controls_set_asks", test_database.url(), &[]).await;
    let new_password = "correct horse battery staple 42!";
    let stop_both = ["controls", "set", "--mint-disabled", "true", "--melt-disabled", "true"];
    let early = cli.piped(&stop_both, "").await;
    assert_eq!(early.status.code(), Some(1));
    let stderr = String::from_utf8(early.stderr).unwrap();
    assert!(stderr.contains("run `serialmint admin change-password`"), "{stderr}");
    let change = format!("{password}\n{new_password}\n{new_password}\n\n");
    let changed = cli.piped(&["change-password"], &change).await;
    assert!(changed.status.success(), "{changed:?}");

    let stop_both_json = [&stop_both[..], &["--json"]].concat();
    let stop_both_yes = [&stop_both_json[..], &["--yes"]].concat();
    let resume = ["controls", "set", "--mint-disabled", "false", "--melt-disabled", "false"];
    let proof = format!("{new_password}\n\n");
    let confirmed = format!("yes\n{proof}");

    let refused = cli.piped(&stop_both_json, "yes\n").await;
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(refused.stdout, b"");
    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert!(stderr.contains("would stop minting"), "{stderr}");
    assert!(stderr.contains("pass --yes"), "{stderr}");
    assert_eq!(cli.disabled().await, (false, false));

    let (mut master, slave) = open_pty();
    std::io::Write::write_all(&mut master, b"yes\n").unwrap();
    let redirected = cli
        .command(&stop_both)
        .stdin(slave)
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .unwrap();
    assert_eq!(redirected.status.code(), Some(1));
    let stderr = String::from_utf8(redirected.stderr).unwrap();
    assert!(stderr.contains("pass --yes"), "{stderr}");
    assert_eq!(cli.disabled().await, (false, false));

    let question = format!(
        "Requested changes at http://{}/\r\n  mint_disabled: true\r\n  melt_disabled: true\r\n\
         This will immediately stop minting (new mint quotes) and melting (new melt quotes and \
         new melts) for the whole mint. Type yes to confirm: ",
        cli.endpoint,
    );
    for reply in ["no\n", "\n", "y\n", "YES\n"] {
        let (status, stdout, shown) = cli.on_a_terminal(&stop_both_json, reply).await;
        assert_eq!(status.code(), Some(1), "{reply:?}: {shown}");
        assert_eq!(stdout, "", "{reply:?}");
        assert_eq!(
            shown,
            format!("{question}controls set: aborted; nothing was changed\r\n"),
            "{reply:?}"
        );
        assert_eq!(cli.disabled().await, (false, false), "{reply:?}");
    }

    let (status, stdout, shown) = cli.on_a_terminal(&stop_both_json, &confirmed).await;
    assert!(status.success(), "{shown}");
    assert!(shown.starts_with(&question), "{shown}");
    assert_eq!(disabled_in(stdout.as_bytes()), (true, true));
    assert_eq!(cli.disabled().await, (true, true));

    for (args, expected) in [
        (&stop_both[..], (true, true)),
        (&["controls", "set", "--motd", "Paused"][..], (true, true)),
        (&resume[..], (false, false)),
        (&["controls", "set", "--clear-motd"][..], (false, false)),
        (&stop_both_yes[..], (true, true)),
        (&resume[..], (false, false)),
    ] {
        let output = cli.piped(args, &proof).await;
        assert!(output.status.success(), "{args:?}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr, "Password: TOTP or recovery code (leave blank if not enrolled): ",
            "{args:?}"
        );
        assert_eq!(cli.disabled().await, expected, "{args:?}");
    }

    let unproven = cli.piped(&stop_both_yes, "not the password\n\n").await;
    assert_eq!(unproven.status.code(), Some(1));
    assert_eq!(unproven.stdout, b"");
    assert_eq!(cli.disabled().await, (false, false));

    let look = client(test_database.url()).await;
    let revoked = look
        .execute(
            "UPDATE admin_user_permissions
             SET revoked_at = now(), revoked_by_admin_user_id = admin_user_id
             WHERE method::text LIKE '%/GetControls'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(revoked, 1);
    let unread = cli.piped(&stop_both, "").await;
    assert_eq!(unread.status.code(), Some(1));
    let stderr = String::from_utf8(unread.stderr).unwrap();
    assert!(stderr.contains("missing permission GetControls"), "{stderr}");
    assert!(stderr.contains("permissions grant <public_id> GetControls"), "{stderr}");
    assert!(stderr.contains("pass --yes"), "{stderr}");
    let (status, _, shown) = cli.on_a_terminal(&stop_both, &confirmed).await;
    assert!(status.success(), "{shown}");
    assert!(shown.contains("may already be stopped"), "{shown}");

    std::fs::write(cli.directory.join("token"), "not-a-session").unwrap();
    let signed_out = cli.piped(&stop_both, "").await;
    assert_eq!(signed_out.status.code(), Some(1));
    let stderr = String::from_utf8(signed_out.stderr).unwrap();
    assert!(!stderr.contains("--yes"), "{stderr}");

    booted.terminate().await.well();
}
