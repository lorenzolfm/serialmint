<script lang="ts">
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MeltDialog from '#lib/components/MeltDialog.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api } from '#lib/api/client.ts';
	import { ago, dateTime, plural, sats } from '#lib/format.ts';
	import { OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import type { PendingMelt, PendingMeltCursor } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const melts = new Paged<PendingMelt, PendingMeltCursor>(async (after, signal) => {
		const answer = await api().listPendingMelts({ after }, { signal });
		return { rows: answer.melts, next: answer.nextAfter };
	});

	const RELEASABLE: ReadonlySet<OutboxState> = new Set([
		OutboxState.DEAD,
		OutboxState.EXPIRED,
		OutboxState.FINISHED
	]);

	let picked = $state.raw<{ melt: PendingMelt; way: 'settle' | 'release' } | null>(null);
	let canReconcile = $derived(session.can('ReconcileStuckMelt'));
	let stuck = $derived(
		melts.rows?.filter((melt) => melt.outboxState !== OutboxState.LIVE).length ?? 0
	);

	onMount(() => {
		if (session.can('ListPendingMelts')) void melts.refresh();
		return melts.stop;
	});

	async function done(told: string) {
		picked = null;
		notice.show(told);
		await melts.refresh();
	}
</script>

{#snippet state(melt: PendingMelt)}
	{#if melt.outboxState === OutboxState.LIVE}
		<Badge>Being paid</Badge>
		<p class="small soft">Delivery is queued or retrying. Wait for it.</p>
	{:else if melt.outboxState === OutboxState.DEAD}
		<Badge tone="bad">Stuck: retries ran out</Badge>
		<p class="small soft">Revived {plural(melt.deadRevivals ?? 0, 'time')}.</p>
	{:else if melt.outboxState === OutboxState.EXPIRED}
		<Badge tone="bad">Stuck: delivery expired</Badge>
	{:else if melt.outboxState === OutboxState.FINISHED}
		<Badge tone="warn">Sent, no result yet</Badge>
		<p class="small soft">LND may still be paying it.</p>
	{:else}
		<Badge tone="warn">Unknown state</Badge>
	{/if}
{/snippet}

<PageHead
	title="Melts"
	about="Withdrawals to Lightning that hold their ecash until the payment ends one way or the other."
>
	{#if session.can('ListPendingMelts')}
		<RefreshButton
			loading={melts.first.loading}
			loadedAtMilliseconds={melts.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={melts.refresh}
		/>
	{/if}
</PageHead>

<Gate needs="ListPendingMelts">
	<div class="live-slot" role="status" aria-atomic="true">
		{#if stuck > 0}
			<p class="banner warn">
				{plural(stuck, 'melt')} may need you. Look up the payment in LND first.
			</p>
		{/if}
	</div>
	<section class="card" aria-label="Pending melts">
		<Loadable
			of={melts.first}
			what="pending melts"
			empty={(page) => page.rows.length === 0}
			nothing="No melt is pending. Every withdrawal has ended."
			retry={melts.refresh}
		>
			{#snippet children(page)}
				<ScrollRegion label="Pending melts table">
					<table>
						<thead>
							<tr>
								<th scope="col">Payment hash</th>
								<th scope="col" class="num">Amount</th>
								<th scope="col" class="num">Fee reserve</th>
								<th scope="col">Pending since</th>
								<th scope="col">State</th>
								{#if canReconcile}<th scope="col" class="end">Actions</th>{/if}
							</tr>
						</thead>
						<tbody>
							{#each page.rows as melt (melt.id)}
								<tr>
									<th scope="row">
										<Identifier value={melt.paymentHash} label="payment hash for melt {melt.id}" />
										<p class="small soft">Melt {melt.id}, message {melt.payMessageId}</p>
									</th>
									<td class="num">{sats(melt.amount)}</td>
									<td class="num">{sats(melt.feeReserve)}</td>
									<td>
										{ago(melt.pendingAt)}
										<p class="small soft when">{dateTime(melt.pendingAt)}</p>
									</td>
									<td>{@render state(melt)}</td>
									{#if canReconcile}
										<td class="end">
											<div class="row acts">
												<button
													type="button"
													class="compact"
													aria-label="Settle melt {melt.id}"
													onclick={() => (picked = { melt, way: 'settle' })}
												>
													Settle
												</button>
												{#if RELEASABLE.has(melt.outboxState)}
													<button
														type="button"
														class="compact"
														aria-label="Release melt {melt.id}"
														onclick={() => (picked = { melt, way: 'release' })}
													>
														Release
													</button>
												{/if}
											</div>
										</td>
									{/if}
								</tr>
							{/each}
						</tbody>
					</table>
				</ScrollRegion>
			{/snippet}
		</Loadable>
		<MoreRows of={melts} />
	</section>
</Gate>

{#if picked !== null}
	<MeltDialog melt={picked.melt} way={picked.way} ondone={done} onclose={() => (picked = null)} />
{/if}

<style>
	.acts {
		flex-wrap: nowrap;
		justify-content: end;
	}
	.live-slot:empty {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
		white-space: nowrap;
	}
</style>
