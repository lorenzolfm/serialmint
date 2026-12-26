<script lang="ts">
	import { api } from '#lib/api/client.ts';
	import { UserError } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Field from '#lib/components/Field.svelte';
	import { plural, sats } from '#lib/format.ts';
	import { OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import type {
		PendingMelt,
		ReconcileStuckMeltResponse
	} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { hex32, reasonProblem, wholeNumber } from '#lib/parse.ts';

	interface Props {
		melt: PendingMelt;
		way: 'settle' | 'release';
		ondone: (told: string) => Promise<void>;
		onclose: () => void;
	}

	let { melt, way, ondone, onclose }: Props = $props();

	let preimage = $state('');
	let fee = $state('');
	let reason = $state('');
	let checked = $state(false);
	let preimageError = $state<string | null>(null);
	let feeError = $state<string | null>(null);
	let reasonError = $state<string | null>(null);
	let checkedError = $state<string | null>(null);

	const checkedErrorId = $props.id();

	function validate(): boolean {
		if (way === 'settle') {
			preimageError = hex32(preimage) === null ? 'Enter 64 hex characters.' : null;
			feeError = wholeNumber(fee) === null ? 'Enter a whole number of satoshis.' : null;
		}
		reasonError = reasonProblem(reason);
		checkedError = checked ? null : 'Confirm that you checked this payment in LND.';
		return (
			preimageError === null && feeError === null && reasonError === null && checkedError === null
		);
	}

	function released() {
		switch (melt.outboxState) {
			case OutboxState.DEAD:
				return { case: 'failDeadRevivals', value: melt.deadRevivals ?? 0 } as const;
			case OutboxState.EXPIRED:
				return { case: 'failExpired', value: {} } as const;
			case OutboxState.FINISHED:
				return { case: 'failFinished', value: {} } as const;
			default:
				throw new UserError('This melt is still being paid, so its ecash stays locked.');
		}
	}

	function settled() {
		const secret = hex32(preimage);
		const paid = wholeNumber(fee);
		if (secret === null || paid === null) throw new UserError('Check the preimage and the fee.');
		return { case: 'settle', value: { preimage: secret, feePaidSatoshis: paid } } as const;
	}

	function told({ outcome }: ReconcileStuckMeltResponse): string {
		switch (outcome.case) {
			case 'settled': {
				const change = plural(outcome.value.changeCount, 'change signature');
				return `Melt ${melt.id} is settled. Its ecash is spent, and the mint made ${change}.`;
			}
			case 'failed':
				return `Melt ${melt.id} is released. Its ecash can be spent again.`;
			default:
				return `The mint didn’t say how melt ${melt.id} ended. Check the list.`;
		}
	}

	async function confirm(proof: Proof) {
		const answer = await api().reconcileStuckMelt({
			id: melt.id,
			expectedPaymentHash: melt.paymentHash,
			expectedPayMessageId: melt.payMessageId,
			reason,
			resolution: way === 'settle' ? settled() : released(),
			proof
		});
		await ondone(told(answer));
	}
</script>

<ConfirmDialog
	title={way === 'settle' ? 'Settle this melt as paid?' : 'Release this melt as failed?'}
	confirmLabel={way === 'settle' ? 'Settle melt' : 'Release ecash'}
	danger
	stepUp="passkey"
	{validate}
	onconfirm={confirm}
	{onclose}
>
	{#snippet effect()}
		{#if way === 'settle'}
			<p>
				This marks the {sats(melt.amount)} payment as made and spends the ecash that backs it, for good.
			</p>
			<p>If LND did not pay it, the holder loses that ecash.</p>
		{:else}
			<p>
				This unlocks the ecash behind the {sats(melt.amount)} payment, so its holder can spend it again.
			</p>
			<p class="banner bad">
				If LND paid it, or still can, the holder gets the money twice and the mint loses it.
			</p>
		{/if}
		<p class="small soft">
			Payment hash <span class="serial hash">{melt.paymentHash}</span>
		</p>
	{/snippet}
	{#if way === 'settle'}
		<Field
			label="Payment preimage"
			error={preimageError}
			hint="64 hex characters, from the settled payment in LND."
		>
			{#snippet children(control)}
				<input
					{...control}
					type="text"
					class="serial"
					autocomplete="off"
					spellcheck="false"
					required
					bind:value={preimage}
					oninput={() => (preimageError = null)}
				/>
			{/snippet}
		</Field>
		<Field
			label="Routing fee paid, in sat"
			error={feeError}
			hint="Round millisats up. The reserve was {sats(melt.feeReserve)}."
		>
			{#snippet children(control)}
				<input
					{...control}
					type="text"
					inputmode="numeric"
					autocomplete="off"
					required
					bind:value={fee}
					oninput={() => (feeError = null)}
				/>
			{/snippet}
		</Field>
	{/if}
	<Field label="Reason, kept in the admin log" error={reasonError}>
		{#snippet children(control)}
			<textarea
				{...control}
				required
				maxlength="1024"
				bind:value={reason}
				oninput={() => (reasonError = null)}></textarea>
		{/snippet}
	</Field>
	<div class="field">
		<label class="choice">
			<input
				type="checkbox"
				aria-invalid={checkedError !== null ? 'true' : undefined}
				aria-describedby={checkedError !== null ? checkedErrorId : undefined}
				bind:checked
				onchange={() => (checkedError = null)}
			/>
			<span>
				{way === 'settle'
					? 'I checked in LND that this payment succeeded.'
					: 'I checked in LND that this payment failed for good.'}
			</span>
		</label>
		{#if checkedError !== null}
			<p id={checkedErrorId} class="field-error">{checkedError}</p>
		{/if}
	</div>
</ConfirmDialog>

<style>
	.hash {
		overflow-wrap: anywhere;
	}
</style>
