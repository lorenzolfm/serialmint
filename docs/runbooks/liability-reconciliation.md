# Liability Reconciliation Runbook

Use this procedure when `check-solvency` fails, `serialmint.solvency.solvent` reports `0`,
`serialmint.solvency.uncovered_deficit_satoshis` or `serialmint.solvency.ledger_anomalies` is
nonzero, `serialmint.solvency.deficit_satoshis` stays elevated during a channel force-close,
`serialmint.solvency.reserve_check_errors` increases, `serialmint.paying_account.balance_satoshis`
approaches exhaustion, `serialmint.paying_account.check_errors` increases, or
`serialmint.mint.quote.liabilities_full` increases.

Never edit `blind_signatures`, `proofs`, `keyset_balance_deltas`, `mint_quotes`, `melt_quotes`,
or `outbox` rows directly. Do not run automated reserve rebalancing or automated proof unlocking.
Treat every real shortfall or ledger anomaly as an incident until reconciled.

## Before you start

- Use matching CLI and server versions on every pod. Check the destination before signing in.
  Use [HTTPS](../../README.md#grpc-operator-subcommands), trusted loopback, or an encrypted tunnel.
- Sign in with `serialmint admin sign-in <email>`. Use the same endpoint and session file
  throughout. Complete any required password change first.
- Check permissions under `/serialmint.admin.v1.AdminService/`. Reconciliation needs `GetSolvency`
  and `ListCrons`. Checking in-flight melts needs `ListPendingMelts` and `ListDeadMessages`.
  Pausing or resuming mint/melt traffic needs `GetControls` and
  `SetControls`. Audit verification needs `ListAdminLogs`.
- Ensure the LND macaroon grants `offchain:read` and either `onchain:read` or
  `uri:/lnrpc.Lightning/WalletBalance`. Without wallet access, on-chain reserves are unavailable
  and solvency status is reported as `unknown`.
- Confirm you are querying the mint's own LND node and network.

## 1. Capture the current solvency snapshot and cron status

Run both commands and save the timestamped output to your incident record:

```sh
serialmint admin crons list
serialmint admin solvency
```

In `serialmint admin crons list`, inspect the `check-solvency` line:

- `last_run=failure` with `error=mint is insolvent: deficit_satoshis=..., ledger_anomalies=...,`
  `uncovered_deficit_satoshis=...` confirms the scheduled check recorded an insolvency failure.
- `last_run=failure` with an LND RPC or permission error indicates a degraded reserve lookup
  rather than a confirmed shortfall. It does not rule out a ledger anomaly, so still check
  `ledger_anomalies` in `serialmint admin solvency`, which is reported without LND.

In `serialmint admin solvency`, inspect each section:

- `status`: `solvent` (including `limbo-covered` when timelocked closing channels cover the liquid
  deficit), `insolvent` (with `reserves`, `liabilities`, `deficit`, and `uncovered_deficit` when
  limbo funds partially cover the gap), or `unknown`.
- `reserves`: `channel_local` plus `onchain_confirmed` equals `total`.
- `excluded from reserves`: `channel_pending_open`, `channel_unsettled`, `channel_limbo`, and
  `onchain_unconfirmed`. These are excluded from liquid `reserves.total`; `channel_limbo` counts
  only toward `uncovered_deficit` coverage while force-closed channels wait out their timelock.
- `paying_account`: remaining `litd` paying-account budget (`<N> sat`) when `LND_PAY_MACAROON` is
  configured and reachable, `unset` when no paying macaroon is configured, or `unavailable` when
  the `litd` lookup failed.
- `liabilities_max`: configured `MINT_LIABILITIES_MAX` cap (`<N> sat`), or `<none>` when uncapped.
- `liabilities`: `outstanding_ecash` plus `paid_unminted_quotes` equals `total`.
- `pending melts backed by outstanding ecash`: `pending_melt_amount` and
  `pending_melt_fee_reserve`. Pending melts lock proofs that remain in `outstanding_ecash`, so
  these lines are informational and are not added to `liabilities.total` a second time.
- `keysets`: per-keyset `issued`, `spent`, and `outstanding` satoshis.
- `ledger_anomalies`: lists any keyset where `spent > issued` with `excess_spent`.

## 2. Triage transient Postgres-versus-LND sampling discrepancies

PostgreSQL and LND are sampled in separate calls. A small, short-lived deficit can appear while
funds are in motion between states:

- **In-flight melts**: LND deducts `channel_local` as soon as an HTLC is sent, while PostgreSQL
  keeps the melt proofs in `outstanding_ecash` until settlement. Check `pending_melt_amount`,
  `pending_melt_fee_reserve`, and `channel_unsettled`, then inspect pending melts:

  ```sh
  serialmint admin melts list-pending
  ```

- **Force-closed channels in limbo**: Inspect `channel_limbo` in `serialmint admin solvency` and
  `serialmint.channel_limbo_satoshis` first. When `channel_limbo` covers the liquid gap, `status`
  reports `solvent (limbo-covered; ...)` and `check-solvency` succeeds with a warning log while
  `deficit` continues to reflect the liquid shortfall. If `uncovered_deficit` is still nonzero or
  you need per-channel timelock maturities, fall back to `lncli pendingchannels`.

- **Pending channel openings and unconfirmed on-chain funds**: Funds locked in opening channels
  (`channel_pending_open`) or unconfirmed UTXOs (`onchain_unconfirmed`) are excluded from both
  liquid `reserves.total` and limbo coverage until confirmed. Compare `uncovered_deficit` against
  these excluded balances and verify on LND:

  ```sh
  lncli channelbalance
  lncli walletbalance
  lncli pendingchannels
  ```

- **Mint invoice settlement lag**: A recently settled Lightning invoice increases LND reserves
  before `settle-mint-invoices` credits `paid_unminted_quotes` (this causes a temporary surplus,
  not a deficit, unless combined with an outgoing melt).

Wait one to two `check-solvency` intervals (5 to 10 minutes) or until pending melts and
confirmations settle, then rerun `serialmint admin solvency`.

- If `status` returns to `solvent` (`deficit=0 sat` and `ledger_anomalies: none`), document the
  transient cause (pending melt IDs, channel txids, or unconfirmed txids) and close triage.
- If a pending melt remains stuck after LND settlement or failure, follow the
  [stuck-melts runbook](stuck-melts.md).
- If the deficit persists with no matching pending melts, pending channels, or unconfirmed funds,
  treat it as a real shortfall and escalate immediately (see section 5).

## 3. Handle degraded LND states (`ChannelOnly` and `Unavailable`)

When LND reserve collection fails, `check-solvency` increments
`serialmint.solvency.reserve_check_errors` with `reason=wallet_unavailable` or
`reason=unavailable` and marks the cron run `failure`. `serialmint.solvency.ledger_anomalies`
still updates, because it needs only PostgreSQL. The other gauges, including
`serialmint.solvency.solvent` and `serialmint.solvency.deficit_satoshis`, keep exporting their
last values, so do not read them as current until the reserve check recovers. The exceptions are
`serialmint.channel_balance_satoshis`, which still updates on `wallet_unavailable`, and the
paying-account and liability-cap series in section 6, which don't depend on the reserve check.

| Condition | `admin solvency` output | Metric `reason` |
| --- | --- | --- |
| `ChannelOnly` | `reserves: unavailable`, `channel_balance_satoshis` set | `wallet_unavailable` |
| `Unavailable` | `reserves: unavailable`, `channel_balance: unavailable` | `unavailable` |

- `ChannelOnly` (`wallet_unavailable`): `WalletBalance` failed or the macaroon lacks
  `onchain:read` / `uri:/lnrpc.Lightning/WalletBalance`.
- `Unavailable` (`unavailable`): LND is unreachable, TLS/cert validation failed, or the
  `ChannelBalance` or `PendingChannels` RPC failed.

Diagnose the LND failure without modifying ledger state:

1. Run `serialmint doctor` with the server's configuration to check LND reachability, TLS
   certificate validity, node identity binding, and macaroon permissions.
2. For `wallet_unavailable` (`ChannelOnly`), verify the macaroon includes
   `uri:/lnrpc.Lightning/WalletBalance` or `onchain:read`, and check LND logs for wallet lock or
   chain-sync errors.
3. For `unavailable`, verify network connectivity to `LND_ENDPOINT`, LND process health, and
   `LND_TLS_CERT` expiration.
4. Once `serialmint doctor` passes, rerun `serialmint admin solvency` and confirm `status` is no
   longer `unknown` and `check-solvency` returns `last_run=success` on its next run.

### Proactive LND TLS certificate monitoring and zero-downtime rotation

Every running `serialmint` process exports the OpenTelemetry gauge
`serialmint.lnd.tls_certificate_remaining_seconds` (unit `s`), reporting remaining validity until
`not_after` for the soonest-expiring valid pinned certificate in `LND_TLS_CERT` (or `0` when no
pinned certificate is currently valid). The server also runs a periodic expiry check that logs a
`WARN` within 30 days of expiration and an `ERROR` once expired. Alert when
`serialmint.lnd.tls_certificate_remaining_seconds` drops below 30 days (`2592000` seconds) so
rotation happens well before an outage.

`LND_TLS_CERT` accepts one or two distinct base64-encoded PEM `CERTIFICATE` blocks. To rotate the
LND TLS certificate without downtime:

1. **Pin both certificates and roll `serialmint`**: Concatenate the current and next LND PEM
   certificates, base64-encode the two-cert bundle into `LND_TLS_CERT`, validate the configuration
   with `serialmint doctor`, and roll `serialmint` pods. New pods pass `lnd.probe()` against the
   current LND certificate.
2. **Rotate LND to the next certificate**: Replace the TLS certificate and key on LND and restart
   or reload LND. Live `serialmint` pods authenticate the next certificate seamlessly because it is
   already pinned in the bundle.
3. **Remove the old certificate and roll `serialmint`**: Replace `LND_TLS_CERT` with only the new
   base64-encoded PEM certificate, confirm `serialmint doctor` passes without stale-pin warnings,
   and roll `serialmint` pods again.

### Proactive PostgreSQL TLS CA monitoring and zero-downtime rotation

When `DATABASE_TLS_CERT` is configured, every running `serialmint` process exports the
OpenTelemetry gauge `serialmint.database.tls_certificate_remaining_seconds` (unit `s`), reporting
remaining validity until `not_after` for the soonest-expiring currently valid certificate in
`DATABASE_TLS_CERT` (or `0` when zero certificates are currently valid). When `DATABASE_TLS_CERT`
is unset, system native roots are used and this gauge is not emitted. The server observes the CA
bundle at startup and on an hourly interval, logging a `WARN` when the soonest active certificate
expires within 30 days or when expired certificates remain in the bundle alongside active ones,
and an `ERROR` when zero certificates are currently valid. Alert when
`serialmint.database.tls_certificate_remaining_seconds` drops below 30 days (`2592000` seconds)
so rotation happens before the CA expires. PostgreSQL connections check the server certificate's
dates but not the dates of the CAs in `DATABASE_TLS_CERT`: a CA in the bundle stays trusted after
it expires, until you remove it.

That gauge says nothing about whether connections use TLS. For that, the server counts the
PostgreSQL connections it opens over TCP in the OpenTelemetry counter
`serialmint.database.connections_opened` (unit `{connection}`), which Prometheus shows as
`serialmint_database_connections_opened_total`. It needs no `DATABASE_TLS_CERT`. Alert when it is
above `0` for `connection.transport` `plaintext` and `connection.target` `remote`. When
`DATABASE_URL` allows plaintext to a remote host (`sslmode=prefer` or `sslmode=disable`), the
server also logs one `WARN` at boot, and `postgres_tls` in `serialmint doctor` warns. With
`sslmode=prefer`, its detail says what a live connection got:

- `negotiated TLS`: the server offers TLS. Set `sslmode=require` to rule out plaintext.
- `fell back to plaintext`: the server declined TLS. Enable TLS on it first, because
  `sslmode=require` can't connect until then.
- `live TLS state unknown`: the check failed, for the reason it gives. If that is
  `invalid peer certificate`, the server does offer TLS, but its certificate failed verification.
  For `UnknownIssuer`, set `DATABASE_TLS_CERT` to a bundle with the CA that signed it.

`DATABASE_TLS_CERT` accepts an arbitrary N-certificate base64-encoded PEM `CERTIFICATE` bundle up
to 256 KiB. `serialmint doctor` assesses each certificate individually, passing when an active CA
is paired with a pre-staged future CA, warning when expired legacy CAs remain or an active CA
expires within 30 days, and failing when zero certificates are currently valid. A malformed bundle
fails `environment` and leaves `postgres_tls` as `skip`. To rotate the PostgreSQL CA without
downtime:

1. **Bundle the active and next CAs and roll `serialmint`**: Concatenate the active and next
   PostgreSQL CA PEM certificates, base64-encode the bundle into `DATABASE_TLS_CERT`, validate
   with `serialmint doctor`, and roll `serialmint` pods. `postgres_tls` must pass or warn. It
   warns when the active CA expires within 30 days, and the gauge follows that CA until step 3.
2. **Rotate PostgreSQL to certificates signed by the next CA**: Update the PostgreSQL server
   certificate and reload or restart PostgreSQL. Live `serialmint` pods trust both CAs in the
   bundle and reconnect without interruption.
3. **Remove the retired CA and roll `serialmint`**: Replace `DATABASE_TLS_CERT` with only the
   active CA bundle, confirm `serialmint doctor` passes without expired-certificate warnings, and
   roll `serialmint` pods again.

## 4. Investigate spent-exceeds-issued ledger anomalies

`features::solvency` marks the mint `insolvent` whenever `ledger_anomalies > 0`, even if
`reserves.total >= liabilities.total` (`deficit=0 sat`). A ledger anomaly means a keyset's
recorded `spent` satoshis exceed its recorded `issued` satoshis (`excess_spent > 0`).

1. Capture the full `serialmint admin solvency` output, including every `anomaly keyset=...` line.
2. Inspect server logs for `mint ledger anomaly detected: spent proofs exceed issued signatures`
   and `mint solvency check failed`, noting the affected `keyset_id`, `issued_satoshis`,
   `spent_satoshis`, and `excess_spent_satoshis`.
3. Check for recent keyset rotations, restores, or unscheduled database operations (see the
   [disaster recovery runbook](disaster-recovery.md) if a backup restore occurred).
4. Check `serialmint.mint.settled_without_quote` and `serialmint admin messages list-dead` for
   related settlement anomalies.
5. Escalate to engineering and security leads with the preserved logs and snapshots. Do not
   delete proofs, fabricate blind signatures, or alter `keyset_balance_deltas` to clear the alert.

## 5. Escalate persistent shortfalls

If a deficit remains unexplained after sections 2 and 3, or if section 4 confirms a ledger anomaly:

1. Immediately pause new minting and melting across all pods using the runtime circuit breakers
   so liabilities cannot grow while investigating:

   ```sh
   serialmint admin controls set --mint-disabled true --melt-disabled true --yes \
     --motd "Mint and melt temporarily paused for maintenance"
   serialmint admin controls get
   ```

   `--yes` skips the confirmation that `controls set` asks for before it stops minting or
   melting. Without a terminal, the command refuses to stop them unless you pass it. To check
   the endpoint and the changes first, run the command on its own without `--yes`.
   Every `controls set` also asks for your password and an authenticator or recovery code. The
   admin web page's Controls screen makes the same changes with a passkey.
   `motd` in the output is the runtime override. `effective_motd` is the message wallets see.
   While minting or melting is stopped, `serialmint doctor` warns under `operational_controls`.

   Pausing rejects new mint quotes (`20003`), new melt quotes, and new melts (`20010`) and
   updates `GET /v1/info` across all pods without restarting. Already-paid mint quotes, in-flight
   melt replays, and NUT-03 swaps remain available.

   While paused, each pod exports the gauge `serialmint.operational_controls.disabled` as `1` for
   `control` `mint` and `melt`, and logs the warning `circuit breakers are active` if it restarts.
   Its alert keeps firing until you resume in step 6. Silence it only for a limited time.
2. Preserve the full `serialmint admin solvency`, `serialmint admin crons list`,
   `serialmint admin melts list-pending`, and `lncli` outputs.
3. Check LND routing fees, force-closed channels (`lncli pendingchannels`), and on-chain sweep
   transactions for unexpected fee drains.
4. Compare `serialmint.total_reserves_satoshis`, `serialmint.channel_limbo_satoshis`,
   `serialmint.total_liabilities_satoshis`, `serialmint.solvency.deficit_satoshis`, and
   `serialmint.solvency.uncovered_deficit_satoshis` over time to identify when the deficit
   started.
5. Escalate with the timeline before taking any funding or operational mitigation.
6. After reconciliation confirms `serialmint admin solvency` exits `0` (`status=solvent` with
   zero ledger anomalies), re-enable minting and melting and clear the maintenance MOTD:

   ```sh
   serialmint admin controls set --mint-disabled false --melt-disabled false --clear-motd
   serialmint admin controls get
   ```

   Resuming asks for no confirmation. Check that `motd` is `<none>`. `effective_motd` then shows
   the `MINT_MOTD` that wallets see again, or `<none>` if it isn't set.

   Each pod keeps refusing new quotes and melts until its cached controls refresh. That is
   usually immediate, but takes about 30 seconds if the pod misses the notification.
   `serialmint admin controls get` reads the database, not that cache. `GET /v1/info` on a pod
   shows what the pod has cached, and so does its `serialmint.operational_controls.disabled`.
   Check that it is back at `0` for `mint` and `melt` on every pod.

## 6. Triage paying-account budgets and liability caps

Every 5 minutes, `check-solvency` also reads the balance of the optional `litd` paying account
(`LND_PAY_MACAROON`) and exports the optional liability cap (`MINT_LIABILITIES_MAX`). Neither
changes the solvency status.

- **Paying-account budget drops toward exhaustion**: `check-solvency` exports the balance as
  `serialmint.paying_account.balance_satoshis`. Invoices that wallets pay don't refill the account,
  so it only goes down until you credit it. A melt fails with HTTP `503 Service Unavailable` as
  soon as the balance can't cover its amount and fee reserve, so alert well above `0`.
  1. Run `serialmint admin solvency` and inspect `paying_account` alongside `reserves.total` and
     `liabilities.total`.
  2. Check pending melts (`serialmint admin melts list-pending`) and recent melt volume to confirm
     normal outflow versus unexpected drain.
  3. If the outflow is normal, credit the account as in
     [The paying account is empty](stuck-melts.md#the-paying-account-is-empty), with no more than
     the mint may lose. Then rerun `serialmint admin solvency`, and confirm that
     `serialmint.paying_account.balance_satoshis` recovers on the next `check-solvency` run. With
     several pods, only the pod that ran it shows the new balance.
- **Paying-account lookup errors**: When the lookup fails, `check-solvency` increments
  `serialmint.paying_account.check_errors` and logs the warning `the paying account's balance is
  unavailable` with the cause. The cron run doesn't fail and `serialmint.solvency.solvent` doesn't
  change. `serialmint.paying_account.balance_satoshis` keeps its last exported value until lookups
  recover, so don't read it as current.
  1. Run `serialmint admin solvency` to confirm `paying_account: unavailable`. If `reserves` is
     unavailable too, start with section 3.
  2. Run `serialmint doctor` and check `litd` / LND health and network reachability. `serialmint
     doctor` verifies `offchain:write`, `offchain:read`, and a live `ChannelBalance` read with
     `LND_PAY_MACAROON`, and fails `lnd_probe` on error.
  3. If `lnd_probe` reports missing scopes, grant both `offchain:write` and `offchain:read` on
     `LND_PAY_MACAROON` (the macaroon of a `litd` account includes both). If it reports a custom
     caveat middleware rejection, verify `litd` is running and `LND_ENDPOINT` reaches it.
  4. Once `litd` responds, confirm `serialmint admin solvency` shows `paying_account: <N> sat` and
     `serialmint.paying_account.check_errors` stops increasing.
- **Liability-cap utilization and saturation**: `check-solvency` exports the cap as
  `serialmint.liabilities_max_satoshis`, so dashboards and alerts can compare it with
  `serialmint.total_liabilities_satoshis`. Without a cap, only the latter is exported. The server
  refuses a mint quote whose amount would take liabilities past the cap, increments
  `serialmint.mint.quote.liabilities_full` and logs a warning with `amount_satoshis`. So a large
  quote can be refused while smaller ones still fit. Quotes that were already out can still be paid
  and minted, so liabilities can end up above the cap.
  Both the cap and a manual mint pause answer HTTP `400` with Cashu error code `20003`. The cap's
  detail is `minting this amount would pass the mint's limit on outstanding ecash`, and a pause's
  is `minting is disabled`. In metrics, compare `serialmint.mint.quote.liabilities_full` with
  `serialmint.operational_controls.disabled`.
  1. Run `serialmint admin solvency` and compare `liabilities.total` against `liabilities_max`, and
     run `serialmint admin controls get` to confirm minting is not manually paused.
  2. Decide whether the cap is intentionally holding exposure steady while users melt or whether
     raising `MINT_LIABILITIES_MAX` is appropriate.
  3. Before raising `MINT_LIABILITIES_MAX`, confirm liquid reserves (`reserves.total`), inbound
     channel capacity, and paying-account headroom (`paying_account`) can safely back the higher
     limit, then update configuration and roll pods.

## 7. Verify audit logs

Confirm that your reconciliation queries and any circuit breaker changes were recorded in the
encrypted admin audit log:

```sh
serialmint admin logs list --method GetSolvency --method ListCrons \
  --method SetControls --page-size 50
```

Match the session and timestamps of your commands and verify `code=OK`. Use `--before <next_before>`
to page through older entries if needed.
