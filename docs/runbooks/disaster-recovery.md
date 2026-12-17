# Disaster Recovery Runbook

This runbook covers secret custody, coordinated PostgreSQL and LND backup and restore, intentional
LND node migration with cursor reset, and admin lockout recovery for production `serialmint`
deployments.

## 1. Secret Backup and Custody

### Irreplaceable Secrets

Every production deployment depends on six cryptographic secrets that cannot be regenerated once
the mint has booted and written data to PostgreSQL:

| Variable | Size / Format | Purpose |
| --- | --- | --- |
| `MINT_SEED` | 64 bytes (base64) | Master seed for Cashu keyset derivation. |
| `CIPHER_KEY_SENSITIVE` | 32 bytes (base64) | AES-256-GCM key for sensitive fields. |
| `CIPHER_KEY_REGULAR` | 32 bytes (base64) | AES-256-GCM key for regular fields. |
| `CIPHER_KEY_TOTP` | 32 bytes (base64) | AES-256-GCM key for admin TOTP secrets. |
| `CIPHER_KEY_ADMIN_LOG` | 32 bytes (base64) | AES-256-GCM key for admin audit logs. |
| `BLIND_INDEX_KEY` | 64 bytes (base64) | HMAC key for blind indexes (e.g., admin emails). |

All four `CIPHER_KEY_*` values must be distinct. By contrast, `LND_TLS_CERT` and `LND_MACAROON`
can be re-exported from LND if lost.

### Permanent `key_checks` Pinning (`key_checks_fixed`)

On first boot against a fresh database, `keys::check` seals a fixed sentinel value under all four
`CIPHER_KEY_*` keys, computes a blind-index tag with `BLIND_INDEX_KEY`, and inserts the singleton
row into `key_checks` (`id = TRUE`).

The `key_checks` table is protected by two triggers
(`migrations/2026-11-12-120000-0000_key_checks`):

- `key_checks_fixed` (`BEFORE UPDATE OR DELETE FOR EACH ROW`)
- `key_checks_fixed_truncate` (`BEFORE TRUNCATE FOR EACH STATEMENT`)

Both triggers raise `check_violation` (`the key checks are written once, by the first boot`). On
every subsequent boot, `keys::check` opens all four ciphertexts and recomputes the blind-index tag.
If any `CIPHER_KEY_*` or `BLIND_INDEX_KEY` differs from the values recorded on first boot,
`serialmint` aborts startup before serving traffic.

Never disable `key_checks_fixed` or overwrite `key_checks` to work around a wrong key: existing
encrypted columns, TOTP secrets, audit logs, and blind indexes in PostgreSQL would become
unreadable or unmatchable.

### Custody Practices

- Store an offline, encrypted copy of all six secrets separate from PostgreSQL backups (for
  example, split across an M-of-N quorum or stored in a dedicated KMS/HSM vault).
- Store `MINT_SEED` with the same physical and operational rigor as the LND wallet seed: losing
  `MINT_SEED` prevents signing or verifying Cashu keysets derived from it.
- Verify secret backups periodically by booting a staging instance against a restored database
  snapshot and confirming `the keys are the database's` and `the keysets are ready` in boot logs.

## 2. Coordinated PostgreSQL and LND Backup and Restore

`serialmint` coordinates incoming Lightning invoice settlements with LND using three singleton
tables in PostgreSQL:

- `lightning_node`: stores the 33-byte compressed `identity_pubkey` of the bound LND node.
- `lightning_cursor`: stores the strictly monotonic `settle_index` of the last processed settled
  LND invoice.
- `lightning_settlement_sync`: stores `synced_at`, the latest timestamp at which `serialmint`
  confirmed settlement sync with LND. `expire-quotes` refuses to purge unpaid expired mint quotes
  past `synced_at` minus the grace window so paid invoices are never dropped before settlement.

### What to Back Up

1. **PostgreSQL**:
   - Enable continuous WAL archiving with periodic `pg_basebackup` snapshots so you can perform
     Point-In-Time Recovery (PITR) to the latest committed transaction.
   - Never restore an older PostgreSQL snapshot than necessary: rolling PostgreSQL backwards
     loses spent-proof records (`proofs`) and can allow ecash double-spends.
2. **LND**:
   - Back up the 24-word `aezeed` cipher seed offline.
   - Continuously back up `channel.backup` (Static Channel Backup / SCB) immediately on every
     channel open and close.
   - Do **not** restore a stale `channel.db` from a backup: broadcasting an outdated channel state
     triggers Lightning penalty transactions and loss of channel funds.

### Cold Snapshot Order (Planned Maintenance)

When taking a coordinated cold snapshot of both hosts:

1. Stop all `serialmint` pods cleanly (`SIGTERM`) so active requests drain within `DRAIN_SECONDS`.
2. Snapshot PostgreSQL while no writes are in flight.
3. Back up LND's `channel.backup` (and optionally stop LND before snapshotting its volume).
4. Start LND, wait until synced to chain, then start `serialmint`.

### Disaster Restore Order (Host Loss)

1. **Restore LND first**:
   - Recover LND from its 24-word `aezeed` seed and latest `channel.backup` (SCB). This safely
     triggers channel force-closes and recovers funds on-chain without penalty risk.
   - Wait for LND to finish chain sync and wallet recovery, and export fresh `LND_TLS_CERT` and
     `LND_MACAROON` credentials if needed.
2. **Restore PostgreSQL**:
   - Restore the latest `pg_basebackup` and replay all available WAL segments (PITR) to recover
     the most recent committed state.
3. **Verify secrets**:
   - Confirm `MINT_SEED`, all four `CIPHER_KEY_*` variables, and `BLIND_INDEX_KEY` match the
     original deployment.
4. **Reconcile LND node identity and cursor**:
   - If LND was replaced with a **different** node (`identity_pubkey` changed), `serialmint` will
     refuse to boot until you follow
     [Section 3](#3-intentional-lnd-node-migration-and-cursor-reset).
   - If LND was recovered from `aezeed` + SCB with the **same** `identity_pubkey`, its new
     `channel.db` resets LND's internal `settle_index` counter to `0` even though `identity_pubkey`
     still matches. You **must** still reset `lightning_cursor` and `lightning_settlement_sync`
     using the SQL transaction in Section 3 after confirming no pre-outage invoices remain unpaid.
5. **Start `serialmint` and verify**:
   - Confirm startup logs report `migrated`, `the keys are the database's`,
     `the keysets are ready`, and `LND is reachable`.
   - Check `/healthz` and run solvency verification (`check-solvency` cron).

## 3. Intentional LND Node Migration and Cursor Reset

### Why `serialmint` Aborts on `identity_pubkey` Mismatch

During startup, `serialmint` calls LND `GetInfo`, reads `identity_pubkey`, and verifies it against
`lightning_node` inside a `SERIALIZABLE NOT DEFERRABLE` transaction before binding any sockets or
starting `leader` and `crons`.

- On first boot (or first boot after upgrading to this schema), `serialmint` records the
  connected node's `identity_pubkey` in `lightning_node`.
- On subsequent boots, `serialmint` succeeds if `identity_pubkey` matches and aborts immediately
  with both the expected and observed hex public keys if they differ.

This prevents silent missed settlements that occur when `lightning_cursor.settle_index` from an
old LND node is higher than the new LND node's `settle_index` counter.

### Planned Migration Procedure

Follow these steps to migrate an existing mint to a new LND node safely:

1. **Drain new traffic**:
   - Stop routing new mint and melt quote creation requests to `serialmint` (for example, at your
     reverse proxy or load balancer).
2. **Wait for in-flight quotes to settle or expire**:
   - Keep `serialmint` running with `settle-mint-invoices` and `settle-pending-melts` enabled
     until no active quotes remain on the old LND node.
   - Verify in PostgreSQL that no live unpaid mint quotes or pending melt quotes remain:

     ```sql
     SELECT count(*) AS active_unpaid_mint_quotes
     FROM mint_quotes
     WHERE request IS NOT NULL
       AND paid_at IS NULL
       AND expires_at > now();

     SELECT count(*) AS pending_melt_quotes
     FROM melt_quotes
     WHERE pending_at IS NOT NULL
       AND paid_at IS NULL;
     ```

   - Wait until both counts are `0` (and any paid mint quotes have settled on the old LND node).
3. **Stop all `serialmint` pods**:
   - Send `SIGTERM` to every `serialmint` pod and wait for clean exit.
4. **Update LND connection configuration**:
   - Point `LND_ENDPOINT`, `LND_TLS_CERT`, and `LND_MACAROON` to the new LND node.
5. **Reset the LND binding and cursor in PostgreSQL**:
   - Execute the reset inside a single `SERIALIZABLE` transaction so `lightning_node`,
     `lightning_cursor`, and `lightning_settlement_sync` are cleared atomically:

     ```sql
     BEGIN ISOLATION LEVEL SERIALIZABLE;
     DELETE FROM lightning_node;
     DELETE FROM lightning_cursor;
     DELETE FROM lightning_settlement_sync;
     COMMIT;
     ```

   - Clearing `lightning_settlement_sync` ensures `expire-quotes` pauses purging until the new LND
     node completes its first settlement sync.
6. **Start `serialmint` and verify**:
   - Start `serialmint`. On boot it records the new node's `identity_pubkey` in `lightning_node`
     (`binding=Recorded`) and subscribes to settled invoices starting from `settle_index = 0`.
   - Confirm `LND is reachable` in startup logs, verify `/healthz`, and re-enable external traffic.

## 4. Admin Lockout Recovery

`serialmint` intentionally does not provide offline password or TOTP reset CLI subcommands so that
all credential changes remain bound to authenticated sessions and encrypted admin audit logs.

All offline admin CLI commands read the admin email from the first line of `stdin` and load only
their scoped environment variables (no `MINT_SEED` or `LND_*` required).

### Scenario A: Lost Passkey (Password and TOTP Still Available)

Remove live passkeys for the admin account and terminate its active sessions:

```sh
printf 'admin@example.com\n' | serialmint admin remove-passkeys
```

Required environment variables: `DATABASE_URL`, `BLIND_INDEX_KEY`.

The admin can then sign in again using password and TOTP.

### Scenario B: Locked Admin with Another Active Granter Available

If another active admin still holds `GrantPermission`, deactivate the locked account from the host
(or have the other granter provision a replacement admin):

```sh
printf 'locked-admin@example.com\n' | serialmint admin deactivate
```

Required environment variables: `DATABASE_URL`, `BLIND_INDEX_KEY`.

### Scenario C: Sole Admin Lost Password or TOTP Device

`serialmint admin create --solo` grants all admin permissions at creation, but it refuses to run
if any active admin still holds `GrantPermission`
(`admin create --solo: an active admin already holds GrantPermission`).

To recover from a sole-admin lockout without disturbing database encryption or audit logs:

1. **Deactivate the locked granter account(s)**:

   ```sh
   printf 'locked-admin@example.com\n' | serialmint admin deactivate
   ```

   Required environment variables: `DATABASE_URL`, `BLIND_INDEX_KEY`.

   This ends all active sessions for the locked admin and marks the account deactivated while
   preserving historical encrypted audit logs.

2. **Bootstrap a replacement solo admin**:

   Use a distinct email address (admin emails remain unique across deactivated accounts):

   ```sh
   printf 'recovery-admin@example.com\n' | serialmint admin create --solo
   ```

   Required environment variables: `DATABASE_URL`, `BLIND_INDEX_KEY`, `CIPHER_KEY_SENSITIVE`,
   `CIPHER_KEY_REGULAR`, `CIPHER_KEY_TOTP`, `CIPHER_KEY_ADMIN_LOG`.

   The command verifies `key_checks`, prints the generated one-time password to `stdout`, and
   grants all admin permissions to the new account.

3. **Complete first sign-in**:
   - Sign in with the printed password (`serialmint admin sign-in`), immediately rotate the
     password (`serialmint admin change-password`), and enrol a new TOTP device
     (`serialmint admin totp`).
