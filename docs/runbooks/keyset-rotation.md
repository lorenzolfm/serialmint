# Keyset Rotation Runbook

Use this runbook to rotate the active Cashu keyset on a running `serialmint` deployment for key
hygiene or alongside an input fee change. For fee-specific rules and initial post-boot fee setup,
see [Fee Updates](fee-updates.md).

## Prerequisites

- **Admin permissions**: Your admin account must hold both permissions:
  - `/serialmint.admin.v1.AdminService/ListKeysets` (`ListKeysets`)
  - `/serialmint.admin.v1.AdminService/RotateKeyset` (`RotateKeyset`)
- **Active admin session**: Sign in first with `serialmint admin sign-in <email>`. The CLI reads
  the session token from `--session-file`, `SERIALMINT_ADMIN_SESSION`,
  `$XDG_RUNTIME_DIR/serialmint-admin.token`, or `$HOME/.config/serialmint/admin.token` (in that
  order).
- **Admin gRPC endpoint**: Pass `--endpoint <ip:port>` or configure `ADMIN_GRPC_SOCKET` in the
  process environment, `.env.override`, or `.env`.
- **Step-up authentication**: `RotateKeyset` requires fresh step-up authentication. The CLI
  prompts for your admin password and, if TOTP is enrolled, a 6-digit TOTP code or recovery code.
  All rotation attempts are recorded in `admin_user_auth_attempts` (`kind = 'rotate_keyset'`) and
  in the encrypted admin audit log (`CIPHER_KEY_ADMIN_LOG`) with secrets redacted.

## Pre-Flight Checks

1. List all keysets to inspect the active keyset ID, derivation index, and current `fee_ppk`:

   ```sh
   serialmint admin keysets list
   ```

   Example output:

   ```text
   01... unit=sat index=0 fee_ppk=0 state=active created_at=2026-12-01T00:00:00Z
   ```

2. Note the active keyset's `fee_ppk` so you can pass the exact fee you intend during rotation.
3. Verify derivation index headroom. Each unit supports sequential derivation indexes `0..=999`
   (1,000 keysets total). If `index=999` is already active, rotation is not possible and the
   server returns `RESOURCE_EXHAUSTED`.

## Rotate the Active Keyset

Run `serialmint admin keysets rotate` with an explicit `--input-fee <ppk>` value (`0..=100000`
parts per thousand). Omitting `--input-fee` exits immediately with a usage error before
contacting the server so fees are never silently reset to zero.

```sh
serialmint admin keysets rotate --input-fee <ppk> [--unit sat]
```

To rotate for key hygiene while keeping the current fee, pass the `fee_ppk` observed from
`serialmint admin keysets list`:

```sh
serialmint admin keysets rotate --input-fee 50
```

### Confirmation and Step-Up Auth

1. The CLI queries `ListKeysets` to find the currently active `sat` keyset and prompts for
   confirmation on stderr:

   ```text
   Rotate active sat keyset <keyset_id> (index <index>, fee_ppk=<current>) to new \
   fee_ppk=<target>? Type yes to confirm:
   ```

   Type `yes` and press Enter. Any other input aborts without contacting `RotateKeyset`.

2. Complete step-up authentication when prompted:

   ```text
   Password:
   TOTP or recovery code (leave blank if not enrolled):
   ```

3. On success, the server commits the deactivation and new active keyset atomically in a
   `SERIALIZABLE NOT DEFERRABLE` PostgreSQL transaction and prints the new keyset to stdout:

   ```text
   rotated to <new_keyset_id> index=<next_index> fee_ppk=<target>
   ```

## Concurrency and Failure Modes

- **Optimistic concurrency (`expected_active_keyset_id`)**: The CLI sends the active keyset ID
  observed during the pre-rotation `ListKeysets` call as `expected_active_keyset_id`. If another
  operator rotates the keyset before your request commits, the server rejects the RPC with
  `FAILED_PRECONDITION` (`ActiveKeysetChanged`). Re-run `serialmint admin keysets list`, confirm
  the new state, and retry if still needed.
- **Derivation index cap (`0..=999`)**: Derivation indexes increment sequentially from `0` to
  `999` per unit. Once index `999` is active, `RotateKeyset` returns `RESOURCE_EXHAUSTED`.
- **Existing proofs**: Deactivating a keyset stops the mint from issuing new blind signatures
  under the old keyset, while existing proofs from inactive keysets remain verifiable and
  spendable.

## Multi-Pod Verification (5-Second Cache TTL)

Only the pod that handles the `RotateKeyset` gRPC call refreshes its in-memory active keyset
metadata cache immediately. Sibling pods continue serving their cached active keyset metadata
until `ACTIVE_METADATA_AGE_MAX` (5 seconds) expires.

1. Wait at least 5 seconds after the CLI prints `rotated to ...`.
2. Confirm the updated state via the admin CLI:

   ```sh
   serialmint admin keysets list
   ```

   Verify the previous keyset shows `state=inactive deactivated_at=...` and the new keyset shows
   `state=active` with the expected `index` and `fee_ppk`.

3. Verify public Cashu endpoints across every mint pod:

   ```sh
   curl -fsS http://<pod-rest-socket>/v1/keys
   curl -fsS http://<pod-rest-socket>/v1/keysets
   ```

   Every pod should now advertise only the new keyset as active with the expected `input_fee_ppk`.
