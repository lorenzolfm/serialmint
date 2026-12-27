<script lang="ts">
	import { resolve } from '$app/paths';
	import { untrack } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import Stat from '#lib/components/Stat.svelte';
	import { percent, sats, short } from '#lib/format.ts';
	import type { GetSolvencyResponse } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { balancedKeysets, owed, verdictOf } from '#lib/solvency.ts';
	import type { Verdict } from '#lib/solvency.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const NEARLY_FULL = 90;

	let { report }: { report: GetSolvencyResponse } = $props();

	let verdict = $derived(verdictOf(report));
	let debt = $derived(owed(report));
	let cap = $derived(report.liabilitiesMaxSatoshis);
	let used = $derived(cap === undefined ? null : percent(debt, cap));
	let room = $derived.by(() => {
		if (used === null) return { tone: 'warn', label: 'No cap set' } as const;
		if (used >= 100) return { tone: 'bad', label: 'Cap reached' } as const;
		if (used >= NEARLY_FULL) return { tone: 'warn', label: 'Nearly full' } as const;
		return { tone: 'good', label: 'Room left' } as const;
	});
	let balanced = $derived(balancedKeysets(report));
	let held = $derived(report.evaluation);
	let canControls = $derived(session.can('GetControls'));
	let canMelts = $derived(session.can('ListPendingMelts'));
	let canCrons = $derived(session.can('ListCrons'));
	let hasRecoveryLinks = $derived(canControls || canMelts || canCrons);
	let detailsOpen = $state(untrack(() => verdictOf(report).tone !== 'good'));
	let previousTone: Verdict['tone'] | null = null;

	$effect(() => {
		const tone = verdict.tone;
		if (previousTone === 'good' && tone !== 'good') {
			detailsOpen = true;
		}
		previousTone = tone;
	});

	let assets = $derived.by(() => {
		if (held) {
			return {
				value: sats(held.totalReservesSatoshis),
				note: 'Channels plus confirmed on-chain funds.',
				tone: 'plain' as const
			};
		}
		if (report.channelBalance.case === 'satoshis') {
			return {
				value: sats(report.channelBalance.value),
				note: 'Channels only. On-chain wallet balance is unavailable.',
				tone: 'plain' as const
			};
		}
		return {
			value: 'Unknown',
			note: 'LND reserves could not be read.',
			tone: 'bad' as const
		};
	});

	let account = $derived.by(() => {
		switch (report.payingAccount.case) {
			case 'payingAccountSatoshis':
				return {
					value: sats(report.payingAccount.value),
					note: 'What the mint can pay out from.',
					tone: 'plain' as const
				};
			case 'payingAccountUnavailable':
				return {
					value: 'Unknown',
					note: 'The litd account did not answer.',
					tone: 'bad' as const
				};
			default:
				return {
					value: 'No account',
					note: 'The mint pays from the whole node.',
					tone: 'plain' as const
				};
		}
	});
</script>

<div class="stack">
	<div class="banner {verdict.tone} verdict" role={verdict.tone === 'good' ? 'status' : 'alert'}>
		<h2>{verdict.title}</h2>
		<p>{verdict.text}</p>
		{#if verdict.tone !== 'good' && hasRecoveryLinks}
			<p class="row small actions">
				{#if canControls}<a href={resolve('/controls')}>Check controls</a>{/if}
				{#if canMelts}<a href={resolve('/melts')}>See pending melts</a>{/if}
				{#if canCrons}<a href={resolve('/crons')}>See crons</a>{/if}
			</p>
		{/if}
	</div>

	<dl class="tiles">
		<Stat label="Assets" value={assets.value} note={assets.note} tone={assets.tone} />
		<Stat
			label="Liabilities"
			value={sats(debt)}
			note="Ecash out, plus paid mints not claimed yet."
		/>
		<Stat label="litd account" value={account.value} note={account.note} tone={account.tone} />
		<Stat
			label="Held by pending melts"
			value={sats(report.pendingMeltAmountSatoshis + report.pendingMeltFeeReserveSatoshis)}
			note="Already counted as ecash out."
		/>
	</dl>

	<section class="card stack">
		<div class="between">
			<h2>Liabilities against the cap</h2>
			<Badge tone={room.tone}>{room.label}</Badge>
		</div>
		{#if used !== null && cap !== undefined}
			<div
				class="meter {room.tone}"
				role="meter"
				aria-valuemin="0"
				aria-valuemax="100"
				aria-valuenow={Math.min(used, 100)}
				aria-label="Share of the liability cap in use"
			>
				<div class={room.tone} style:width="{Math.min(used, 100)}%"></div>
			</div>
			<p>
				<strong>{sats(debt)}</strong> of {sats(cap)}, {used}%.
				<span class="soft">
					{debt >= cap ? 'The mint refuses new mint quotes.' : `${sats(cap - debt)} left to mint.`}
				</span>
			</p>
		{:else}
			<p>
				<strong>{sats(debt)}</strong> owed, with no limit.
				<span class="soft">Set <code>MINT_LIABILITIES_MAX</code> to limit it.</span>
			</p>
		{/if}
	</section>

	<details class="card" bind:open={detailsOpen}>
		<summary>Where the money is</summary>
		<div class="split">
			<div class="groups">
				<section class="group">
					<h3>Reserves</h3>
					<ScrollRegion label="Reserves">
						<table>
							<caption class="hush">Reserves</caption>
							<tbody>
								<tr>
									<th scope="row">In channels</th>
									<td class="num">
										{report.channelBalance.case === 'satoshis'
											? sats(report.channelBalance.value)
											: 'Unknown'}
									</td>
								</tr>
								{#if held}
									<tr>
										<th scope="row">On-chain, confirmed</th>
										<td class="num">{sats(held.onchainConfirmedSatoshis)}</td>
									</tr>
								{/if}
							</tbody>
						</table>
					</ScrollRegion>
				</section>
				{#if held}
					<section class="group">
						<h3>Excluded from reserves</h3>
						<ScrollRegion label="Excluded from reserves">
							<table>
								<caption class="hush">Excluded from reserves</caption>
								<tbody>
									<tr class="soft">
										<th scope="row">On-chain, unconfirmed</th>
										<td class="num">{sats(held.onchainUnconfirmedSatoshis)}</td>
									</tr>
									<tr class="soft">
										<th scope="row">Channels closing</th>
										<td class="num">
											{held.limbo ? sats(held.limbo.channelLimboSatoshis) : 'Unknown'}
										</td>
									</tr>
									<tr class="soft">
										<th scope="row">Channels opening</th>
										<td class="num">
											{held.channelPendingOpenSatoshis === undefined
												? 'Unknown'
												: sats(held.channelPendingOpenSatoshis)}
										</td>
									</tr>
									<tr class="soft">
										<th scope="row">Payments in flight</th>
										<td class="num">
											{held.channelUnsettledSatoshis === undefined
												? 'Unknown'
												: sats(held.channelUnsettledSatoshis)}
										</td>
									</tr>
								</tbody>
							</table>
						</ScrollRegion>
					</section>
				{/if}
				<section class="group">
					<h3>Liabilities</h3>
					<ScrollRegion label="Liabilities">
						<table>
							<caption class="hush">Liabilities</caption>
							<tbody>
								<tr>
									<th scope="row">Ecash out</th>
									<td class="num">{sats(report.totalOutstandingSatoshis)}</td>
								</tr>
								<tr>
									<th scope="row">Paid, not claimed yet</th>
									<td class="num">{sats(report.paidUnmintedSatoshis)}</td>
								</tr>
							</tbody>
						</table>
					</ScrollRegion>
				</section>
			</div>
			<section class="group">
				<h3>Ecash by keyset</h3>
				{#if balanced.length === 0 && report.ledgerAnomalies.length === 0}
					<p class="soft small empty">No keysets have issued ecash yet.</p>
				{:else}
					<ScrollRegion label="Ecash by keyset">
						<table>
							<caption class="hush">Ecash by keyset</caption>
							<thead>
								<tr>
									<th scope="col">Keyset</th>
									<th scope="col" class="num">Issued</th>
									<th scope="col" class="num">Spent</th>
									<th scope="col" class="num">Out</th>
								</tr>
							</thead>
							<tbody>
								{#each balanced as keyset (keyset.keysetId)}
									<tr>
										<td>
											<Identifier
												value={keyset.keysetId}
												label="keyset ID {short(keyset.keysetId)}"
											/>
										</td>
										<td class="num">{sats(keyset.issuedSatoshis)}</td>
										<td class="num">{sats(keyset.spentSatoshis)}</td>
										<td class="num">{sats(keyset.outstandingSatoshis)}</td>
									</tr>
								{/each}
								{#each report.ledgerAnomalies as keyset (keyset.keysetId)}
									<tr>
										<td>
											<Identifier
												value={keyset.keysetId}
												label="keyset ID {short(keyset.keysetId)}"
											/>
											<Badge tone="bad">Overspent</Badge>
										</td>
										<td class="num">{sats(keyset.issuedSatoshis)}</td>
										<td class="num bad">{sats(keyset.spentSatoshis)}</td>
										<td class="num bad">−{sats(keyset.excessSpentSatoshis)}</td>
									</tr>
								{/each}
							</tbody>
						</table>
					</ScrollRegion>
				{/if}
			</section>
		</div>
	</details>
</div>

<style>
	.verdict {
		padding: 18px 20px;
	}
	.verdict h2 {
		font: 400 26px / 1.15 var(--display);
	}
	.verdict p {
		margin-top: 4px;
		color: var(--ink);
	}
	.verdict .actions {
		margin-top: 10px;
		gap: 18px;
		color: inherit;
	}
	.verdict a {
		color: inherit;
		font-weight: 600;
	}
	.tiles {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
		gap: 12px;
	}
	.meter {
		height: 12px;
		border: 1px solid var(--control-line);
		border-radius: 999px;
		background: var(--track);
		overflow: hidden;
	}
	.meter.warn {
		background: var(--warn-wash);
	}
	.meter.bad {
		background: var(--bad-wash);
	}
	.meter div {
		height: 100%;
		background: var(--mark);
	}
	.meter div.warn {
		background: var(--warn);
	}
	.meter div.bad {
		background: var(--bad-fill);
	}
	summary {
		font-weight: 600;
		cursor: pointer;
	}
	.split {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 420px), 1fr));
		gap: 20px 32px;
		margin-top: 16px;
	}
	.groups {
		display: grid;
		gap: 20px;
		align-content: start;
		min-width: 0;
	}
	.group {
		min-width: 0;
	}
	.group h3 {
		margin-bottom: 6px;
		font-size: 13px;
		color: var(--soft);
	}
	.group th,
	.group td {
		padding: 10px 8px;
	}
	.group th:first-child,
	.group td:first-child {
		padding-left: 0;
	}
	.group th:last-child,
	.group td:last-child {
		padding-right: 0;
	}
	.empty {
		padding: 12px 0;
	}
	.bad {
		color: var(--bad);
	}
</style>
