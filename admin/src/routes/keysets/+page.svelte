<script lang="ts">
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import { api } from '#lib/api/client.ts';
	import { UserError } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { dateTime, number, short } from '#lib/format.ts';
	import type { Keyset } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { wholeNumber } from '#lib/parse.ts';
	import { Loaded } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const FEE_MAX = 100_000;
	const INDEX_MAX = 999;

	const keysets = new Loaded(async (signal) => (await api().listKeysets({}, { signal })).keysets);

	let rotating = $state.raw<Keyset | null>(null);
	let fee = $state('');
	let feeError = $state<string | null>(null);
	const id = $props.id();
	const feeId = `${id}-fee`;
	const feeErrorId = `${id}-fee-error`;
	let active = $derived(keysets.data?.find(({ status }) => status.case === 'active'));
	let newFee = $derived.by(() => {
		const parsed = wholeNumber(fee);
		return parsed !== null && parsed <= BigInt(FEE_MAX) ? Number(parsed) : null;
	});

	onMount(() => {
		if (session.can('ListKeysets')) void keysets.refresh();
		return keysets.stop;
	});

	function open(keyset: Keyset) {
		fee = String(keyset.inputFeePartsPerThousand);
		feeError = null;
		rotating = keyset;
	}

	function validateFee(): boolean {
		if (fee.trim() === '') {
			feeError = 'Enter an input fee in ppk.';
			return false;
		}
		if (newFee === null) {
			feeError = `Enter a whole number from 0 to ${number(FEE_MAX)}.`;
			return false;
		}
		feeError = null;
		return true;
	}

	async function rotate(proof: Proof) {
		if (rotating === null || newFee === null) throw new UserError('Check the input fee.');
		const made = await api().rotateKeyset({
			unit: { case: 'sat', value: {} },
			inputFee:
				newFee === 0 ? { case: 'zero', value: {} } : { case: 'partsPerThousand', value: newFee },
			expectedActiveKeysetId: rotating.keysetId,
			proof
		});
		rotating = null;
		notice.show(`Keyset ${made.keysetId} is active now.`);
		await keysets.refresh();
	}
</script>

<PageHead
	title="Keysets"
	about="The keys the mint signs ecash with. One is active; ecash from the others stays spendable."
>
	{#if active && session.can('RotateKeyset')}
		<button
			type="button"
			class="primary"
			disabled={active.derivationIndex >= INDEX_MAX}
			onclick={() => active && open(active)}
		>
			Rotate keyset
		</button>
	{/if}
</PageHead>

<Gate needs="ListKeysets">
	<section class="card" aria-label="All keysets">
		<Loadable
			of={keysets}
			what="keysets"
			empty={(all) => all.length === 0}
			nothing="The mint has no keyset yet. It makes one when it first starts."
		>
			{#snippet children(all)}
				<div class="scroll">
					<table>
						<thead>
							<tr>
								<th scope="col">Keyset</th>
								<th scope="col">Status</th>
								<th scope="col">Unit</th>
								<th scope="col" class="num">Index</th>
								<th scope="col" class="num">Input fee</th>
								<th scope="col">Created</th>
								<th scope="col">Deactivated</th>
							</tr>
						</thead>
						<tbody>
							{#each all as keyset (keyset.keysetId)}
								<tr>
									<td><Identifier value={keyset.keysetId} label="keyset ID" /></td>
									<td>
										{#if keyset.status.case === 'active'}
											<Badge tone="good">Active</Badge>
										{:else}
											<Badge>Inactive</Badge>
										{/if}
									</td>
									<td>{keyset.unit.case ?? 'unknown'}</td>
									<td class="num">{keyset.derivationIndex}</td>
									<td class="num">{number(keyset.inputFeePartsPerThousand)} ppk</td>
									<td class="when">{dateTime(keyset.createdAt)}</td>
									<td class="when">
										{keyset.status.case === 'deactivatedAt' ? dateTime(keyset.status.value) : '–'}
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/snippet}
		</Loadable>
	</section>
	<p class="small soft">
		The input fee is in parts per thousand (ppk): 100 ppk charges 1 sat for every 10 proofs spent,
		rounded up.
	</p>
</Gate>

{#if rotating !== null}
	<ConfirmDialog
		title="Rotate the keyset?"
		confirmLabel="Rotate keyset"
		danger
		stepUp="passkey"
		validate={validateFee}
		onconfirm={rotate}
		onclose={() => (rotating = null)}
	>
		{#snippet effect()}
			<p>
				The mint makes a new keyset and signs all new ecash with it. Keyset
				<span class="serial">{short(rotating?.keysetId ?? '')}</span> stops signing at once and can't
				be made active again.
			</p>
			<p>Ecash already out stays spendable, at the fee it was made with.</p>
		{/snippet}
		<div class="field">
			<label for={feeId}>Input fee for the new keyset, in ppk</label>
			<input
				id={feeId}
				type="text"
				inputmode="numeric"
				autocomplete="off"
				required
				aria-invalid={feeError !== null ? 'true' : undefined}
				aria-describedby={feeError !== null ? feeErrorId : undefined}
				bind:value={fee}
				oninput={() => (feeError = null)}
			/>
			{#if feeError !== null}
				<p id={feeErrorId} class="field-error">{feeError}</p>
			{/if}
			<small>
				From 0 to {number(FEE_MAX)}. It is {number(rotating.inputFeePartsPerThousand)} ppk now.
			</small>
		</div>
	</ConfirmDialog>
{/if}
