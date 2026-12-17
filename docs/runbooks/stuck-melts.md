# Stuck Melts Runbook

Use this runbook when a Cashu melt quote stays in `PENDING` state and automatic reconciliation
(`settle-pending-melts`) does not settle or unlock it. Never edit `melt_quotes`, `proofs`, or
`outbox` directly with SQL.

## Prerequisites

- An authenticated admin session (`serialmint admin sign-in <email>`).
- Permissions for:
  - `/serialmint.admin.v1.AdminService/ListPendingMelts`
  - `/serialmint.admin.v1.AdminService/ListDeadMessages`
  - `/serialmint.admin.v1.AdminService/ReviveMessage`
  - `/serialmint.admin.v1.AdminService/ReconcileStuckMelt`
- Access to the mint's LND node (`lncli`) to verify actual Lightning payment state.

## Step 1: Triage Pending Melts

List pending melts and note `id`, `hash` (`payment_hash`), `pay_message_id`, and `outbox_state`:

```sh
serialmint admin melts list-pending
```

Possible `outbox_state` values:

- `live`: The outbox worker is still retrying payment dispatch. Wait for delivery to finish or
  move to `dead`/`expired`/`finished`. Do not force-fail a melt while `outbox_state=live`
  (`ReconcileStuckMelt --fail` refuses live outbox rows).
- `dead`: Outbox delivery exhausted retries. Inspect the dead message in Step 2.
- `expired`: The outbox row expired before delivery succeeded. Verify on LND (Step 3) before
  reconciling.
- `finished`: The outbox worker completed and deleted the outbox row. Note that `PayRequested`
  finishes the outbox row if LND reports `IN_FLIGHT` after the 4-second `PAY_REQUEST_CAP`;
  automatic reconciliation will not unlock a melt with `outbox_state=finished` when LND later
  reports `UNKNOWN`.

## Step 2: Inspect Dead Outbox Messages and Revive If Safe

If `outbox_state=dead`, inspect the dead message matching `pay_message_id`:

```sh
serialmint admin messages list-dead --address melt-pay-requested
```

Check `attempts`, `revivals`, `last_error`, and `expires_at`.

If the failure was transient (for example, temporary LND connectivity loss), the invoice has not
expired, and LND confirms no payment is in flight or succeeded (Step 3), revive the outbox
message to retry dispatch:

```sh
serialmint admin messages revive <pay_message_id>
```

## Step 3: Verify Payment State on LND

Before calling `melts reconcile`, always confirm the authoritative payment state on LND using
the melt's `payment_hash`:

```sh
lncli trackpaymentv2 <payment_hash>
```

Or inspect recent payments:

```sh
lncli listpayments --include_incomplete
```

Why a melt can remain permanently pending in `settle-pending-melts`:

1. `PreimageMismatch`: LND returned a preimage whose SHA-256 did not match `payment_hash`.
2. Stale `FAILED`: LND reported a failed payment whose `created_at + 5s < pending_at`.
3. `AlreadyDispatched` on `UNKNOWN`: The outbox row is `finished` (for example after the 4s
   `PAY_REQUEST_CAP` returned `IN_FLIGHT`), and LND now reports `UNKNOWN`.

Never reconcile as `--fail` if LND reports `IN_FLIGHT` or `SUCCEEDED`.

## Step 4: Resolve with Step-Up `melts reconcile`

### Case A: LND Confirmed `SUCCEEDED` (Settle)

Obtain the 64-character lowercase hex `payment_preimage` and `fee_sat` from LND, then run:

```sh
serialmint admin melts reconcile \
  --id <melt_id> \
  --payment-hash <payment_hash> \
  --settle \
  --preimage <payment_preimage_hex> \
  --fee-paid <fee_satoshis> \
  --reason "<ticket or incident summary>"
```

The mint verifies `SHA256(preimage) == payment_hash`, signs NUT-08 change outputs, marks the
proofs spent, marks the melt quote paid, notifies watchers, and records the action in the
encrypted admin audit log.

### Case B: LND Confirmed No Payment Succeeded or Is In Flight (Fail / Unlock)

Only after confirming on LND that no payment succeeded or remains in flight, and confirming
`outbox_state` is not `live`, run:

```sh
serialmint admin melts reconcile \
  --id <melt_id> \
  --payment-hash <payment_hash> \
  --fail \
  --reason "<ticket or incident summary>"
```

Confirm the interactive prompt and complete step-up authentication. The mint verifies the outbox
row is not `live`, deletes pending proofs and change outputs, bumps proof state versions, clears
the pending quote back to unpaid, notifies watchers, and records the action in the encrypted
admin audit log.

## Step 5: Verify Resolution and Audit Log

Confirm the melt no longer appears in pending melts and verify the audit log entry:

```sh
serialmint admin melts list-pending
serialmint admin logs list --page-size 10
```
