# Stuck Melts Runbook

Use this procedure when a melt stays `PENDING` and `settle-pending-melts` cannot resolve it.
Never edit quotes, proofs or outbox rows directly. Unlocking proofs after payment can let a
wallet spend the same funds twice. Keep the proofs locked whenever the payment is uncertain.

`settle-pending-melts` runs every 10 seconds and reconciles up to 50 pending melts per slot in
`(pending_at, id)` round-robin order. An in-memory keyset cursor moves past each page as its run
starts and wraps back to the oldest pending melts after the last page. A run that fails or times
out does not hold back the next page; its unresolved melts are tried again after the wrap. Newer
melts that exceed the 4-second synchronous payment wait are still reached automatically even when
50 or more older melts stay unresolved.

On one pod, a full sweep of `N` pending melts takes roughly `ceil(N / 50) * 10` seconds, in
addition to the 15-second minimum pending age. Any pod can claim a slot, not only the leader, and
each pod keeps its own cursor, so with several pods a sweep can take up to that long times the
number of pods. Restarting a pod resets its cursor to the oldest pending melt.

A run that leaves another page for later logs `has_more=true`, and the run on the last page logs
`has_more=false`. If `has_more=true` keeps coming back, more than 50 melts are pending and the
backlog warrants the inspection below.

## Before you start

- Use matching CLI and server versions on every pod. Check the destination before signing in.
  Use [HTTPS](../../README.md#grpc-operator-subcommands), trusted loopback or an encrypted tunnel.
- Sign in with `serialmint admin sign-in <email>`. Use the same endpoint and session file
  throughout. Complete any required password change first.
- Check permissions under `/serialmint.admin.v1.AdminService/`. Triage needs
  `ListPendingMelts` and `ListDeadMessages`. Retrying needs `ReviveMessage`. Dismissing a
  non-melt or historical dead message needs `DismissMessage`. Manual recovery needs fresh
  authentication and either `ReconcileStuckMelt` for recovery by ID or `ResolvePendingMelt`
  for recovery by digest. Audit verification needs `ListAdminLogs`.
- `messages revive`, `messages dismiss`, `melts reconcile` and `melts resolve` ask you to type
  `yes` when stdin and stderr are terminals. If either is redirected, pass `--yes`, or the command
  stops before it sends a request. `--yes` skips only that question: `melts reconcile` and
  `melts resolve` still ask for step-up, and for the preimage with `--settle`.
- Add `--json` to any of them for one JSON object on stdout, for example to keep in the incident
  ticket. Prompts and errors stay on stderr. The object's `outcome` is `revived`, `dismissed`,
  `settled` or `failed`. `failed` means that the melt was marked failed and its proofs released.
  When the command itself fails, it exits with status 1 and prints no JSON.
- Coordinate with other operators so nobody revives a message during recovery. Use the mint's
  own LND node and network. The recovery RPC relies on your verification of the payment.

## 1. Identify the pending attempt

```sh
serialmint admin melts list-pending
```

Record the quote `id`, `quote_digest`, `state_version`, `hash`, `pending_at`, `pay_message_id`,
`outbox_state` and any `dead_revivals`. To follow `next_after`, repeat the command with
`--after <next_after>` using the `<seconds>:<nanos>:<id>` token printed on the previous page (pass
`--json` for structured output). Each page holds up to 100 melts.

| Outbox state | Meaning and next step |
| --- | --- |
| `live` | Delivery is queued, claimed or retrying. Wait. The RPC refuses to unlock proofs. |
| `dead` | Delivery exhausted its retries. Inspect the message below. |
| `expired` | Delivery expired. This is unexpected for a lasting melt payment message. |
| `finished` | No outbox row remains. LND may still be processing the payment. |
| `unspecified` | Stop and check CLI and server versions. |

For a dead message, match its ID to `pay_message_id` and check `attempts`, `revivals` and
`error`. Check that the JSON payload's `quote_digest_hex` and `state_version` match the pending
row. Use `--after <next_after>` on subsequent pages. The message itself has no expiry.
Check invoice expiry separately before any retry.

```sh
serialmint admin messages list-dead --address melt-pay-requested
```

## 2. Verify the payment on LND

Use the exact payment hash from the pending row. Keep the output private.

```sh
lncli trackpayment --json <payment_hash>
```

- For `IN_FLIGHT` or `INITIATED`, wait. The worker can finish its outbox message after the
  four-second dispatch timeout while the payment continues.
- For `SUCCEEDED`, allow automatic settlement first. If it stalls, verify the preimage and
  fee for the matching payment and follow the settlement procedure below.
- For `FAILED`, check that the failure belongs to this attempt. Automatic recovery ignores
  failures created more than five seconds before `pending_at`. The message must be inactive
  before the lookup and still have the same state and revival count when proofs are released.
- If `TrackPaymentV2` returns gRPC `NotFound`, the cron releases proofs and resets the quote
  to `UNPAID` only if the message was already dead before the lookup and is still dead with
  the same revival count. A retry or revival during lookup requires a fresh check.
- A dispatch that LND did not confirm within four seconds is retried, and each retry looks the
  payment up first. The last try only looks it up, so a message never dies right after a dispatch.
  Once the invoice expires, retries stop paying and release the proofs one minute after expiry
  if LND reports `NotFound` or `FAILED`. Both waits record the error `an earlier melt payment
  dispatch may still reach the lightning node`. Find the original LND error in the logs.
- A payment with status `UNKNOWN` stays pending even when the message is dead. Investigate
  missing history, lookup errors, mismatched preimages and stale failures on the node.
  Absence from a payment list cannot establish failure. Escalate unresolved discrepancies.

### The paying account is empty

With an `LND_PAY_MACAROON` from a litd account, a melt that the account can't cover isn't stuck: it
fails at once, its proofs are released, and the wallet gets HTTP 503. The pod logs `the paying
macaroon's account can't cover the melt or litd is down`, and
`serialmint_lightning_call_duration_seconds_count` rises with `error_type="payment_unavailable"`.

Check that litd is up, then check the balance and credit the account:

```sh
litcli accounts list
litcli accounts credit <account_id> <satoshis>
```

Credit it with no more than the mint may lose. Melts work again without a restart. A melt can stay
`PENDING` if an earlier dispatch wasn't confirmed, because litd may still reserve its amount. Its
message keeps retrying, so follow the steps in this runbook for it.

## 3. Retry delivery only if safe

For a transient error on a dead message, confirm the invoice is still valid and LND has
neither paid it nor retained an active payment. If retrying is appropriate, run the following
command, type `yes` at the confirmation prompt, then return to step 1. A revival can dispatch
another payment attempt.

```sh
serialmint admin messages revive <pay_message_id>
```

From a script, after the same checks:

```sh
serialmint admin messages revive <pay_message_id> --yes --json
```

## 4. Reconcile a verified outcome

Refresh the pending list. If the message ID, outbox state or revival count changed, restart
verification. Check the amount, quote ID, message ID and payment hash before proceeding.
Use a nonblank ticket reference or explanation of at most 1024 bytes. Keep secrets out of
the reason because audit readers can see it.

### Settle a successful payment

Use the same whole-satoshi fee as automatic settlement. Round `fee_msat` **up** to whole
satoshis and use the larger of that result and `fee_sat`. For example, 1500 millisatoshis
requires `--fee-paid 2`. Give an explicit `--fee-paid 0` for a free payment.

```sh
serialmint admin melts reconcile \
  --id <melt_id> \
  --pay-message-id <pay_message_id> \
  --payment-hash <payment_hash> \
  --settle --fee-paid <fee_satoshis> \
  --reason "<ticket or incident summary>"
```

Type `yes` after checking the confirmation, or pass `--yes` if you checked every value before
running the command. Enter the 64 lowercase hex digits of
`payment_preimage` at the hidden prompt. Complete step-up with your password and a fresh
second factor if enrolled. The mint verifies the preimage against the hash, signs applicable
NUT-08 change, spends the proofs, marks the quote paid and notifies watchers.

### Unlock a definitively failed payment

Proceed only after confirming that no payment succeeded or remains active for this attempt.
For a dead message use `--fail dead:<dead_revivals>`, for example `--fail dead:0` before
any revival. For a finished or expired message use `--fail finished` or `--fail expired`.

```sh
serialmint admin melts reconcile \
  --id <melt_id> \
  --pay-message-id <pay_message_id> \
  --payment-hash <payment_hash> \
  --fail dead:<dead_revivals> \
  --reason "<ticket or incident summary>"
```

Confirm with `yes`, or pass `--yes`, and complete step-up. The mint checks the attempt and locks
any remaining outbox row before releasing proofs, deleting pending change, returning the quote to
unpaid and notifying watchers.

### Resolve by digest and state version

With `ResolvePendingMelt`, use the following form after the same LND verification. Copy both
values from the pending row. For a failed payment replace `--settle --fee-paid <fee_satoshis>`
with `--fail dead:<dead_revivals>`, `--fail finished` or `--fail expired` as above. A revival
can change the dispatch without changing the quote version. Recheck both before confirming.

```sh
serialmint admin melts resolve <quote_digest> \
  --state-version <state_version> \
  --settle --fee-paid <fee_satoshis> \
  --reason "<ticket or incident summary>"
```

`--yes` and `--json` work as for `melts reconcile`. With `--json`, `change_count` is the number of
change signatures, or null for a failed melt. Enter any preimage only at the hidden prompt. If a
check fails, repeat triage.

## 5. Verify the result

Automatic and manual melt reconciliation delete any dead or expired `melt-pay-requested`
outbox row in the same transaction as the quote update. For a historical or non-melt dead
message that no longer needs retry, dismiss it through the audited admin command and type
`yes` at the confirmation prompt (the server rejects dismissing a message still referenced
by a pending melt):

```sh
serialmint admin messages dismiss <id> --reason "<ticket or incident summary>"
```

From a script, add `--yes`, and `--json` for structured output:

```sh
serialmint admin messages dismiss <id> --reason "<ticket or incident summary>" --yes --json
```

Then check the pending melts and the audit log:

```sh
serialmint admin melts list-pending
serialmint admin logs list --method ReconcileStuckMelt --method ResolvePendingMelt --page-size 100
```

Check all relevant pending pages for the original message ID. The same quote can be retried
with a new message ID. The log command lists both resolution methods, newest first. Match
the session and time of your request and check for `code=OK`. To read older entries, repeat
the same command with `--before <next_before>` using the cursor printed on the previous page.
The CLI shows metadata. The encrypted request retains the reason, decision and fee but
omits the preimage and password credentials. If the result is unclear or a precondition failed,
repeat triage before acting.

## Rollback

The down migration restores the previous permission domain and authentication enum. Once
a grant or authentication attempt uses the new values, rolling back the schema would reject
those records. Preserve the audit history and roll forward with a compatible build.
