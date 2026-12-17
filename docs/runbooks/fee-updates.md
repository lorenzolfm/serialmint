# Fee Updates Runbook

Use this runbook to configure a non-zero input fee after first boot or to change the fee on a
running `serialmint` deployment.

## Why Fee Changes Require Keyset Rotation

When the `keysets` table is empty, `boot()` creates the first `sat` keyset at derivation index
0 with `input_fee_ppk = 0` (`InputFeePartsPerThousand::ZERO`). Restarting the mint preserves
existing keysets and their fees.

The NUT-02 v2 keyset ID is 33 bytes with version byte `0x01`. `derive_v2` hashes the
denomination public keys and unit, including the fee field only when the fee is non-zero.
Changing the fee changes the ID. Always rotate to change fees. Editing a stored fee in
place would leave an ID that fails verification at startup.

## Choose the Fee

The CLI and PostgreSQL accept integers in `0..=100000` parts per thousand (ppk). Each input
proof contributes its original keyset's `input_fee_ppk`. For a swap or melt, the mint adds
these contributions, divides by 1,000 and rounds up once to whole sats.

| Fee in ppk | Total for 1 input | Total for 10 inputs at that rate |
| --- | --- | --- |
| 0 | 0 sat | 0 sat |
| 100 | 1 sat | 1 sat |
| 1000 | 1 sat | 10 sat |
| 100000 | 100 sat | 1000 sat |

A change affects proofs issued under the new keyset. Returning to zero leaves the original
fee on existing proofs. Each change uses one derivation index, even when restoring an earlier
rate. Index 999 is the last available index.

## Procedure

1. Follow the [rotation prerequisites](keyset-rotation.md#prerequisites). Use a trusted local
   connection or an encrypted tunnel for the plaintext admin gRPC endpoint. Sign in with
   `ListKeysets` and `RotateKeyset` permissions and complete any required password change.
2. Inspect the active keyset ID, `fee_ppk` and derivation `index`.

   ```sh
   serialmint admin keysets list
   ```

   On first boot, expect `index=0 fee_ppk=0 state=active`. Stop if the active index is 999.
3. Choose **one** command for the intended fee. Every rotation requires `--input-fee`.

   This example sets the fee to 50 ppk.

   ```sh
   serialmint admin keysets rotate --input-fee 50
   ```

   This example returns the fee to zero.

   ```sh
   serialmint admin keysets rotate --input-fee 0
   ```

4. Check the current ID, index, old fee and target fee in the prompt. If they match your
   plan, type `yes` and complete
   [step-up authentication](keyset-rotation.md#confirmation-and-step-up-auth).
   If the result is unclear, [check the active ID](keyset-rotation.md#concurrency-and-failure-modes)
   before retrying.
5. Record the new ID, index and fee. Follow the
   [multi-pod checks](keyset-rotation.md#multi-pod-verification-5-second-cache-ttl) to verify
   the new `fee_ppk` in the admin list and `input_fee_ppk` on each pod after the 5-second
   cache lifetime.
