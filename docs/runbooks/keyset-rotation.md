# Keyset Rotation Runbook

Use this runbook to rotate the active Cashu keyset for key hygiene or to change the input fee.
See [Fee Updates](fee-updates.md) for first boot and fee calculations.

## Prerequisites

- Your active admin account needs both of these permissions.
  - `/serialmint.admin.v1.AdminService/ListKeysets`
  - `/serialmint.admin.v1.AdminService/RotateKeyset`
- The CLI sends passwords, second factors and session tokens over plaintext gRPC. Connect on
  trusted loopback or through an encrypted tunnel. Check the destination before signing in.
  The CLI reads `ADMIN_GRPC_SOCKET` from the process environment, then `.env.override`, then
  `.env`. To override it, put `--endpoint <ip:port>` after `admin` and before the subcommand.
- Sign in with `serialmint admin sign-in <email>`. If the CLI prints `password_must_change: true`,
  run `serialmint admin change-password` before continuing.
- Use the same endpoint and session file for every command. The CLI chooses the session path
  from `--session-file` (before the subcommand), `SERIALMINT_ADMIN_SESSION`,
  `$XDG_RUNTIME_DIR/serialmint-admin.token`, or `$HOME/.config/serialmint/admin.token`, in that
  order.

## Pre-Flight Checks

1. List the keysets.

   ```sh
   serialmint admin keysets list
   ```

   An initial keyset looks like this.

   ```text
   01... unit=sat index=0 fee_ppk=0 state=active created_at=2026-12-01T00:00:00Z
   ```

2. Record the active `sat` keyset ID, derivation index and `fee_ppk`. Decide whether to keep the
   fee or change it. Each unit has indexes `0..=999`. Each rotation uses the next index.
   Stop if the active index is 999. Further rotation returns `RESOURCE_EXHAUSTED`.

## Rotate the Active Keyset

Use `serialmint admin keysets rotate --input-fee <ppk> [--unit sat]` with an integer in
`0..=100000` parts per thousand. Omitting `--input-fee` fails before contacting the server.
To keep the current fee, pass the exact value from the active row. This example preserves
the fee only if the active row shows `fee_ppk=50`.

```sh
serialmint admin keysets rotate --input-fee 50
```

### Confirmation and Step-Up Auth

1. The CLI calls `ListKeysets` again and prompts on stderr. For example, when keeping a fee
   of 50 ppk at index 1, the prompt looks like this with the ID shortened.

   ```text
   Rotate active sat keyset 01... (index 1, fee_ppk=50) to new fee_ppk=50? Type yes to confirm:
   ```

   Compare the ID, index and both fees with your plan. A rotation since your pre-flight check
   can change the current fee. Type `yes` only if everything matches. Any other answer stops
   before the CLI calls `RotateKeyset`.

2. Enter your password. If enrolled, use a fresh six-digit TOTP or an unused recovery code.
   If you just signed in with TOTP, wait for the next code. Leave the second prompt blank
   if you have no TOTP enrollment.

   ```text
   Password:
   TOTP or recovery code (leave blank if not enrolled):
   ```

3. On success, the server deactivates the old keyset and inserts the new one in a single
   `SERIALIZABLE NOT DEFERRABLE` PostgreSQL transaction. Record the CLI output for verification.

   ```text
   rotated to <new_keyset_id> index=<next_index> fee_ppk=<target>
   ```

## Concurrency and Failure Modes

- The CLI sends the ID from the confirmation prompt as `expected_active_keyset_id`. If the
  active keyset has changed, the server returns `FAILED_PRECONDITION` with
  `expected_active_keyset_id: the active keyset has already changed`. List keysets again and
  reassess the fee before retrying.
- If the connection drops or the result is unclear, check `serialmint admin keysets list`
  before retrying. The transaction may have committed. Running the command again fetches a
  fresh ID and can rotate a second time.
- New output requests must use the active keyset. A pending melt can still return change
  signed under the keyset selected before rotation. Existing proofs remain spendable under
  their original fee schedule.
- A committed rotation has a successful `rotate_keyset` entry in `admin_user_auth_attempts`.
  A stale ID or exhausted index can stop rotation before that entry is written. The admin
  audit log separately stores the redacted RPC request body encrypted with
  `CIPHER_KEY_ADMIN_LOG`.

## Multi-Pod Verification (5-Second Cache TTL)

1. Run `serialmint admin keysets list` and match the new ID, index and `fee_ppk` to the CLI
   output. The new row must show `state=active`. The previous row must show `state=inactive`
   and a `deactivated_at` timestamp.
2. The admin list and `/v1/keysets` read PostgreSQL directly. The rotating pod refreshes its
   active keyset cache immediately. Other pods can serve cached `/v1/keys` data for up to
   5 seconds (`ACTIVE_METADATA_AGE_MAX`). Wait at least 5 seconds before checking each pod.
3. Address each pod directly, bypassing the load balancer. Replace the example URL with
   that pod's reachable REST address.

   ```sh
   pod_url=http://127.0.0.1:8080
   curl -fsS "$pod_url/v1/keysets"
   curl -fsS "$pod_url/v1/keys"
   ```

   In `/v1/keysets`, verify the new ID has `active: true` and the previous ID has
   `active: false`. In `/v1/keys`, expect only the new active ID. Check the new
   `input_fee_ppk` in both responses against the recorded fee.
