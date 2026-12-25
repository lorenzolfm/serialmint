<script lang="ts">
	import { api } from '#lib/api/client.ts';
	import { UserError } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { plural, sats } from '#lib/format.ts';
	import { OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import type {
		PendingMelt,
		ReconcileStuckMeltResponse
	} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { hex32, reasonGiven, wholeNumber } from '#lib/parse.ts';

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

	let ready = $derived(
		checked &&
			reasonGiven(reason) &&
			(way === 'release' || (hex32(preimage) !== null && wholeNumber(fee) !== null))
	);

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
	{ready}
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
		<label class="field">
			<span>Payment preimage</span>
			<input
				type="text"
				class="serial"
				autocomplete="off"
				spellcheck="false"
				required
				bind:value={preimage}
			/>
			<small>64 hex characters, from the settled payment in LND.</small>
		</label>
		<label class="field">
			<span>Routing fee paid, in sat</span>
			<input type="text" inputmode="numeric" autocomplete="off" required bind:value={fee} />
			<small>Round millisats up. The reserve was {sats(melt.feeReserve)}.</small>
		</label>
	{/if}
	<label class="field">
		<span>Reason, kept in the admin log</span>
		<textarea required maxlength="1024" bind:value={reason}></textarea>
	</label>
	<label class="choice">
		<input type="checkbox" bind:checked />
		<span>
			{way === 'settle'
				? 'I checked in LND that this payment succeeded.'
				: 'I checked in LND that this payment failed for good.'}
		</span>
	</label>
</ConfirmDialog>

<style>
	.hash {
		overflow-wrap: anywhere;
	}
</style>
