# serialmint

[![Build status][build-badge]][build-commits]

[build-badge]: https://garimpo-hooks.lorenzo.sh/badges/serialmint.svg
[build-commits]: https://github.com/lorenzolfm/serialmint/commits/main

`serialmint` is a Bolt11 Cashu mint backed by PostgreSQL and LND.

## Quickstart (Single-Node Deployment)

### Prerequisites

- PostgreSQL 18 (with `max_connections` sized for your pod count; see
  [Single-Node Database Sizing](#single-node-database-sizing)). Connect to the primary with a
  role that can write to the mint tables and holds schema `CREATE` privilege when tables are
  missing and migrations are pending. Keep `max_pred_locks_per_transaction` at its default of
  `64` or higher.
- An LND node synced to its chain and reachable over HTTPS gRPC, with its TLS certificate
  (`tls.cert`) and a macaroon with `info:read`, `invoices:read`, `invoices:write`,
  `offchain:read` and `offchain:write`.
  The same macaroon must also authorize the startup permission check. Grant
  `uri:/lnrpc.Lightning/CheckMacaroonPermissions` for just that RPC. The broader
  `macaroon:read` permission also works.
  For solvency checks, grant `uri:/lnrpc.Lightning/WalletBalance` or `onchain:read`.
  Run `serialmint doctor` before upgrading to verify wallet access. A missing grant fails
  the check and the solvency cron. It does not prevent the server from starting.
  With a separate `LND_PAY_MACAROON`, this macaroon doesn't need `offchain:write`; see
  [Separate Paying Macaroon](#separate-paying-macaroon).
- Either the `serialmint` binary (built via `cargo build --release` or `nix build .#default`)
  or the OCI image.

### Configuration Precedence

`serialmint` loads configuration from three layers in order of precedence:

```text
process environment  >  .env.override  >  .env
```

- `.env` provides local development defaults.
- `.env.override` overrides keys in `.env` and may also define keys absent from `.env` (such as
  `DATABASE_URL`).
- Process environment variables override both files.
- All three sources reject the public development keys shipped in `.env`, even when a key is
  assigned to a different setting. Only use `ALLOW_TRACKED_DEV_KEYS=true` for isolated local
  development with disposable data. The default is `false`.

#### Quoting Values

In `.env` and `.env.override`, a value is written in one of three ways:

| Form | Example | Rules |
| --- | --- | --- |
| Plain | `MINT_NAME=Example` | No whitespace, `'`, `"`, `#`, `$` or `\`. |
| Single quotes | `MINT_MOTD='Fees: $0'` | Kept exactly as written. Can't hold a `'`. |
| Double quotes | `MINT_NAME="Alice's Mint"` | Write `"`, `\` and `$` as `\"`, `\\` and `\$`. |

In double quotes, `\n` is a line break, and any other escape is an error. Variables are never
expanded, a value stays on one line, and no comment can follow it. Every command that reads these
files names all their malformed lines at once.

### Generate Secrets and Boot

Create a `.env.override` file next to the tracked `.env` (when running without `.env`, such as the
OCI image or a standalone binary, also set any required network, WebAuthn, and lifecycle variables
not already provided by the image).

> **Warning:** If `.env.override` already exists, skip this command and edit the file in place.
> Overwriting the six custody secrets (`MINT_SEED`, the four `CIPHER_KEY_*` values, and
> `BLIND_INDEX_KEY`) without a backup makes encrypted records unreadable and existing ecash
> unredeemable. Startup then fails, because the database pins the cipher and blind-index keys
> (`key_checks_fixed`) and records the keysets derived from `MINT_SEED`. See the
> [disaster recovery runbook](docs/runbooks/disaster-recovery.md) for secret custody and backup
> procedures.

```sh
LND_TLS_CERT_PATH=/path/to/lnd/tls.cert
LND_MACAROON_PATH=/path/to/lnd/mint.macaroon
cat "$LND_TLS_CERT_PATH" "$LND_MACAROON_PATH" > /dev/null &&
(umask 077 && set -C && cat > .env.override <<EOF
DATABASE_URL=postgres://serialmint:change-me@127.0.0.1:5432/serialmint
CIPHER_KEY_SENSITIVE=$(openssl rand -base64 32)
CIPHER_KEY_REGULAR=$(openssl rand -base64 32)
CIPHER_KEY_TOTP=$(openssl rand -base64 32)
CIPHER_KEY_ADMIN_LOG=$(openssl rand -base64 32)
BLIND_INDEX_KEY=$(openssl rand -base64 64 | tr -d '\n')
MINT_SEED=$(openssl rand -base64 64 | tr -d '\n')
LND_ENDPOINT=https://127.0.0.1:10009
LND_TLS_CERT=$(base64 < "$LND_TLS_CERT_PATH" | tr -d '\n')
LND_MACAROON=$(od -An -v -tx1 < "$LND_MACAROON_PATH" | tr -d ' \n')
EOF
)
```

Add other settings, such as `MINT_NAME`, by editing the file afterwards. Inside the command above,
the shell would read each `$` and `\` first. See [Quoting Values](#quoting-values).

Start the mint:

```sh
serialmint
```

On startup, `serialmint` validates all configuration variables at once, checks PostgreSQL
(connection capacity, write privileges and that it is not a read-only replica), runs pending
database migrations, verifies encryption keys and mint keysets, checks LND, and checks the
background cron switches before binding REST, gRPC and admin gRPC sockets. The LND probe checks
the pinned certificate bundle (1 or 2 distinct PEM certificates) and its validity period, requests
at most one invoice, validates the node identity and network, requires `synced_to_chain`, reads
the channel balance and calls `CheckMacaroonPermissions` to verify the required scopes. LND
reports itself unsynced when its best block is over two hours old, so mine a block on an idle
regtest node before starting.

Startup logs a warning and continues for development keys being allowed, a `localhost` relying
party, an `http://` origin, a low `max_pred_locks_per_transaction`, a failed wallet balance probe
or a disabled cron. The first startup with the node binding migration records the connected
LND identity, even on an existing database. Verify the original node and invoice history before
upgrading. See the [disaster recovery runbook](docs/runbooks/disaster-recovery.md) before
switching nodes or restoring lost history.

All eight [background crons](#background-crons) run by default, including on upgrades.
Review your cron switches before starting the first upgraded pod.

## Wallet API

Wallets talk to the mint over REST on `REST_SOCKET`. The mint deals in `sat` over Bolt11 only.

### Endpoints

Each route declares how many database transactions one request may run, and going over that
budget is an error.

| Route | NUT | Transactions | Purpose |
| --- | --- | --- | --- |
| `GET /v1/info` | 06 | 0 | Mint details, limits, supported NUTs and message of the day. |
| `GET /v1/keys` | 01 | 1 | Public keys of the active keyset. |
| `GET /v1/keys/{keyset_id}` | 01 | 1 | Public keys of one keyset, active or not. |
| `GET /v1/keysets` | 02 | 1 | Every keyset with its unit, status and input fee. |
| `POST /v1/mint/quote/bolt11` | 04, 20, 23 | 3 | Ask for an invoice to pay. Rate limited. |
| `GET /v1/mint/quote/bolt11/{quote}` | 04, 23 | 1 | `UNPAID`, `PAID` or `ISSUED`. |
| `POST /v1/mint/bolt11` | 04, 12, 20 | 3 | Sign outputs for a paid quote. |
| `POST /v1/melt/quote/bolt11` | 05, 15, 23 | 1 | Price the payment of an invoice. Rate limited. |
| `GET /v1/melt/quote/bolt11/{quote}` | 05, 23 | 1 | `UNPAID`, `PENDING` or `PAID`. |
| `POST /v1/melt/bolt11` | 05, 08, 12 | 4 | Pay with proofs, return change. Rate limited. |
| `POST /v1/swap` | 03, 12 | 3 | Exchange proofs for new signatures. |
| `POST /v1/checkstate` | 07 | 1 | `UNSPENT`, `PENDING` or `SPENT` for each proof. |
| `POST /v1/restore` | 09, 12 | 1 | Return signatures already made for given outputs. |
| `GET /v1/ws` | 17 | 0 | WebSocket subscriptions to quotes and proof states. |
| `GET /healthz` | | 0 | `204` while the process serves requests. |
| `GET /readyz` | | 0 | `200`, or `503` once shutdown has started. |

Every route except `/healthz` and `/readyz` also counts against the [request rate
limit](#rate-limiting). A request body holds at most 64 KiB, 128 KiB on `/v1/checkstate`, or
512 KiB on the routes that take proofs. Transactions that a WebSocket subscription needs run under
their own budget. A mint or melt is between 1 and 1,000,000 sat unless you change the
[limits](#mint-and-melt-limits), and one request holds at most 100 inputs, outputs or keys to look
up (1,000 keys on `/v1/checkstate`).

### Supported NUTs

| NUT | What it covers here |
| --- | --- |
| 00 | Blind signatures and the token format. |
| 01 | 32 public keys for each keyset, one for each power of two from 1 to 2,147,483,648 sat. |
| 02 | Version 2 keyset IDs and input fees (`input_fee_ppk`). |
| 03 | Swaps that happen completely or not at all. |
| 04 | Minting over Bolt11. |
| 05 | Melting over Bolt11, for invoices with or without an amount. |
| 06 | Mint details. |
| 07 | Proof state lookup. |
| 08 | Unused Lightning fee reserve returned as change. |
| 09 | Wallet restore from stored signatures. |
| 10 | Spending conditions. Unknown kinds are refused. |
| 11 | Locks to one or more public keys, with a locktime and refund keys. |
| 12 | A DLEQ proof on every signature, which a wallet can check offline. |
| 14 | Locks to a hash, with a locktime and refund keys. |
| 15 | Paying part of a Bolt11 invoice alongside other mints. |
| 17 | WebSocket subscriptions. |
| 19 | Safe retries of mint, melt and swap requests. |
| 20 | Mint quotes locked to their owner's public key. |
| 23 | The Bolt11 method for quotes. |

To split a fixed-amount invoice across mints, the invoice must advertise `basic_mpp`.
Include `"options": {"mpp": {"amount": 9501}}`
in the melt quote request for a share of 9,501 msat. The mint quotes 10 sat and reserves fees
on that amount. It asks LND for a route for exactly 9,501 msat and sends one part with the
invoice total and payment secret. The wallet submits the melts together so the recipient can
settle them all. Each mint can have only one pending or paid melt for that payment hash.

Only the `sat` unit and LND are supported.

### How the Mint Protects Its State

- **Isolation.** Every transaction runs `SERIALIZABLE NOT DEFERRABLE`. One that fails to serialize
  is retried, up to 10 attempts in all.
- **Schema.** PostgreSQL domains refuse malformed curve points, keyset IDs and Bolt11 strings. A
  proof can be stored as spent once, an output can be signed once, and each unit has one active
  keyset, all by unique keys in the database.
- **Crate boundaries.** `cashu`, `database`, `features` and `handlers` don't open network
  connections or files. `clippy.toml` bans, `cargo deny` and `ast-grep` rules hold them to that.
  Lightning calls live in the root crate, behind the outbox, the invoice subscriber and the crons.
- **Keys.** `MINT_SEED` derives the 32 key pairs of a keyset in memory, and keys are wiped when
  dropped. Startup stops when a stored keyset ID doesn't match the seed. Four AES-256-GCM keys
  encrypt database fields and admin logs, and `BLIND_INDEX_KEY` makes the lookup tags for
  encrypted fields.
- **Build.** The workspace forbids `unsafe` code and keeps integer overflow checks in release
  builds. The container image runs as user 65532.

## CLI Reference

Run `serialmint --help`, `serialmint --version`, or `<subcommand> --help` without setting any
environment variables:

```sh
serialmint --help
serialmint --version
serialmint doctor --help
serialmint admin --help
serialmint admin create --help
serialmint admin deactivate --help
serialmint admin remove-passkeys --help
serialmint admin sync-permissions --help
serialmint admin list --help
serialmint admin keysets --help
serialmint admin keysets rotate --help
serialmint admin logs --help
```

Every local and remote `admin` subcommand (and nested action) accepts `-h` or `--help`.

### Direct-Database Subcommands

| Command | Stdin | Required Environment Variables |
| --- | --- | --- |
| `serialmint` | None | Full server configuration (see below) |
| `serialmint admin create [--solo]` | Email | `DATABASE_URL`, `BLIND_INDEX_KEY`, `CIPHER_KEY_*` |
| `serialmint admin deactivate [--yes]` | Email | `DATABASE_URL`, `BLIND_INDEX_KEY` |
| `serialmint admin remove-passkeys [--yes]` | Email | `DATABASE_URL`, `BLIND_INDEX_KEY` |
| `serialmint admin sync-permissions [--yes]` | Email | `DATABASE_URL`, `BLIND_INDEX_KEY` |

Direct-database admin commands work on Linux and macOS. They need no mint seed, LND settings,
socket bindings, or telemetry settings. They check `BLIND_INDEX_KEY` against the record in
`key_checks` before looking up an email. If that record is absent, only `admin create` can
initialize it among these commands.

To bootstrap an admin with every permission, use `--solo` only when no active admin holds
`GrantPermission`. Save the generated password when the command prints it.

```sh
printf 'admin@example.com\n' | serialmint admin create --solo
```

All four commands show an `Admin email:` prompt on stderr when stdin and stderr are terminals.
Otherwise they read the email without a prompt. The line can end in LF or CRLF.

For an existing account, choose the command that matches the task. Both `remove-passkeys`
and `deactivate` end active sessions. These commands and `sync-permissions` display the target
email and prompt for `yes` when stdin and stderr are terminals. If either is redirected, pass
`--yes` to skip confirmation and keep the email out of logs. See
[admin permission recovery](#admin-permission-recovery) before using `sync-permissions`.

### Deployment checks

Run `serialmint doctor` with the server's settings. Add `--json` for the overall `ok` and `status`
fields and a `checks` array with each check's name, status (`pass`, `warn`, `fail` or `skip`) and
detail. The command checks configuration (`environment`), cron and outbox registrations and cron
switches (`cron_and_outbox`), PostgreSQL TLS posture, what `sslmode=prefer` negotiated and custom
CA dates (`postgres_tls`), PostgreSQL capacity, recovery state and write privileges
(`postgres_capacity`), pending migrations (`migrations`), stored keys and keysets
(`encryption_keys`), the mint and melt circuit breakers (`operational_controls`), pinned LND
certificate dates (`lnd_tls_certificate`), LND access and chain sync, and the stored node identity
(`lnd_probe`). It opens no listeners, runs no migrations, writes no keys and creates no invoices or
payments.

On a migrated database with an empty `lightning_cursor` and no unpaid mint quotes, startup seeds
the cursor from LND's newest settled invoice, if there is one. `lnd_probe` runs the same discovery
without writing the cursor, and fails when the discovery fails, because startup would stop there
too.

A failed check returns exit code 1. Pending migrations fail the `migrations` check even on a new
database. While they are pending, `cron_and_outbox` warns that cron switch checks wait for
migrations, `encryption_keys` warns that stored key checks wait for migrations, and
`operational_controls` and `lnd_probe` warn that the circuit breaker checks and node identity
binding wait for them. If mint tables are also missing, `postgres_capacity` warns that their
write-privilege checks are skipped, or fails when the role lacks the schema `CREATE` privilege
needed to create them.

A check that can't run reports `skip`, and its detail says what blocked it: an invalid setting,
which fails `environment`, or an unreachable database, which fails `migrations`. A skip says
nothing about what the check would have found, so fix the failure and run the command again.

A warning alone returns 0. Warnings include development keys being allowed, a `localhost` relying
party, an `http://` origin, an unset `MINT_LIABILITIES_MAX`, `postgres_tls` allowing plaintext
(`sslmode=prefer` or `sslmode=disable`) on a remote host or a `DATABASE_TLS_CERT` expiring within
30 days, `max_pred_locks_per_transaction` below 64, a disabled cron, minting or melting stopped by
a circuit breaker (`operational_controls`), missing initial key records on a migrated database, an
unbound LND node, a pinned LND certificate expiring within 30 days, and a stale expired
certificate remaining pinned alongside a valid one in `lnd_tls_certificate`.

### Admin permission recovery

Use `serialmint admin sync-permissions` on the host only for an active admin who should
have **every permission**. It reads the email from stdin and needs `DATABASE_URL` and
`BLIND_INDEX_KEY`. Each missing permission gets a permanent grant, including permissions
previously revoked or expired. Existing grants keep their expiry. The command prints the
public id and newly granted methods. A repeat with nothing missing prints `granted: nothing`.

Admins cannot revoke their own permissions. Ask another admin with `RevokePermission` to
revoke a grant. In permission history, `at_creation` means the host granted access at the
account's creation timestamp. Other host grants appear as `host`.

On a signed-in session, `serialmint admin whoami` shows the public id even before the first
password change. If it prints `password_must_change: true`, run `serialmint admin change-password`.
With `ListAdmins`, run `serialmint admin list` to see up to 100 admins and their email addresses.
Add `--active-only` to omit deactivated accounts. Pass the printed `next_after` value to
`--after` on the next call and keep the same filter.

An admin made before a release added a method doesn't hold its permission. Run
`serialmint admin sync-permissions` for them, or have another admin grant it. So an admin made
before the [MCP server](#mcp-server) needs that for `CreateMcpToken`, `ListMcpTokens`,
`RevokeMcpToken` and `ListMcpCalls`.

Upgrade all servers before granting `ListAdmins` or running recovery. Older servers cannot
decode that permission in grant history. Once the database contains a `ListAdmins` grant,
even a revoked one, the previous permission constraint cannot be restored without losing
history. Keep the expanded schema and roll forward. The same holds for the MCP token and call
permissions.

### gRPC Operator Subcommands

The mint listens for plaintext gRPC on `ADMIN_GRPC_SOCKET`. For remote access, use an
`https://` endpoint on a trusted TLS proxy that supports gRPC, or an encrypted tunnel.
Keep the plaintext connection to the mint private.

| Subcommand | Usage |
| --- | --- |
| `sign-in` | `serialmint admin sign-in <email>` |
| `sign-out` | `serialmint admin sign-out` |
| `change-password` | `serialmint admin change-password` |
| `whoami` | `serialmint admin whoami` |
| `list` | `serialmint admin list [--after <id>] [--active-only]` |
| `totp` | `serialmint admin totp <enrol\|confirm\|remove>` |
| `permissions` | `serialmint admin permissions <list\|grant\|revoke\|methods> ...` |
| `mcp-tokens` | `serialmint admin mcp-tokens <list\|create <name>\|revoke <public_id>> ...` |
| `mcp-calls` | `serialmint admin mcp-calls list [--token-id <id>] [--tool <name>] ...` |
| `crons` | `serialmint admin crons <list\|enable <key>\|disable <key> [--yes]>` |
| `keysets` | `serialmint admin keysets <list\|rotate --input-fee <ppk> [--unit sat] ...>` |
| `logs` | `serialmint admin logs list [--before <id>\|--after <id>] [--order <asc\|desc>] ...` |
| `melts` | `serialmint admin melts <list-pending\|reconcile> ...` |
| `messages` | `serialmint admin messages <list-dead\|revive <id>\|dismiss <id> --reason <text>>` |
| `solvency` | `serialmint admin solvency` |
| `activity` | `serialmint admin activity` |
| `controls` | `serialmint admin controls <get\|set [--mint-disabled <true\|false>] ...>` |

`admin permissions grant` and `revoke` accept either a short RPC name (such as `ListKeysets`) or a
full gRPC path (`/serialmint.admin.v1.AdminService/ListKeysets`). Run
`serialmint admin permissions methods` to list all grantable permission names offline.
`permissions list` marks a grant `retired` when the mint no longer has its RPC. That grant permits
nothing, and nobody can revoke it.

Add `--json` to `whoami`, `list`, `permissions list`, `mcp-tokens list`, `mcp-calls list`,
`crons list`, `keysets list`, `logs list`, `melts list-pending`, `messages list-dead`, `solvency`,
`activity` or `controls get` for structured output. The commands that change something take it too:
`permissions grant` and `revoke`, `mcp-tokens create` and `revoke`, `crons enable` and `disable`,
`keysets rotate`, `melts reconcile`, `messages revive` and `dismiss`, and `controls set`. Prompts
and errors still go to stderr as text.

`mcp-tokens revoke`, `crons disable`, `keysets rotate`, `melts reconcile`, `messages revive` and
`messages dismiss` show the endpoint and the requested changes, then ask you to type `yes` when
stdin and stderr are terminals. If either is redirected, pass `--yes`. `controls set` does the same
when it would stop minting or melting.
`--yes` never skips the password, the second factor or the payment preimage.

```sh
serialmint admin crons disable settle-pending-melts --yes --json | jq .enabled
```

When the server refuses a request, the CLI prints one line with the flag or argument at fault, or
else the kind of error, then the cause and, when it knows one, the next command to run:

```text
<id>: message is still referenced by a pending melt quote; run `serialmint admin melts list-pending`
<public_id>: no active admin has it; run `serialmint admin list`
```

Other gRPC clients can read the same facts from the `google.rpc.ErrorInfo` in the status details.
Its `domain` is `serialmint.admin.v1.AdminService` and its `reason` is a stable code such as
`INVALID_FIELD`, `FORBIDDEN` or `ACTIVE_KEYSET_CHANGED`. Its `metadata` can hold `field` (the
request field's path), `permission` (the full path of the RPC the admin lacks) and
`outbox_addresses` (comma-separated). A wrong password, second factor or passkey has no details.

After `serialmint admin`, global options may appear before, between, or after arguments
to a gRPC subcommand.

- `--endpoint <uri|host:port>` accepts an `http://` or `https://` URI with a hostname, IPv4
  address or bracketed IPv6 address. Omit credentials, paths, queries and fragments.
  Bare `host:port` uses plaintext HTTP. Without this flag, the CLI checks
  `SERIALMINT_ADMIN_ENDPOINT` in the process environment only, then falls back to
  `ADMIN_GRPC_SOCKET` (an IP address and port) from the process environment, `.env.override`, then
  `.env`, rewriting `0.0.0.0` to `127.0.0.1` and `::` to `::1`. Use `https://` for remote servers,
  or a trusted loopback address / encrypted tunnel for plaintext HTTP.
- `--ca-cert <path>` replaces the system trust roots with a PEM CA bundle of up to 1 MiB.
  Without this flag, the CLI checks `SERIALMINT_ADMIN_CA_CERT` in the process environment only,
  otherwise using the system trust roots. Any configured CA bundle requires an `https://` endpoint.
  Setting either variable to an empty value is an error; unset it to use the fallback.
- `--session-file <path>` selects the token file, written with mode `0600` on Unix. Prefix a
  filename starting with a dash with `./`. By default the CLI uses the first non-empty setting
  in this order, with the paths shown below.
  1. `SERIALMINT_ADMIN_SESSION`
  2. `$XDG_RUNTIME_DIR/serialmint-admin.token`
  3. `$HOME/.config/serialmint/admin.token`

Export the `SERIALMINT_ADMIN_*` variables once per shell to avoid repeating flags on each command;
passing `--endpoint`, `--ca-cert`, or `--session-file` overrides the corresponding environment
variable. The token file stores only the token. Use a separate session file for each mint. This
example uses a private CA.

```sh
export SERIALMINT_ADMIN_ENDPOINT=https://mint.example.com:443
export SERIALMINT_ADMIN_CA_CERT=/path/to/ca.pem
export SERIALMINT_ADMIN_SESSION="$HOME/.config/serialmint/mint-example.token"
serialmint admin sign-in admin@example.com
serialmint admin whoami
```

`admin logs list` includes decoded request summaries by default. When a summary is unavailable,
the CLI prints the body size in bytes. Treat the output as sensitive since it can include
email addresses.

Every keyset rotation requires `--input-fee`, including rotations that keep the current fee.
To skip the `ListKeysets` call, pass `--expected-active-keyset-id <id>` with the full active
v2 ID (66 hex digits starting with `01`). The server checks that the ID is still active.
See the [rotation runbook](docs/runbooks/keyset-rotation.md) before rotating.

### Operator Recovery Commands (Admin gRPC)

After signing in (`serialmint admin sign-in <email>`), operators can inspect and recover stuck
melts and dead outbox messages, and stop or resume minting and melting, over the admin gRPC API:

| Command | Purpose |
| --- | --- |
| `serialmint admin melts list-pending` | List pending melts with outbox ID and state. |
| `serialmint admin melts reconcile` | Settle or unlock a verified attempt with step-up. |
| `serialmint admin solvency` | Show liabilities, reserves and ledger anomalies. |
| `serialmint admin messages list-dead` | List dead outbox messages (`--address` filter). |
| `serialmint admin messages revive <id>` | Retry a dead message (type `yes` or pass `--yes`). |
| `serialmint admin messages dismiss <id> --reason <text>` | Delete a message no melt needs. |
| `serialmint admin controls get` | Show the mint and melt switches, limits and MOTD. |
| `serialmint admin controls set --mint-disabled true` | Stop new mint quotes, with step-up. |
| `serialmint admin controls set --melt-disabled true` | Stop new melts and quotes, with step-up. |

`messages dismiss` can't be undone, asks for `yes` as `revive` does, and is refused while a pending
melt still refers to the message. See the [stuck melts runbook](docs/runbooks/stuck-melts.md).
Pass `false` to `controls set` to resume. The [disaster recovery
runbook](docs/runbooks/disaster-recovery.md#planned-snapshot) pauses both for maintenance.

The switches survive a restart. A pod that starts with minting or melting stopped logs the warning
`circuit breakers are active`, with their names in `controls`. A running pod logs
`circuit breaker activated` at `WARN` and `circuit breaker cleared` at `INFO` when a switch
changes. To alert on a forgotten pause, use `serialmint_operational_controls_disabled` under
[Metrics](#metrics).

The `GetSolvency` permission grants access to `admin solvency`. The command and the
`check-solvency` cron use the same calculation.

- Liabilities include outstanding ecash and paid amounts still available to mint. Pending
  melts lock proofs that remain outstanding until settlement. The report shows the payment
  amounts and fee reserves separately to avoid counting them twice.
- Reserves include local channel balances and confirmed wallet funds. The report lists
  pending channel openings (`channel_pending_open`), unsettled payments (`channel_unsettled`),
  timelocked closing channels (`channel_limbo`) and unconfirmed wallet funds separately.
- An uncovered deficit or a keyset with more spent than issued triggers a failed solvency check.
  An anomaly can therefore produce an insolvent status even with a zero deficit. When
  `channel_limbo` covers a liquid deficit with zero ledger anomalies, `admin solvency` reports
  `solvent (limbo-covered; ...)`, sets `ok: true` and `limbo_covered: true` in `--json`, and exits
  0, while `check-solvency` logs a warning and keeps `serialmint_solvency_solvent` at `1`.

PostgreSQL and LND are sampled separately. Recheck a discrepancy after in-flight payments
settle. If LND is unavailable, the command still shows the ledger. If only the wallet call
fails, it also shows the local channel balance. Both cases give an unknown status, as does
a server that predates the expanded report.

`admin solvency` exits 0 when the mint is solvent (including limbo-covered) with no ledger
anomalies. An insolvent or unknown status exits 1 after printing the report. A failed request also
exits 1, but prints only an error on stderr. With `--json`, `ok` is true exactly when the exit
code is 0.

### Admin Methods

Each command calls one method of `serialmint.admin.v1.AdminService`, and an admin needs the
permission of the same name. These are the methods that operate the mint:

| Method | Command | Purpose |
| --- | --- | --- |
| `RotateKeyset` | `keysets rotate` | Start a new keyset, with step-up. |
| `ListKeysets` | `keysets list` | List keysets with their fees and status. |
| `ListPendingMelts` | `melts list-pending` | List melts waiting on Lightning. |
| `ReconcileStuckMelt` | `melts reconcile` | Settle or unlock a verified attempt, with step-up. |
| `ListDeadMessages` | `messages list-dead` | List outbox messages that ran out of attempts. |
| `ReviveMessage` | `messages revive` | Try a dead message again. |
| `DismissMessage` | `messages dismiss` | Drop a dead message, with a reason. |
| `GetSolvency` | `solvency` | Compare what the mint owes with what the node holds. |
| `GetControls` | `controls get` | Show the mint and melt switches and message of the day. |
| `SetControls` | `controls set` | Stop or resume mints and melts, or set the message (step-up). |
| `GetActivity` | `activity` | Show volume per day and error counts. |
| `ListAdminLogs` | `logs list` | Read the record of admin calls. |
| `ListAdmins` | `list` | List admins. |
| `CreateMcpToken` | `mcp-tokens create` | Make a token for an agent, with step-up. |
| `ListMcpTokens` | `mcp-tokens list` | List the MCP tokens of every admin. |
| `RevokeMcpToken` | `mcp-tokens revoke` | Revoke an MCP token of any admin. |
| `ListMcpCalls` | `mcp-calls list` | Read the record of MCP tool calls. |

The other methods cover signing in, passkeys, TOTP, permissions and cron switches. Run
`serialmint admin permissions methods` for every name that can be granted.

### Admin Web Page

`admin/` holds a web page for the same admin API, for people who would rather not use the CLI. It
shows solvency, volume and errors, pending melts, keysets, controls, crons, dead messages, the
admin logs, the admins with their permissions, the MCP tokens, and your own account. Each admin
sees only what their permissions allow, and the server checks every call again.

- Every action asks for confirmation and says what it does. Settling or releasing a melt, rotating
  a keyset, changing the controls, granting or revoking a permission, and making an MCP token also
  need a passkey. Add the first one under Account with your password.
- The page never shows proof secrets or full ecash tokens, and it masks email addresses. It shows
  an authenticator key and its recovery codes once, while you set them up, and an MCP token once,
  when you make it.
- The limits and `MINT_LIABILITIES_MAX` come from the environment, so the page only shows them.
- The session token stays in the browser tab and goes away with it.

The page is static files and one proxy, in its own image, `ghcr.io/lorenzolfm/serialmint-admin`.
It listens on port 8080, answers `/healthz`, and passes `/serialmint.admin.v1.AdminService/` as
gRPC-web to `http://serialmint-admin:50052`, so a service of that name must lead to
`ADMIN_GRPC_SOCKET`. To run it:

- Never give it a public route. Serve it over HTTPS on a private network, such as a tailnet. Let
  only the page, and whatever carries the CLI, reach `ADMIN_GRPC_SOCKET`.
- Set `WEBAUTHN_ORIGIN` to the page's own origin and `WEBAUTHN_RELYING_PARTY_ID` to its host.
  Passkeys work nowhere else, and those made under another ID stop working.
- List the page's network in `TRUSTED_PROXIES`, so that the server sees each browser's address.

To work on it, run `dev admin install` once. Then `dev admin run` serves it on
`http://localhost:5173` against the server at `SERIALMINT_ADMIN_GRPC` (by default
`http://127.0.0.1:50052`), and `dev admin check` runs its checks. For passkeys there, set
`WEBAUTHN_ORIGIN=http://localhost:5173`.

### MCP Server

With `MCP_SOCKET` set, the mint answers the
[Model Context Protocol](https://modelcontextprotocol.io) on `POST /mcp`, so that an agent such as
Claude Code can read what an operator reads. Every tool only reads. Nothing here can change the
mint, and no token can be made that could. Without `MCP_SOCKET` there is no listener and no pool.

A token reads what the admin who made it may read at that moment. Each tool needs the permission of
the admin method it mirrors:

| Tool | Permission | Reads |
| --- | --- | --- |
| `get_solvency` | `GetSolvency` | What the mint owes against what its node holds. |
| `get_activity` | `GetActivity` | Volume per day, and what is failing now. |
| `list_pending_melts` | `ListPendingMelts` | Melts waiting on Lightning, without their invoices. |
| `list_keysets` | `ListKeysets` | Keysets with their fees and status. |
| `list_crons` | `ListCrons` | Crons and their latest run, without its error. |
| `list_dead_messages` | `ListDeadMessages` | Dead messages, without their payload and error. |
| `list_admin_logs` | `ListAdminLogs` | Who called which admin method, without the request. |
| `get_controls` | `GetControls` | The switches, the message of the day and the limits. |

- An agent sees only the tools whose permission the admin holds. Revoking the permission, or its
  expiry, takes the tool away on the next request. A token whose admin must change their password
  has no tools.
- No answer holds an email address, a proof, a secret, a preimage, an invoice, a macaroon or a
  token. Why a cron or a message failed is left out because it can quote LND, which can quote an
  invoice. Read those with the CLI.
- Amounts are in satoshis, and each one's name says so. A balance that the node didn't answer is
  `null`, never 0.
- Every `tools/call` to a tool there is gets a row in `mcp_calls` before the tool runs, with its
  token, its arguments (encrypted with `CIPHER_KEY_ADMIN_LOG`) and the trace. How it ended goes to
  `mcp_call_answers`. A call without the permission is logged `forbidden`. The database refuses to
  change or delete either. Read them with `serialmint admin mcp-calls list` (for example,
  `serialmint admin mcp-calls list --token-id <public_id> --order desc`).
- A token has 60 requests a minute, and then gets HTTP 429 with `Retry-After`. At most two
  `get_solvency` calls ask LND at once in a pod. A third is told to try again. A request with an
  `Origin` header, which a browser sends, gets HTTP 403.

#### Connect an Agent

1. Set `MCP_SOCKET` on the server. It is plaintext HTTP, so keep it private: serve it over HTTPS on
   a tailnet or the like, and never give it a public route. List that proxy in `TRUSTED_PROXIES`.
2. Make a token, with the CLI or on the admin page under MCP tokens. It lasts 720 hours at most,
   and the server shows it once. Its name must be new among the tokens that aren't revoked.
3. Give both to the client. For Claude Code, put this in a file such as `serialmint-mcp.json`:

```sh
serialmint admin mcp-tokens create laptop --expires-at 2027-01-31T00:00:00Z
```

```json
{
  "mcpServers": {
    "serialmint": {
      "type": "http",
      "url": "http://127.0.0.1:50053/mcp",
      "headers": { "Authorization": "Bearer ${SERIALMINT_MCP_TOKEN}" }
    }
  }
}
```

```sh
export SERIALMINT_MCP_TOKEN=serialmint_mcp_...
claude --mcp-config serialmint-mcp.json
```

The server speaks the protocol's revisions `2026-07-28`, `2025-11-25` and `2025-06-18`, and answers
JSON only: no event streams and no sessions. An unknown, expired or revoked token gets the same
HTTP 401 as one whose admin is deactivated. `serialmint admin mcp-tokens list` says which it is, and
`serialmint admin mcp-tokens revoke <public_id>` ends a token at once.

A token isn't a session. It keeps working after its admin signs out, changes their password or
loses their passkeys to `serialmint admin remove-passkeys`. If the machine that holds a token is
lost, or someone else may have used the account, revoke its tokens too.

### Day-2 Runbooks

- [Keyset Rotation](docs/runbooks/keyset-rotation.md) covers step-up authentication and
  verification across pods.
- [Fee Updates](docs/runbooks/fee-updates.md) explains how to set or change `input_fee_ppk`
  (`0..=100000`) after first boot.
- [Stuck-Melt Recovery](docs/runbooks/stuck-melts.md) covers step-by-step triage, dead outbox
  revival, LND payment verification, and step-up reconciliation.
- [Liability Reconciliation](docs/runbooks/liability-reconciliation.md) covers `admin solvency`
  triage, transient Postgres-versus-LND discrepancies, degraded LND states, and ledger anomalies.
- [Disaster Recovery](docs/runbooks/disaster-recovery.md) covers secret custody
  (`key_checks_fixed`), coordinated PostgreSQL and LND backup/restore ordering, node migration,
  and admin lockout recovery.

### Background Crons

`serialmint` schedules eight background crons, all enabled by default. `serialmint doctor` reports
seven, as it leaves out `prune-cron-runs`, which the runner adds to look after the others:

| Key | Interval | Timeout | Purpose |
| --- | --- | --- | --- |
| `prune-cron-runs` | 1h | 60s | Abandons overdue runs and prunes finished runs older than 30d. |
| `expire-totp-enrolments` | 1m | 30s | Ends expired admin TOTP enrolments. |
| `expire-passkey-challenges` | 1m | 30s | Deletes expired admin passkey challenges. |
| `settle-mint-invoices` | 1m | 10s | Reconciles settled LND mint invoices. |
| `settle-pending-melts` | 10s | 30s | Reconciles pending Lightning melt payments with LND. |
| `expire-quotes` | 1h | 60s | Deletes expired unpaid mint and melt quotes. |
| `prune-expired-outbox` | 1h | 60s | Prunes expired outbox messages older than 24h. |
| `check-solvency` | 5m | 30s | Checks mint liabilities against LND reserves. |

`settle-mint-invoices` skips its LND poll while the settlement sync watermark is under a minute
old. It still polls in one slot every 15 minutes, in case the subscriber's stream has stalled.

Sign in with `serialmint admin sign-in <email>`. Listing requires `ListCrons` and changing a
switch requires `SetCronEnabled`.

```sh
serialmint admin crons list
serialmint admin crons disable settle-pending-melts
serialmint admin crons enable settle-pending-melts
```

The list shows the latest retained slot for each job. A running job shows its deadline.
Finished jobs show their finish time and failures include a single-line error preview.
`last_run=none` means no run is retained. `last_run=unknown` means the server predates run
reporting or supplied an inconsistent result. With `--json`, these are a null `latest_run` and
an `unknown` outcome, and failures include the full stored error.

Startup logs a warning listing disabled scheduled crons. Disabling a cron requires typing
`yes` or passing `--yes`, prevents future claims, and lets a run already in progress finish.

**Metrics and alerts.** The shared cron runner records these OpenTelemetry metrics. See
[Metrics](#metrics) for their Prometheus names:

| Metric | Type | Unit | Attributes |
| --- | --- | --- | --- |
| `serialmint.cron.runs` | Counter | `{run}` | `cron.key`, `cron.outcome` |
| `serialmint.cron.run.duration` | Histogram | `s` | `cron.key`, `cron.outcome` |
| `serialmint.cron.errors` | Counter | `{error}` | `cron.key`, `cron.stage` |

Bounded attribute values:

- `cron.key`: one of the eight static keys in the table above. An abandoned run keeps the key it
  was claimed under, which can be that of a cron that a later release removed.
- `cron.outcome`: `success`, `failure`, `interrupted`, or `abandoned` (`serialmint.cron.runs`);
  `success`, `failure`, or `interrupted` (`serialmint.cron.run.duration`).
- `cron.stage`: `claim`, `finish`, `finish_closed`, or `drop_panic`.

Job errors, timeouts, panics, overdue abandonments, finish-write failures, and future-drop
panics log at `ERROR` level with `cron.key`. Single-attempt claim errors increment
`serialmint.cron.errors` with `cron.stage="claim"` and log at `WARN` to avoid noisy pages on
transient retries.

`serialmint.cron.runs` counts a run as its job ends, before that end is written. If the write
fails, another claim or `prune-cron-runs` later counts the same run as `abandoned` too.

Recommended alert signals:

- Sustained `serialmint.cron.runs` increments with `cron.outcome="failure"` or
  `cron.outcome="abandoned"` for any job key (especially `settle-mint-invoices`,
  `settle-pending-melts`, and `check-solvency`).
- Any `serialmint.cron.errors` increment with `cron.stage` in `finish`, `finish_closed`, or
  `drop_panic`, or repeated `cron.stage="claim"` increments across multiple intervals.
- `ERROR` log records from `serialmint::cron` containing `cron.key` and failure details.
- `serialmint.cron.run.duration` approaching a job's configured timeout. Each timeout in the table
  above is a bucket bound.

**Upgrades.** Upgrade the CLI first. Older CLIs always display unconfigured crons as disabled.
The new CLI reports the default of the server it contacts. During a rolling upgrade, a job
shown as `disabled (default)` by an old server can already run on an upgraded pod.

Stored switches survive upgrades. Check for `disabled at=…` on any job that must stay off.
On older servers, disabling a never-changed job leaves no stored switch. The first upgraded
pod can claim that job immediately, before an operator can disable it through the new API.
On upgraded servers, unconfigured jobs appear as `enabled (default)`.

## Single-Node Database Sizing

Each pod opens four connection pools (`public`, `admin`, `outbox`, `crons`), a fifth (`mcp`) of 2
connections where `MCP_SOCKET` is set, plus 3 non-pooled
sessions (2 `LISTEN` channels + 1 leader advisory lock). One additional connection is reserved
for admin CLI commands:

```text
required_connections = (public + admin + outbox + crons + mcp + 3) * PODS_MAX + 1
```

Defaults:

- `PODS_MAX=1` (single-node default)
- `DB_POOL_PUBLIC_MAX=9` (minimum `1`)
- `DB_POOL_ADMIN_MAX=2` (minimum `1`)
- `DB_POOL_OUTBOX_MAX=24` (minimum `24`)
- `DB_POOL_CRONS_MAX=10` (minimum `10`)

With defaults and `PODS_MAX=1`, startup requires `49` usable PostgreSQL connections (compared to
`97` with `PODS_MAX=2`). `MCP_SOCKET` adds 2 per pod, so `51` and `101`, and startup fails if the
database hasn't got them. For tighter single-node databases (for example, a 40-connection limit),
set the optional pool overrides down to their minimums (`40` required connections):

```sh
PODS_MAX=1
DB_POOL_PUBLIC_MAX=1
DB_POOL_ADMIN_MAX=1
DB_POOL_OUTBOX_MAX=24
DB_POOL_CRONS_MAX=10
```

## Environment Variables

### Network & Admin Server

| Variable | Required | Default (`.env`) | Description |
| --- | --- | --- | --- |
| `GRPC_SOCKET` | Yes | `127.0.0.1:50051` | Public gRPC bind address (`ip:port`). |
| `REST_SOCKET` | Yes | `127.0.0.1:8080` | Cashu REST/WebSocket bind address (`ip:port`). |
| `ADMIN_GRPC_SOCKET` | Yes | `127.0.0.1:50052` | Admin gRPC bind address (`ip:port`). |
| `MCP_SOCKET` | No | *(unset)* | [MCP](#mcp-server) bind address (`ip:port`). Unset: no MCP. |
| `ADMIN_HASHER_SLOTS` | Yes | `2` | Concurrent Argon2 password hashing slots (`1..=255`). |
| `ADMIN_ERROR_FLOOR_MILLIS` | Yes | `1000` | Min auth error delay in ms (`0..=5000`). |
| `TRUSTED_PROXIES` | Yes | `none` | Comma-separated CIDRs of trusted proxies, or `none`. |
| `WEBAUTHN_RELYING_PARTY_ID` | Yes | `localhost` | WebAuthn relying party domain ID. |
| `WEBAUTHN_ORIGIN` | Yes | `http://localhost` | WebAuthn expected origin URL. |

The REST listener holds at most 512 connections per pod, and 64 per peer address. It closes a
connection past the second cap without a response, and closes a connection between requests once
it is 5 minutes old. Peers in `TRUSTED_PROXIES` are exempt from both of those limits. Behind a
reverse proxy or ingress that isn't listed there, all of its clients share the proxy's 64.

The public and admin gRPC listeners each hold at most 512 connections per pod, and 64 per peer
address. Peers in `TRUSTED_PROXIES` are exempt from the 64, but not from the 512 or from any time
limit here. Each listener closes a connection after 10 seconds with no RPC in service. An RPC whose
request body is still arriving, or whose response the client isn't reading, doesn't count as in
service. Each 4096 bytes the client accepts restart the 10 seconds, so a slow reader that makes
progress stays connected. An RPC fails after 30 seconds. An admin RPC that fails this way can still
make its change, so check before you repeat it. A connection that is 5 minutes old gets a GOAWAY,
finishes the RPCs it has, and closes. One that ignores the GOAWAY is cut off 40 seconds later.

The MCP listener has the REST listener's limits, with caps of its own.

`TRUSTED_PROXIES` applies to REST, public gRPC, admin gRPC and MCP alike, so list there the TLS
proxy in front of any of them. A listener that closes a connection past the 64 counts it in
`serialmint_listener_connections_rejected_total` and logs a `WARN` with the peer's address, at most
once a minute. See [Metrics](#metrics) for an alert.

`GET /v1/ws` holds at most 128 connections per pod, and 8 per client address. Past the first cap
an upgrade gets HTTP 503, and past the second HTTP 429. The rate limits below also use
`TRUSTED_PROXIES` to extract client addresses from `X-Forwarded-For`. Behind a reverse proxy or
ingress, list its networks in `TRUSTED_PROXIES`: with `TRUSTED_PROXIES=none`, all of its clients
share the proxy's 8 WebSocket connections and one per-IP bucket for each limit. Once those run out,
every client gets HTTP 429 with a CORS-exposed `Retry-After` header.

Each limit above and below that counts by address, on REST and gRPC, counts an IPv6 /64 network as
one address, because one client usually holds all of it.

### Rate Limiting

Four limits each hold a per-IP and a global token bucket per pod, and answer HTTP 429 with a
CORS-exposed `Retry-After` header when one is exhausted:

- `MINT_QUOTE_RATE_LIMIT_*` for `POST /v1/mint/quote/bolt11`.
- `MELT_QUOTE_RATE_LIMIT_*` for `POST /v1/melt/quote/bolt11`.
- `MELT_RATE_LIMIT_*` for `POST /v1/melt/bolt11`, so repeated failing payments run out.
- `REQUEST_RATE_LIMIT_*` for every request except `/healthz` and `/readyz`, checked before the
  body is read.

Each request takes one token, and each `*_REFILL_MILLIS` is the time to regain one token. All 17
variables are optional non-zero integers. Startup fails if a per-IP burst exceeds its global burst.
With the defaults, one address can use at most about a tenth of each global refill, so it can't
exhaust a limit for everyone else. Many addresses together still can.

`expire-quotes` deletes at most 25,000 expired mint quotes and 25,000 expired melt quotes per hourly
run, for all pods together. The defaults stay below that with one pod (about 7,200 mint and 14,400
melt quotes per hour). The global limits are per pod, so two pods can create up to 28,800 melt
quotes per hour. Startup doesn't check this ceiling: when you raise `PODS_MAX` or lower a global
refill interval, keep `PODS_MAX * 3600000 / *_GLOBAL_REFILL_MILLIS` below 25,000 for each endpoint.

| Variable | Required | Default (`.env`) | Description |
| --- | --- | --- | --- |
| `MINT_QUOTE_RATE_LIMIT_PER_IP_BURST` | No | `10` | Per-IP mint quote burst. |
| `MINT_QUOTE_RATE_LIMIT_PER_IP_REFILL_MILLIS` | No | `6000` | Per-IP mint quote refill (10/min). |
| `MINT_QUOTE_RATE_LIMIT_GLOBAL_BURST` | No | `40` | Global mint quote burst per pod. |
| `MINT_QUOTE_RATE_LIMIT_GLOBAL_REFILL_MILLIS` | No | `500` | Global mint quote refill (2/s). |
| `MELT_QUOTE_RATE_LIMIT_PER_IP_BURST` | No | `20` | Per-IP melt quote burst. |
| `MELT_QUOTE_RATE_LIMIT_PER_IP_REFILL_MILLIS` | No | `3000` | Per-IP melt quote refill (20/min). |
| `MELT_QUOTE_RATE_LIMIT_GLOBAL_BURST` | No | `80` | Global melt quote burst per pod. |
| `MELT_QUOTE_RATE_LIMIT_GLOBAL_REFILL_MILLIS` | No | `250` | Global melt quote refill (4/s). |
| `MELT_RATE_LIMIT_PER_IP_BURST` | No | `10` | Per-IP melt burst. |
| `MELT_RATE_LIMIT_PER_IP_REFILL_MILLIS` | No | `5000` | Per-IP melt refill (12/min). |
| `MELT_RATE_LIMIT_GLOBAL_BURST` | No | `40` | Global melt burst per pod. |
| `MELT_RATE_LIMIT_GLOBAL_REFILL_MILLIS` | No | `500` | Global melt refill (2/s). |
| `REQUEST_RATE_LIMIT_PER_IP_BURST` | No | `200` | Per-IP request burst. |
| `REQUEST_RATE_LIMIT_PER_IP_REFILL_MILLIS` | No | `100` | Per-IP request refill (10/s). |
| `REQUEST_RATE_LIMIT_GLOBAL_BURST` | No | `2000` | Global request burst per pod. |
| `REQUEST_RATE_LIMIT_GLOBAL_REFILL_MILLIS` | No | `1` | Global request refill (1000/s). |
| `QUOTE_RATE_LIMIT_PER_IP_ENTRIES_MAX` | No | `4096` | IPs per limit per pod (`1..=65536`). |

### Mint and Melt Limits

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `MINT_MIN_AMOUNT` | No | `1` | Smallest mint in sats. |
| `MINT_MAX_AMOUNT` | No | `1000000` | Largest mint in sats. |
| `MINT_QUOTE_LIFE_SECONDS` | No | `600` | Time to pay a mint quote (`10..=2592000`). |
| `MELT_MIN_AMOUNT` | No | `1` | Smallest melt in sats. |
| `MELT_MAX_AMOUNT` | No | `1000000` | Largest melt in sats. |
| `MELT_QUOTE_LIFE_SECONDS` | No | `600` | Time to use a melt quote (`1..=2592000`). |
| `MELT_FEE_RESERVE_MIN` | No | `2` | Smallest Lightning fee reserve in sats. |
| `MELT_FEE_RESERVE_PERCENT_DIVISOR` | No | `100` | Divides the amount to get the reserve. |
| `MINT_LIABILITIES_MAX` | No | *(no cap)* | Most sats of ecash the mint may owe. |

Each smallest amount is at least 1 and at most its largest. The largest mint, and the largest melt
with its fee reserve, can be up to 214,748,364,800 sat. A melt quote ends when its invoice
expires, if that comes before `MELT_QUOTE_LIFE_SECONDS`.

A melt quote reserves the amount divided by `MELT_FEE_RESERVE_PERCENT_DIVISOR`, rounded up, or
`MELT_FEE_RESERVE_MIN` if that is more. The defaults reserve 1%, and at least 2 sats. A divisor of
`50` reserves 2%, and `0` is refused. A wallet that asks for change (NUT-08) gets back what the
payment doesn't use.

With `MINT_LIABILITIES_MAX` set, a mint quote whose amount would take the mint's liabilities past it
gets HTTP 400 with code `20003` and a detail that names the limit. Liabilities are outstanding
ecash plus paid quotes that nobody has minted yet, the same total as `serialmint admin solvency`.
Swaps and melts go on, and a melt makes room again.

A quote that is already out can always be paid and minted, even past the cap: refusing it would keep
the payer's money. Unpaid quotes don't count, or anyone could block minting for free. So quotes
paid within `MINT_QUOTE_LIFE_SECONDS` can together overshoot the cap. Leave a margin for that. When
the cap is unset, startup logs a warning, and `serialmint doctor` warns under `environment`.

### Database & Pool Sizing

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `DATABASE_URL` | Yes | *(none)* | PostgreSQL connection URL (secret). |
| `DATABASE_TLS_CERT` | No | *(system)* | Base64-encoded PEM CA bundle for PostgreSQL TLS. |
| `PODS_MAX` | No | `1` | Maximum concurrent mint pods (`1..=65535`). |
| `DB_POOL_PUBLIC_MAX` | No | `9` | Public pool max connections (`1..=1024`). |
| `DB_POOL_ADMIN_MAX` | No | `2` | Admin pool max connections (`1..=1024`). |
| `DB_POOL_OUTBOX_MAX` | No | `24` | Outbox pool max connections (`24..=1024`). |
| `DB_POOL_CRONS_MAX` | No | `10` | Crons pool max connections (`10..=1024`). |

`DATABASE_URL` supports `sslmode=disable`, `sslmode=prefer` (default), and `sslmode=require`, plus
`channel_binding=disable`, `channel_binding=prefer` (default), and `channel_binding=require`
(rejected with `sslmode=disable`). Unix sockets have no TLS, so a URL that requires it and names
only Unix sockets is rejected. `sslnegotiation=direct` needs `sslmode=require` and PostgreSQL 17.

TLS connections use Rustls with certificate and hostname verification against system root
certificates, or the PEM CA bundle in `DATABASE_TLS_CERT` when set. This includes
`sslmode=prefer`: when the server offers TLS with a certificate that fails verification, such as a
self-signed one, the connection fails. Set `DATABASE_TLS_CERT` to trust the server's CA, or
`sslmode=disable` on a trusted network. When the server declines TLS, `sslmode=prefer` falls back to
plaintext, and each such TCP connection logs a warning.

`sslmode=prefer` and `sslmode=disable` allow plaintext, so on a host that isn't loopback:

- The server logs one `WARN` at boot that names the mode. It still starts.
- `serialmint_database_connections_opened_total` counts the connections by `connection_transport`
  (see [Metrics](#metrics)).
- `serialmint doctor` warns in `postgres_tls`. A warning alone still exits with 0. With
  `sslmode=prefer` it connects and says whether the connection `negotiated TLS` or
  `fell back to plaintext`. If it can't find out, it says `live TLS state unknown` and why.

To require TLS, enable it on the server, check that `postgres_tls` says `negotiated TLS`, and then
set `sslmode=require`. While the server declines TLS, `sslmode=require` can't connect.

### Cryptographic Secrets

All keys are standard padded base64 (except the LND macaroons, which are hex). All four
`CIPHER_KEY_*` values must be distinct.

| Variable | Required | Size / Format | Description |
| --- | --- | --- | --- |
| `CIPHER_KEY_SENSITIVE` | Yes | 32 bytes (base64) | AES-256-GCM key for sensitive fields. |
| `CIPHER_KEY_REGULAR` | Yes | 32 bytes (base64) | AES-256-GCM key for regular fields. |
| `CIPHER_KEY_TOTP` | Yes | 32 bytes (base64) | AES-256-GCM key for TOTP secrets. |
| `CIPHER_KEY_ADMIN_LOG` | Yes | 32 bytes (base64) | AES-256-GCM key for admin audit logs. |
| `BLIND_INDEX_KEY` | Yes | 64 bytes (base64) | HMAC key for blind indexes (e.g., emails). |
| `MINT_SEED` | Yes | 64 bytes (base64) | Master seed for Cashu keyset derivation. |

### Lightning (LND)

| Variable | Required | Default (`.env`) | Description |
| --- | --- | --- | --- |
| `LND_ENDPOINT` | Yes | `https://127.0.0.1:10009` | LND gRPC HTTPS URI (no creds/path/query). |
| `LND_TLS_CERT` | Yes | *(dev placeholder)* | Base64-encoded 1-2 pinned PEM certs for LND TLS. |
| `LND_MACAROON` | Yes | *(dev placeholder)* | Even-length hex LND macaroon (secret). |
| `LND_PAY_MACAROON` | No | *(unset)* | Hex macaroon that pays melts (secret). |

`LND_TLS_CERT` accepts 1 or 2 distinct PEM `CERTIFICATE` blocks for zero-downtime certificate
rotation; see the LND TLS rotation section of the
[liability reconciliation runbook](docs/runbooks/liability-reconciliation.md).

#### Separate Paying Macaroon

Without `LND_PAY_MACAROON`, `LND_MACAROON` does everything. With it, `LND_PAY_MACAROON` sends
payments (`offchain:write`) and reads its own balance (`offchain:read` via `ChannelBalance`), and
`LND_MACAROON` does the rest: invoices, node info, node balances and payment lookups.
`LND_MACAROON` then doesn't need `offchain:write`, and without it can't spend. Startup fails if the
two are the same.

`LND_PAY_MACAROON` can be the macaroon of a litd account, whose balance then caps what the mint can
spend. Invoices that wallets pay don't refill the account, so it only goes down until you credit
it. When the balance can't cover a melt and its fee reserve, or litd is down, the wallet gets HTTP
503 with `lightning payments are temporarily unavailable, try again later`, its proofs are unspent
again, and mints go on. See
[the stuck melts runbook](docs/runbooks/stuck-melts.md#the-paying-account-is-empty) to credit it.

A paying macaroon that LND refuses doesn't stop the server: startup logs a warning and keeps
booting. `serialmint doctor` checks `offchain:write`, `offchain:read`, and a live `ChannelBalance`
read with `LND_PAY_MACAROON`, and fails `lnd_probe` on error.

### Lifecycle

| Variable | Required | Default (`.env`) | Description |
| --- | --- | --- | --- |
| `DRAIN_SECONDS` | Yes | `0` | Graceful shutdown drain window in seconds (`0..=4`). |
| `MIGRATE_WAIT_SECONDS` | Yes | `60` | Max seconds to wait for migrations lock (`1..=600`). |

### Mint Operator Info (Cashu NUT-06 `/v1/info`)

All operator info variables are optional. When set, they must be non-empty. In `.env.override`,
text with spaces or an apostrophe goes in double quotes, as in `MINT_NAME="Alice's Mint"`. See
[Quoting Values](#quoting-values).

| Variable | Required | Description |
| --- | --- | --- |
| `MINT_NAME` | No | Mint display name (defaults to package name). |
| `MINT_DESCRIPTION` | No | Short mint description. |
| `MINT_DESCRIPTION_LONG` | No | Extended mint description. |
| `MINT_CONTACT` | No | Comma-separated `method:info` entries (e.g., `email:a@b`). |
| `MINT_MOTD` | No | Message of the day displayed to wallets. |
| `MINT_ICON_URL` | No | HTTP/HTTPS URL to mint icon image. |
| `MINT_URLS` | No | Comma-separated URLs that reach the mint, public one first. |
| `MINT_TOS_URL` | No | HTTP/HTTPS URL to terms of service. |

`MINT_URLS` is the one setting that names the mint. For a mint that is public and also on a tailnet,
set `MINT_URLS=https://mint.example.com,https://mint.example.ts.net`. The mint doesn't check the
`Host` header, so each URL that routes to it works. A token carries the URL its wallet used.

### Logging & OpenTelemetry

Release images set both `SERVICE_VERSION` and `SERIALMINT_COMMIT` to the Git revision.
When `SERVICE_VERSION` is a full commit (40 lowercase hexadecimal digits), the server requires
a matching `SERIALMINT_COMMIT` at startup. Local builds can omit it and leave the admin log's
commit field empty.

| Variable | Required | Default (`.env`) | Description |
| --- | --- | --- | --- |
| `SERVICE_VERSION` | Yes | `local` | Service version reported in telemetry. |
| `SERIALMINT_COMMIT` | For releases | *(unset)* | Git commit recorded in admin logs. |
| `RUST_LOG` | Yes | `info` | `tracing-subscriber` log level filter. |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | No | *(empty)* | Base OTLP HTTP/protobuf collector URL. |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` | No | *(empty)* | Override OTLP traces endpoint URL. |
| `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT` | No | *(empty)* | Override OTLP logs endpoint URL. |
| `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT` | No | *(empty)* | Override OTLP metrics endpoint URL. |
| `OTEL_EXPORTER_OTLP_HEADERS` | No | *(empty)* | Comma-separated `k=v` OTLP headers (secret). |
| `OTEL_EXPORTER_OTLP_PROTOCOL` | No | `http/protobuf` | OTLP transport (`http/protobuf` only). |
| `OTEL_RESOURCE_ATTRIBUTES` | No | *(empty)* | Comma-separated OTel resource attributes. |
| `OTEL_LOGS_EXPORTER` | No | `otlp` | Log export mode: `otlp` or `none`. |

Per-signal header variables (`OTEL_EXPORTER_OTLP_{TRACES,LOGS,METRICS}_HEADERS`) are rejected;
use `OTEL_EXPORTER_OTLP_HEADERS` instead.

#### Exporting Metrics Alone

A signal with no endpoint isn't exported. Where the platform already collects logs from stdout,
set these and leave `OTEL_EXPORTER_OTLP_ENDPOINT` empty:

```sh
OTEL_EXPORTER_OTLP_METRICS_ENDPOINT=http://collector:4318/v1/metrics
OTEL_LOGS_EXPORTER=none
OTEL_RESOURCE_ATTRIBUTES=service.namespace=serialmint
```

The metrics endpoint is used as given, so it carries its `/v1/metrics` path. A collector that
converts to Prometheus names the job `<service.namespace>/<service.name>`, which makes these
series `job="serialmint/serialmint"`. Network policies must let the pod reach the collector.

#### Metrics

Each pod pushes its metrics every 60 seconds. The names below are the Prometheus ones. A
histogram also has `_bucket`, `_sum` and `_count` series.

| Metric | Labels | Meaning |
| --- | --- | --- |
| `http_server_request_duration_seconds` | method, route, status | REST requests. |
| `rpc_server_call_duration_seconds` | method, status | gRPC calls. |
| `mcp_server_operation_duration_seconds` | method, revision, tool, outcome | MCP requests. |
| `mcp_tools_unknown_total` | | MCP calls to a tool that there isn't. |
| `serialmint_lightning_call_duration_seconds` | `lightning_operation`, `error_type` | LND calls. |
| `serialmint_lnd_tls_certificate_remaining_seconds` | | Remaining LND TLS cert validity (s). |
| `serialmint_database_tls_certificate_remaining_seconds` | | Same for `DATABASE_TLS_CERT` (s). |
| `serialmint_database_connections_opened_total` | target, sslmode, transport | TCP connections. |
| `serialmint_settlement_listening` | | 1 while subscribed to LND's settled invoices, else 0. |
| `serialmint_quotes` | `quote_kind`, `quote_state` | Quotes that have yet to finish. |
| `serialmint_quote_rate_limited_total` | `endpoint`, `scope` | Rate-limited REST requests. |
| `serialmint_listener_connections_rejected_total` | `listener`, `reason` | Closed on accept. |
| `serialmint_operational_controls_disabled` | `control` | 1 while the control is stopped, else 0. |
| `serialmint_cron_runs_total` | `cron_key`, `cron_outcome` | Cron runs that ended. |
| `serialmint_cron_run_duration_seconds` | `cron_key`, `cron_outcome` | Claimed cron runs. |
| `serialmint_cron_errors_total` | `cron_key`, `cron_stage` | Cron runner coordination errors. |
| `serialmint_outbox` | `message_state`, `message_address` | Messages that the outbox holds. |
| `serialmint_outbox_created_total` | `message_address` | Messages sent, once committed. |
| `serialmint_outbox_processed_total` | `message_address`, `message_outcome` | Messages done. |
| `serialmint_mint_settled_without_quote_total` | | Settled invoices that match no quote. |
| `serialmint_mint_quote_liabilities_full_total` | | Mint quotes past the liability cap. |
| `admin_logs_unanswered_total` | | Admin requests whose log holds no code. |
| `mcp_calls_unanswered_total` | | MCP tool calls whose log holds no outcome. |
| `db_client_operation_duration_seconds` | operation, call site, `error_type` | SQL statements. |
| `db_client_connection_wait_time_seconds` | pool | Waits for a pooled connection. |
| `db_client_connection_count` | pool, state | Pooled connections. |
| `db_transaction_serialization_failures_total` | mode | Attempts that failed to serialize. |
| `db_transaction_exhausted_total` | mode | Transactions that ran out of attempts. |
| `serialmint_outstanding_satoshis_sat` | `keyset_id`, `keyset_unit` | Ecash owed, by keyset. |
| `serialmint_total_liabilities_satoshis_sat` | | All that the mint owes. |
| `serialmint_channel_balance_satoshis_sat` | | Local Lightning channel balance. |
| `serialmint_channel_limbo_satoshis_sat` | | Timelocked closing channel balance. |
| `serialmint_total_reserves_satoshis_sat` | | Channel and confirmed on-chain reserves. |
| `serialmint_solvency_deficit_satoshis_sat` | | Shortfall of liquid reserves below liabilities. |
| `serialmint_solvency_uncovered_deficit_satoshis_sat` | | Shortfall of liquid and limbo reserves. |
| `serialmint_solvency_ledger_anomalies` | | Keysets where spent proofs exceed issued. |
| `serialmint_solvency_solvent` | | 1 when solvent, 0 when insolvent. |
| `serialmint_solvency_reserve_check_errors_total` | `reason` | Failed LND reserve checks. |
| `serialmint_paying_account_balance_satoshis_sat` | | Paying account balance reported by `litd`. |
| `serialmint_paying_account_check_errors_total` | | Failed paying account balance checks. |
| `serialmint_liabilities_max_satoshis_sat` | | Configured `MINT_LIABILITIES_MAX` cap. |

- The solvency and balance series (`serialmint_outstanding_satoshis_sat` through
  `serialmint_liabilities_max_satoshis_sat`) say how much money the mint holds, owes and can pay
  out. Whoever can read the whole job can read them, so decide that before you share it with a
  third party.
- Only the leader exports `serialmint_settlement_listening`, `serialmint_quotes` and
  `serialmint_outbox`. A leader that loses its lock keeps running as a standby and sets them to
  `0`. After a deploy, a former leader's last points linger for a few minutes. So take the `max`
  across pods.
- `serialmint_outbox_processed_total` counts a message once it is `handled`, `dead` or `expired`,
  not each failed try. A message that was handled but couldn't be deleted isn't counted yet: it is
  delivered again, and counts when it ends. A dead message that is revived counts again when it
  ends.
- The solvency, paying account and liability cap gauges come from whichever pod last ran
  `check-solvency`. Any other pod that ran it before keeps exporting what it saw then, so with
  several pods their series can disagree.
- When the LND reserve check fails, `serialmint_solvency_ledger_anomalies` still updates, because
  it needs only PostgreSQL. So does `serialmint_channel_balance_satoshis_sat` on
  `wallet_unavailable`. The other solvency gauges keep exporting their last values, so
  `serialmint_solvency_solvent` can read `1` throughout an LND outage. The paying account and
  liability cap series don't depend on that check.
- `serialmint_liabilities_max_satoshis_sat` is exported only with `MINT_LIABILITIES_MAX` set, and
  the paying account series only with `LND_PAY_MACAROON` set. When the paying account's balance
  can't be read, `serialmint_paying_account_check_errors_total` rises and the gauge keeps its last
  value, so alert on both. The read needs `offchain:read` on `LND_PAY_MACAROON`, which the macaroon
  of a litd account has. For triage, see the
  [liability reconciliation runbook](docs/runbooks/liability-reconciliation.md).
- Solvency alerting: alert on `serialmint_solvency_uncovered_deficit_satoshis_sat > 0` or
  `serialmint_solvency_solvent == 0` for 2+ cron intervals (10+ minutes) to filter transient
  in-flight melt discrepancies. Force-closed channels covered by
  `serialmint_channel_limbo_satoshis_sat` keep `serialmint_solvency_uncovered_deficit_satoshis_sat`
  at `0` and `serialmint_solvency_solvent` at `1`, while `serialmint_solvency_deficit_satoshis_sat`
  continues to track the liquid gap for liquidity planning. Page immediately on
  `serialmint_solvency_ledger_anomalies > 0` even when deficit is `0`, and alert on sustained
  increases in `serialmint_solvency_reserve_check_errors_total` (`reason` is `unavailable` or
  `wallet_unavailable`). For triage, see the
  [liability reconciliation runbook](docs/runbooks/liability-reconciliation.md).
- `serialmint_lnd_tls_certificate_remaining_seconds` reports remaining seconds until `not_after`
  for the soonest-expiring valid pinned certificate in `LND_TLS_CERT` (or `0` when no pinned
  certificate is currently valid). An hourly watcher logs `WARN` within 30 days (`2592000` seconds)
  of expiry or when an expired certificate remains pinned alongside a valid one, and `ERROR` once
  no pinned certificate is valid. Alert when `serialmint_lnd_tls_certificate_remaining_seconds`
  drops below `2592000` (30 days) and page immediately on `== 0`; rotate without downtime using
  the LND TLS rotation section of the
  [liability reconciliation runbook](docs/runbooks/liability-reconciliation.md).
- `serialmint_database_tls_certificate_remaining_seconds` is the same for the PostgreSQL CAs in
  `DATABASE_TLS_CERT`, with the same hourly logs. It isn't exported while `DATABASE_TLS_CERT` is
  unset. Alert below `2592000` (30 days) and page on `== 0`. PostgreSQL connections don't check
  the CAs' own dates, so they go on working after a CA expires. Rotate with the PostgreSQL TLS CA
  section of the [liability reconciliation runbook](docs/runbooks/liability-reconciliation.md).
- `serialmint_database_connections_opened_total` counts the PostgreSQL connections that a pod opened
  over TCP. `connection_transport` is `tls` or `plaintext`, `connection_sslmode` is `disable`,
  `prefer` or `require`, and `connection_target` is `remote` when `DATABASE_URL` names any host that
  isn't loopback, else `loopback`. Unix sockets aren't counted. Alert on remote plaintext:

  ```promql
  sum(serialmint_database_connections_opened_total{
    connection_transport="plaintext", connection_target="remote"
  }) > 0
  ```

  Compare the total and not its `increase()`, which misses the connections that a pod opens before
  its first export. The total starts again with the pod.
- `serialmint_quotes` is counted once a minute, for `mint` quotes `unpaid` or `paid` (and not yet
  fully issued) and `melt` quotes `unpaid` or `pending`. Finished quotes aren't counted. Expired
  unpaid quotes are, until `expire-quotes` deletes them.
- Every pod exports `serialmint_operational_controls_disabled` from its boot on, with `control`
  `mint` (new mint quotes) and `melt` (new melt quotes and new melts). It shows the switches that
  the pod has cached, as its `GET /v1/info` does, so a pod that hasn't yet seen a change differs
  from the others, usually for 30 seconds at most. Even that pod refuses what a new pause stops,
  because it also checks the database before it stores a quote or starts a melt. Alert when
  `max by (control) (serialmint_operational_controls_disabled) == 1` holds for longer than your
  maintenance takes, such as `for: 1h`. To resume, see `controls set` under
  [gRPC Operator Subcommands](#grpc-operator-subcommands).
- A Lightning call that succeeds has no `error_type`. `payment_failed` is a payment that LND gave
  up on, `payment_unavailable` is one that the paying macaroon's account couldn't cover or that
  found litd down, and `cancelled` is a call that its caller stopped waiting for, on a timeout or a
  shutdown. A payment that LND confirmed and that is still in flight when `pay_invoice` stops
  waiting has no `error_type` either. One that LND did not confirm in time is `rpc`, and the outbox
  retries it. `settled_invoices_after` waits for the stream to go idle, so it takes 150 ms or more.
  LND says nothing on a new stream until it has an invoice to send, so with none
  `settled_invoices_after` and `subscribe_settled` take 2 s or more.
- `serialmint_quote_rate_limited_total` counts rejected REST requests by `endpoint` (`mint_quote`,
  `melt_quote`, `melt`, `any`) and `scope` (`per_ip`, `global`). Sustained `scope="per_ip"` spikes
  behind a reverse proxy or ingress usually indicate missing `TRUSTED_PROXIES` CIDRs; check proxy
  forwarding before raising the rate-limit variables.
- `serialmint_listener_connections_rejected_total` counts the connections that a listener closed as
  it accepted them, from `0` at boot. `listener` is `rest`, `grpc`, `admin_grpc` or, with
  `MCP_SOCKET` set, `mcp`. `reason` is `per_ip_cap` for a peer address that already holds 64
  connections, or `peer_addr_unavailable` for a client that was gone before a gRPC listener took
  its connection. A few of those are harmless.
  Connections past the 512 of a listener wait instead, and aren't counted. Alert on the cap:

  ```promql
  sum by (listener) (
    increase(serialmint_listener_connections_rejected_total{reason="per_ip_cap"}[5m])
  ) > 0
  ```

  `increase()` misses the connections that a pod closes before its first export, about 60 seconds
  after it starts, so after a deploy look for the `WARN` too.

  Then find the peer. Each listener logs a `WARN` for each `reason` at most once a minute, with
  `suppressed`, the rejections since its last one that it didn't log. For `per_ip_cap` it also has
  `peer`, the address of the connection it closed. If that is your proxy or ingress, add its network
  to `TRUSTED_PROXIES` and restart. If it isn't, that client opens too many connections, and the cap
  works as it should. The `suppressed` ones can be from other addresses, so read more than one line
  before you rule your proxy out.

## Operations & Disaster Recovery

See [docs/runbooks/disaster-recovery.md](docs/runbooks/disaster-recovery.md) for secret backup and
custody (`MINT_SEED`, `CIPHER_KEY_*`, `BLIND_INDEX_KEY`, and `key_checks_fixed`), coordinated
PostgreSQL and LND backup/restore ordering, intentional LND node migration and cursor reset, and
admin lockout recovery.

## License

MIT. See [LICENSE](LICENSE).
