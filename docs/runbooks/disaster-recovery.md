# Disaster Recovery Runbook

This runbook covers secret custody, coordinated PostgreSQL and LND backup and restore, intentional
LND node migration with cursor reset, and admin lockout recovery for production `serialmint`
deployments.

## 1. Secret Backup and Custody

### Irreplaceable Secrets

Preserve all six secrets from the original deployment. New values cannot recover existing data.

| Variable | Size / Format | Purpose |
| --- | --- | --- |
| `MINT_SEED` | 64 bytes (base64) | Master seed for Cashu keyset derivation. |
| `CIPHER_KEY_SENSITIVE` | 32 bytes (base64) | AES-256-GCM key for sensitive fields. |
| `CIPHER_KEY_REGULAR` | 32 bytes (base64) | AES-256-GCM key for regular fields. |
| `CIPHER_KEY_TOTP` | 32 bytes (base64) | AES-256-GCM key for admin TOTP secrets. |
| `CIPHER_KEY_ADMIN_LOG` | 32 bytes (base64) | AES-256-GCM key for admin audit logs. |
| `BLIND_INDEX_KEY` | 64 bytes (base64) | HMAC key for blind indexes (e.g., admin emails). |

All four `CIPHER_KEY_*` values must be distinct. You can re-export `LND_TLS_CERT`, `LND_MACAROON`
and, when configured as a plain macaroon, `LND_PAY_MACAROON` from LND if lost. When
`LND_PAY_MACAROON` is set, it must differ from `LND_MACAROON` (startup fails if they match);
deployments without `LND_PAY_MACAROON` send melts with `LND_MACAROON`. If `LND_PAY_MACAROON`
belongs to a `litd` paying account, a replacement node requires creating a new account with an
initial balance (and exporting its macaroon): incoming mint invoices do not refill the account,
and melts fail with HTTP 503 whenever its balance cannot cover the melt and its fee reserve (see
[Stuck Melts](stuck-melts.md#the-paying-account-is-empty)).

### Permanent `key_checks` Pinning (`key_checks_fixed`)

On first boot against a fresh database, `keys::check` seals a fixed sentinel value under all four
`CIPHER_KEY_*` keys, computes a blind-index tag with `BLIND_INDEX_KEY`, and inserts the singleton
row into `key_checks` (`id = TRUE`).

The migration `2026-11-12-120000-0000_key_checks` protects `key_checks` with two triggers.

- `key_checks_fixed` (`BEFORE UPDATE OR DELETE FOR EACH ROW`)
- `key_checks_fixed_truncate` (`BEFORE TRUNCATE FOR EACH STATEMENT`)

Both triggers raise `check_violation` (`the key checks are written once, by the first boot`). On
every subsequent boot, `keys::check` opens all four ciphertexts and recomputes the blind-index tag.
If any `CIPHER_KEY_*` or `BLIND_INDEX_KEY` differs from the values recorded on first boot,
`serialmint` aborts startup before serving traffic.

Never disable `key_checks_fixed` or overwrite `key_checks` to work around a wrong key. Existing
encrypted columns, TOTP secrets, audit logs and blind indexes in PostgreSQL would become
unreadable or unmatchable.

### Custody Practices

- Store an offline, encrypted copy of all six secrets separate from PostgreSQL backups (for
  example, split across an M-of-N quorum or stored in a dedicated KMS/HSM vault).
- Protect `MINT_SEED` as carefully as the LND wallet seed. Losing it prevents the mint from
  deriving the signing keys for existing keysets.
- Verify backups with `serialmint doctor` on an isolated restore with the matching release and a
  test LND endpoint. Inspect the `encryption_keys` result specifically. Require `pass`, since a
  missing sentinel or keyset only warns. Expect an identity failure for a different test node.
  Promote the restore first, because `postgres_capacity` fails while PostgreSQL is in recovery.
  Never start workers on a clone with access to production LND or production queues.

## 2. Coordinated PostgreSQL and LND Backup and Restore

Four PostgreSQL tables track the incoming settlement stream. The first three hold at most one row.

- `lightning_node` records the LND node's compressed public key and the time it was bound.
- `lightning_cursor` records the highest processed `settle_index`, including unmatched invoices.
  No row means replay from the beginning.
- `lightning_settlement_sync` records the last catch-up watermark. The settlement subscriber
  refreshes it about every 45 seconds while LND answers. Without it, `expire-quotes` skips unpaid
  mint quotes. With it, the cutoff is 20 minutes before the earlier of `synced_at` and the
  current time. Melt quote expiry is independent.
- `unmatched_settled_invoices` records each positive-amount settled invoice whose `payment_hash`
  matched no `mint_quotes` row, keyed by `payment_hash` with a unique `settle_index` scoped to
  the bound LND node.

### What to Back Up

- Keep periodic PostgreSQL base backups and continuously archive WAL. Monitor archive lag and
  rehearse [point-in-time recovery](https://www.postgresql.org/docs/18/continuous-archiving.html).
  A gap or an unarchived tail can lose committed spends. A missing `proofs` row can let a wallet
  spend the same ecash twice.
- Keep the 24-word LND `aezeed` and any seed passphrase offline. Copy the static channel backup
  (`channel.backup`, SCB) off-host whenever channels open or close. Record the network and
  `identity_pubkey` independently. Retain access-controlled invoice and payment records for
  reconciliation. A seed and SCB cannot reconstruct that history.
- **Never put a stale `channel.db` online.** An outdated commitment can cost channel funds.
  Follow [LND disaster recovery][lnd-recovery] for the installed version.

### Planned Snapshot

1. Pause new mints and melts across all pods using the admin circuit breakers (requires
   `SetControls`), then verify with `serialmint admin controls get`:

   ```sh
   serialmint admin controls set --mint-disabled true --melt-disabled true --yes \
     --motd "Scheduled maintenance in progress"
   serialmint admin controls get
   ```

   `--yes` skips the confirmation that `controls set` asks for before it stops minting or
   melting. Without a terminal, the command refuses to stop them unless you pass it. To check
   the endpoint and the changes first, run the command on its own without `--yes`.
   Every `controls set` also asks for your password and an authenticator or recovery code. The
   admin web page's Controls screen makes the same changes with a passkey.
   `motd` in the output is the runtime override. `effective_motd` is the message wallets see.
   While minting or melting is stopped, `serialmint doctor` warns under `operational_controls`.

   Pausing blocks new mint quotes, new melt quotes, and new melts (`20003`) while
   allowing wallets to claim already-paid mint quotes and replay in-flight melts.
   Each pod reports the pause as `serialmint_operational_controls_disabled` `1` for `control`
   `mint` and `melt`. If you silence its alert, end the silence with the maintenance window, so
   that the alert catches a forgotten pause.
2. Block traffic, suspend automatic restarts and send `SIGTERM` to every mint pod. Wait for clean
   exits. Check for unresolved payments even after the requests have drained.
3. Take a PostgreSQL base backup and verify the required WAL is archived.
4. Preserve the latest SCB. Stopping the mint does not stop Lightning payments. Keep the original
   LND state current and retain the payment records across the snapshot interval.
5. Confirm LND reports `synced_to_chain`, which startup requires, then restart the mint. Keep the
   cursor when resuming the same history. The pause survives the restart, so each pod logs the
   warning `circuit breakers are active`. Once healthy, re-enable minting and melting and clear
   the maintenance MOTD:

   ```sh
   serialmint admin controls set --mint-disabled false --melt-disabled false --clear-motd
   ```

   Resuming asks for no confirmation. Check that `motd` is `<none>`. `effective_motd` then shows
   the `MINT_MOTD` that wallets see again, or `<none>` if it isn't set.

   Each pod keeps refusing new quotes and melts until its cached controls refresh. That is
   usually immediate, but takes about 30 seconds if the pod misses the notification.
   `serialmint admin controls get` reads the database, not that cache. `GET /v1/info` on a pod
   shows what the pod has cached, and so does its `serialmint_operational_controls_disabled`.
   Check that it is back at `0` for `mint` and `melt` on every pod.

### Disaster Restore Order

1. Fence the old hosts and keep all mint pods stopped. Preserve surviving data. If LND is intact,
   leave its history in place. For lost LND state, follow [LND disaster recovery][lnd-recovery]
   as a last resort. SCB recovery asks peers to force-close channels. Recovery can take time
   or require manual intervention. Verify chain sync, funds and usable liquidity.
2. Restore PostgreSQL from the latest suitable base backup and replay all available WAL. Verify
   you reached the last committed state. **Keep the mint offline if any acknowledged transactions
   may be missing.** Settlement replay cannot rebuild spent proofs or issued signatures.
3. Restore the six original secrets. Verify the pinned TLS certificate, `LND_MACAROON` and, when
   configured, `LND_PAY_MACAROON` for the intended endpoint before starting the mint. When
   `LND_PAY_MACAROON` belongs to a `litd` paying account on an intact node, verify its balance
   with `litcli accounts list` and credit it with
   `litcli accounts update credit <account_id> <satoshis>` as needed, with no more than the mint
   may lose (incoming mint invoices do not refill the account, and melts fail with HTTP 503
   whenever its balance cannot cover a melt and its fee reserve; see
   [Stuck Melts](stuck-melts.md#the-paying-account-is-empty)). Run `serialmint doctor`, require
   `encryption_keys` to pass, and confirm `environment` does not fail. Require `lnd_probe` to pass
   when restoring against the intact original node (`lnd_probe` fails when `LND_PAY_MACAROON` is
   configured and fails verification); for a replacement node with a new public key, expect only
   the identity-mismatch failure until Section 3 rebinds the node, with no paying-macaroon error
   in `lnd_probe`.
4. Compare the network, key and invoice history with the pre-outage records. Keep both settlement
   tables if the original node and history are intact. A fresh invoice database can restart
   numbering even with the same public key. For changed or lost history, follow Section 3 before
   starting any pod. Investigate an unexpected identity mismatch before changing the binding.
5. Perform the restart checks in Section 3 before reopening traffic.

[lnd-recovery]: https://docs.lightning.engineering/lightning-network-tools/lnd/disaster-recovery

## 3. Intentional LND Node Migration and Cursor Reset

### First Boot and Upgrades

After probing LND, startup checks `GetInfo.identity_pubkey` in a serializable transaction before
opening listeners or starting workers. A mismatch stops startup and reports both public keys.
`serialmint doctor` checks the same identity without binding it. An unbound database produces a
warning and shows the key that startup would record.

**The first boot with this migration trusts the configured node**, even if an older release
already populated the cursor. Before upgrading, verify the original key, network and continuous
invoice history independently. Upgrade on the original node first. Never combine the first bind
with a node change. Restart all pods together for a migration. Older binaries and running
connections cannot enforce a new binding.

### Drain or Reconcile Before Switching

For a planned move, follow steps 1–3. For host loss, use the queries in step 2 and follow
step 4 with every mint pod stopped.

1. Pause new mints and melts with `serialmint admin controls set --mint-disabled true
   --melt-disabled true --yes`, then block external writes at the ingress, drain in-flight
   requests and pause operator retries. Keep the old node, mint workers and settlement and
   expiry jobs running. Block new requests throughout the cutover.
2. Inspect the following counts. Include mint quotes awaiting an invoice and expired quotes
   still inside the settlement grace period. Also wait out unused melt quotes because the old
   node's identity was used to validate their payees.

   ```sql
   SELECT count(*) AS unpaid_mints FROM mint_quotes WHERE paid_at IS NULL;

   SELECT count(*) AS pending_or_live_melts FROM melt_quotes
   WHERE paid_at IS NULL AND (pending_at IS NOT NULL OR expires_at > now());
   ```

3. For a planned move, wait for both counts to reach zero. Check that old settlements have
   caught up and investigate unmatched invoices. An expired invoice can still have a settlement
   awaiting processing. Follow [Stuck Melts](stuck-melts.md) for pending payments on the old node.
   Stop all mint pods and repeat the checks after clean exit.
4. After host loss, keep pods stopped during reconciliation. Check every outstanding invoice
   and payment against the original records. Never infer failure from missing payment history.
   A worker may retry a payment or unlock proofs on the wrong node. Escalate any uncertainty.
   Wait for unused quotes to expire. Only proceed with residual expired mint rows if each was
   independently verified unpaid and its grace period has elapsed.

### Switch the Binding and Reset the Cursor

Keep every pod stopped, including automatic replacements. Save the database recovery point and
the current binding, cursor, sync watermark, and any `unmatched_settled_invoices` rows. Confirm
the replacement uses the same network.
Verify its identity independently. If `LND_PAY_MACAROON` uses a `litd` paying account, create the
replacement account on the new node with `litcli accounts create <satoshis> --save_to <path>`
(with an initial balance of no more than the mint may lose; top it up later with
`litcli accounts update credit <account_id> <satoshis>`) to obtain its macaroon. Then configure
`LND_ENDPOINT`, `LND_TLS_CERT`, `LND_MACAROON` and, when configured, `LND_PAY_MACAROON` on every
pod before starting them. For a rebuilt node with the same key and fresh invoice history, use the
same key at both prompts. Do not reset for a certificate or macaroon rotation alone; for LND TLS
rotation, follow the [zero-downtime LND TLS rotation steps][lnd-tls-rotation].

[lnd-tls-rotation]:
  liability-reconciliation.md#proactive-lnd-tls-certificate-monitoring-and-zero-downtime-rotation

Save the following as `reset.sql`. Run `psql -X -v ON_ERROR_STOP=1 -f reset.sql` with the intended
database selected. Supply the verified 66-digit hex public keys at the prompts. Enter `0` for
unpaid mints on a planned move. After host loss, enter the number of expired mint quotes you
independently confirmed unpaid. A count alone cannot establish an invoice's payment status.
The transaction pins the intended node and clears the per-node settlement tables together,
including `unmatched_settled_invoices` so the replacement node's `settle_index` sequence cannot
collide with rows from the old node.
The update must return **one row** with the intended key. Zero rows means nothing changed.
Stop and investigate a failed check or an unexpected result.

```sql
\prompt 'Previous identity_pubkey: ' previous_key
\prompt 'Replacement identity_pubkey: ' replacement_key
\prompt 'Verified unpaid mint quotes (0 for planned moves): ' verified_unpaid
BEGIN ISOLATION LEVEL SERIALIZABLE;
WITH rebound AS (
  UPDATE lightning_node
  SET identity_pubkey = decode(:'replacement_key', 'hex'), bound_at = now()
  WHERE identity_pubkey = decode(:'previous_key', 'hex')
    AND (SELECT count(*) FROM mint_quotes WHERE paid_at IS NULL) = :'verified_unpaid'::bigint
    AND NOT EXISTS (
      SELECT FROM mint_quotes
      WHERE paid_at IS NULL AND expires_at > now() - interval '20 minutes'
    )
    AND NOT EXISTS (
      SELECT FROM melt_quotes
      WHERE paid_at IS NULL AND (pending_at IS NOT NULL OR expires_at > now())
    )
  RETURNING id, identity_pubkey
), reset_cursor AS (
  DELETE FROM lightning_cursor USING rebound WHERE lightning_cursor.id = rebound.id
), reset_sync AS (
  DELETE FROM lightning_settlement_sync USING rebound
  WHERE lightning_settlement_sync.id = rebound.id
), reset_unmatched AS (
  DELETE FROM unmatched_settled_invoices WHERE EXISTS (SELECT FROM rebound)
)
SELECT encode(identity_pubkey, 'hex') AS bound_key FROM rebound;
COMMIT;
```

### Restart Checks

1. Run `serialmint doctor` (or `serialmint doctor --json` in automation) on each pod. Require
   exit code `0` (`ok: true`) and a passing `lnd_probe`. When `LND_PAY_MACAROON` is configured,
   `serialmint doctor` checks `offchain:write`, `offchain:read`, and a live `ChannelBalance` read
   with `LND_PAY_MACAROON` (including custom caveat middleware rejections), and fails `lnd_probe`
   with `ok: false` and exit code `1` on error. Check any warnings. If minting or melting is still
   stopped, `operational_controls` warns until you re-enable it in step 3. If unpaid `mint_quotes`
   remain while `lightning_cursor` is empty and `settle_index` 1 is unreachable, `lnd_probe` fails
   because unpaid quotes block automatic tip seeding.
   If `lightning_cursor` is empty and no unpaid `mint_quotes` remain, `lnd_probe` runs startup's
   settled tip discovery without seeding anything. When it fails with `LND tip discovery failed`,
   startup would stop at the same point. Fix the LND error in the message and rerun
   `serialmint doctor` before starting a pod.
2. Start one pod with external traffic blocked. Expect `binding=Matched` and `LND is reachable`,
   and check startup logs for `LND paying macaroon probe failed` before reopening traffic (startup
   only warns and keeps running if LND rejects `LND_PAY_MACAROON`).
   When `mint_quotes` has zero unpaid rows (such as a drained planned move or fresh deployment),
   startup automatically discovers LND's current settled tip and seeds `lightning_cursor` and
   `lightning_settlement_sync` atomically, or records `lightning_settlement_sync` and streams
   live from zero if the node has no settled history. When unpaid `mint_quotes` remain (such as
   after host loss), startup refuses to skip LND settlement history automatically to preserve
   solvency; replay starts at zero and the initial scan must reach `settle_index` 1. Investigate
   scan failures or gaps before continuing.
3. Verify a fresh `lightning_settlement_sync.synced_at`, check for settlement or outbox errors
   and compare `serialmint admin solvency` (or `serialmint admin solvency --json`) with the
   pre-outage records and available funds. `serialmint admin solvency` exits `0` only when the
   mint is solvent with zero ledger anomalies and exits `1` when insolvent, unknown (reserves
   unavailable or legacy server) or anomalous. When `LND_PAY_MACAROON` is configured, also
   confirm `paying_account` reports the expected balance rather than `unavailable` or `0 sat`:
   `serialmint admin solvency` still exits `0` when the paying-account lookup fails or the
   account is empty. `/healthz` alone only confirms HTTP liveness. Start the remaining pods,
   re-enable minting and melting with
   `serialmint admin controls set --mint-disabled false --melt-disabled false --clear-motd`,
   verify `serialmint admin controls get`, and check that `GET /v1/info` on each pod no longer
   reports minting or melting as disabled and that `serialmint_operational_controls_disabled` is
   `0` on each. Restore traffic once the checks pass.

## 4. Admin Lockout Recovery

Use the matching release and a private terminal. Keep generated passwords, enrolment URIs,
recovery codes and session tokens out of logs. The host commands below require a migrated
database, `DATABASE_URL` and `BLIND_INDEX_KEY`. Both forms of `admin create` also require all
four `CIPHER_KEY_*` values and check the database keys. None requires `MINT_SEED` or `LND_*`.

The sign-in and TOTP commands use the running admin service. The default `ADMIN_GRPC_SOCKET` uses
plaintext gRPC; use trusted loopback, an encrypted tunnel, or a trusted HTTPS proxy with gRPC
support (`--endpoint` / `SERIALMINT_ADMIN_ENDPOINT`, `--ca-cert` / `SERIALMINT_ADMIN_CA_CERT`).
See [gRPC operator options](../../README.md#grpc-operator-subcommands) for TLS and environment
settings. Keep the same endpoint and session file throughout.

### Lost Passkey or TOTP Device

If the password and TOTP are available, remove all live passkeys for the affected account
from the host. This also ends its active sessions. Interactive runs prompt for `yes`; pass
`--yes` when piping the email on stdin.

```sh
printf 'admin@example.com\n' | serialmint admin remove-passkeys --yes
```

This doesn't end the [MCP tokens](../../README.md#mcp-server) that the account made. If one was on
the lost device, or someone else may have used the account, sign in again, find its tokens by their
creator's public ID and revoke each:

```sh
serialmint admin mcp-tokens list
serialmint admin mcp-tokens revoke <public_id>
serialmint admin mcp-calls list --token-id <public_id> --order desc
```

Reviewing `mcp-calls list` (requires `ListMcpCalls`) shows the timestamps, tool names, outcomes,
trace IDs and decrypted JSON arguments of every tool call that token made before revocation.

If only the TOTP device is lost, try an unused recovery code at the second-factor prompt for
`serialmint admin sign-in admin@example.com`. Use a separate unused code for step-up with
`serialmint admin totp remove`, then enrol and confirm a new device as below.

### Lost Password or No Usable Second Factor

There is no offline password or TOTP reset. Check for a working admin with `GrantPermission`
before deactivating a locked account. Deactivation ends sessions, stops the account's MCP tokens
and preserves audit history. The email stays reserved. Use a distinct email for the replacement.
Interactive runs prompt for `yes`; pass `--yes` when piping the email on stdin.

```sh
printf 'locked-admin@example.com\n' | serialmint admin deactivate --yes
```

- With a working granter, run `printf 'recovery-admin@example.com\n' | serialmint admin create`
  on the host. Have the granter assign the required permissions to the new public ID.
- For a sole-admin lockout, after deactivating the locked granter, run the following on the host.
  It grants every permission and refuses while any active admin holds `GrantPermission`.

  ```sh
  printf 'recovery-admin@example.com\n' | serialmint admin create --solo
  ```

Check that creation succeeded and recorded the new public ID. The CLI prints the initial
password before the transaction commits. A printed password alone does not confirm success.

### First Sign-In and TOTP Enrolment

```sh
serialmint admin sign-in recovery-admin@example.com
serialmint admin change-password
serialmint admin totp enrol
serialmint admin totp confirm
serialmint admin whoami
```

Leave the second-factor prompt blank until enrolled. Import the enrolment URI into the
authenticator, then confirm with the new password and a fresh code. Store the recovery codes
securely and verify the account's public ID.
