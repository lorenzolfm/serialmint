# Fee Updates Runbook

Use this runbook to configure an initial non-zero input fee after first boot or to change the
input fee on a running `serialmint` deployment. For full rotation mechanics and failure modes,
see [Keyset Rotation](keyset-rotation.md).

## Why Fee Changes Require Keyset Rotation

- **First boot defaults to zero fees**: When `serialmint` boots against an empty `keysets` table,
  `boot()` derives and inserts the initial `sat` keyset at derivation index `0` with
  `input_fee_ppk = 0` (`InputFeePartsPerThousand::ZERO`). A newly booted mint always charges zero
  input fees until an operator rotates the keyset.
- **NUT-02 v2 keyset IDs are immutable**: `serialmint` uses NUT-02 v2 keyset IDs (33 bytes,
  version byte `0x01`). `derive_v2` hashes the unit, denomination public keys, and
  `input_fee_parts_per_thousand` directly into the keyset ID. Because the fee is cryptographically
  bound to the keyset ID, fees cannot be edited in place.
- **Valid fee bounds**: `input_fee_ppk` must be an integer in `0..=100000` parts per thousand
  (`ppk`), enforced by both the CLI and PostgreSQL:
  - `0`: zero input fee.
  - `100`: `0.1` sat per input proof (rounded up per Cashu NUT-02 fee calculation).
  - `1000`: `1` sat per input proof.
  - `100000`: `100` sat per input proof (maximum allowed).

## Prerequisites

- Admin account with `/serialmint.admin.v1.AdminService/ListKeysets` (`ListKeysets`) and
  `/serialmint.admin.v1.AdminService/RotateKeyset` (`RotateKeyset`) permissions.
- Active admin session (`serialmint admin sign-in <email>`) and reachable admin gRPC endpoint
  (`--endpoint <ip:port>` or `ADMIN_GRPC_SOCKET`).
- Step-up authentication credentials (admin password and TOTP/recovery code if enrolled).

## Procedure

1. Inspect the active keyset and its current `fee_ppk` and derivation `index`:

   ```sh
   serialmint admin keysets list
   ```

   On a newly booted mint, the initial keyset appears at `index=0 fee_ppk=0 state=active`.

2. Rotate to a new keyset with the desired `--input-fee <ppk>` (`0..=100000`). The `--input-fee`
   flag is required on every rotation to prevent accidental zero-fee resets.

   Example setting a 50 ppk input fee:

   ```sh
   serialmint admin keysets rotate --input-fee 50
   ```

   Example explicitly returning to zero fees:

   ```sh
   serialmint admin keysets rotate --input-fee 0
   ```

3. Review the confirmation prompt showing the current keyset ID, index, old `fee_ppk`, and new
   `fee_ppk`, then type `yes` to proceed.
4. Complete step-up authentication (password and TOTP or recovery code if enrolled).
5. Wait at least 5 seconds for sibling pods to refresh their active keyset metadata cache
   (`ACTIVE_METADATA_AGE_MAX = 5s`). Only the pod that handled the `RotateKeyset` RPC refreshes
   immediately.
6. Verify the new active keyset and fee:

   ```sh
   serialmint admin keysets list
   curl -fsS http://<pod-rest-socket>/v1/keysets
   curl -fsS http://<pod-rest-socket>/v1/keys
   ```

   Confirm the new keyset is `active` with the updated `fee_ppk` / `input_fee_ppk` across all
   pods.

## Operational Notes

- **Existing proofs**: Proofs already issued under the deactivated keyset remain valid to spend
  and are charged according to that keyset's original `input_fee_ppk`. New proofs are issued under
  the new active keyset.
- **Derivation index budget**: Each fee change consumes one derivation index out of the `0..=999`
  range per unit. Plan fee changes deliberately rather than rotating frequently.
- **Audit trail**: The rotation executes inside a `SERIALIZABLE NOT DEFERRABLE` transaction,
  records a `rotate_keyset` auth attempt, and writes an encrypted entry to the admin audit log
  (`CIPHER_KEY_ADMIN_LOG`).
