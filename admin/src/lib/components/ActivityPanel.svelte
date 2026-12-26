<script lang="ts">
	import { resolve } from '$app/paths';
	import BarChart from '#lib/components/BarChart.svelte';
	import Stat from '#lib/components/Stat.svelte';
	import { day, number, plural, roundUp, sats } from '#lib/format.ts';
	import type { GetActivityResponse } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const focusableScrollRegion = { tabindex: 0 } as const;

	let { activity }: { activity: GetActivityResponse } = $props();

	let top = $derived(
		roundUp(activity.days.flatMap((one) => [one.mintedSatoshis, one.meltedSatoshis]))
	);
	let minted = $derived(
		activity.days.map((one) => ({
			label: day(one.start),
			value: one.mintedSatoshis,
			detail: plural(one.mints, 'mint')
		}))
	);
	let melted = $derived(
		activity.days.map((one) => ({
			label: day(one.start),
			value: one.meltedSatoshis,
			detail: plural(one.melts, 'melt')
		}))
	);

	function sum(values: readonly bigint[]): bigint {
		return values.reduce((total, value) => total + value, 0n);
	}
</script>

<div class="stack">
	{#if activity.errors}
		{const { failedCronRuns, deadMessages, unavailablePayments } = $derived(activity.errors)}
		<section class="stack">
			<h2>Errors</h2>
			<dl class="tiles">
				<Stat
					label="Failed cron runs, last 24 h"
					value={number(failedCronRuns)}
					tone={failedCronRuns > 0n ? 'bad' : 'plain'}
				/>
				<Stat
					label="Dead messages now"
					value={number(deadMessages)}
					tone={deadMessages > 0n ? 'bad' : 'plain'}
				/>
				<Stat
					label="Melts LND couldn't take, last 24 h"
					value={number(unavailablePayments)}
					tone={unavailablePayments > 0n ? 'bad' : 'plain'}
				/>
			</dl>
			<p class="row small">
				{#if session.can('ListCrons')}<a href={resolve('/crons')}>See crons</a>{/if}
				{#if session.can('ListDeadMessages')}
					<a href={resolve('/messages')}>See dead messages</a>
				{/if}
				{#if session.can('ListPendingMelts')}<a href={resolve('/melts')}>See melts</a>{/if}
			</p>
		</section>
	{/if}

	<section class="card stack">
		<div>
			<h2>Volume, last {plural(activity.days.length, 'day')}</h2>
			<p class="soft small">
				{sats(sum(activity.days.map((one) => one.mintedSatoshis)))} minted and
				{sats(sum(activity.days.map((one) => one.meltedSatoshis)))} melted.
			</p>
		</div>
		{#if top === 0n}
			<p class="soft quiet">Nobody minted or melted in this time.</p>
		{:else}
			<div class="charts">
				<BarChart title="Minted" unit="sat" bars={minted} {top} />
				<BarChart title="Melted" unit="sat" bars={melted} {top} />
			</div>
			<details>
				<summary>Show as a table</summary>
				<div
					class="scroll"
					role="region"
					aria-label="Daily volume table"
					{...focusableScrollRegion}
				>
					<table>
						<thead>
							<tr>
								<th scope="col">Day (UTC)</th>
								<th scope="col" class="num">Mints</th>
								<th scope="col" class="num">Minted</th>
								<th scope="col" class="num">Melts</th>
								<th scope="col" class="num">Melted</th>
								<th scope="col" class="num">Routing fees</th>
							</tr>
						</thead>
						<tbody>
							{#each activity.days.toReversed() as one (one.start?.seconds)}
								<tr>
									<td>{day(one.start)}</td>
									<td class="num">{number(one.mints)}</td>
									<td class="num">{sats(one.mintedSatoshis)}</td>
									<td class="num">{number(one.melts)}</td>
									<td class="num">{sats(one.meltedSatoshis)}</td>
									<td class="num">{sats(one.meltFeesSatoshis)}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			</details>
		{/if}
	</section>
</div>

<style>
	.tiles {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
		gap: 12px;
	}
	.charts {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 420px), 1fr));
		gap: 24px 32px;
	}
	.quiet {
		padding: 20px 0;
		text-align: center;
	}
	summary {
		font-weight: 600;
		font-size: 14px;
		cursor: pointer;
	}
</style>
