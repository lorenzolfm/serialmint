<script lang="ts">
	import Badge from '#lib/components/Badge.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Stat from '#lib/components/Stat.svelte';
	import { percent, sats } from '#lib/format.ts';
	import type { GetSolvencyResponse } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { owed, verdictOf } from '#lib/solvency.ts';

	const NEARLY_FULL = 90;

	let { report }: { report: GetSolvencyResponse } = $props();

	let verdict = $derived(verdictOf(report));
	let debt = $derived(owed(report));
	let cap = $derived(report.liabilitiesMaxSatoshis);
	let used = $derived(cap === undefined ? null : percent(debt, cap));
	let held = $derived(report.evaluation);
	let account = $derived.by(() => {
		switch (report.payingAccount.case) {
			case 'payingAccountSatoshis':
				return { value: sats(report.payingAccount.value), note: 'What the mint can pay out from.' };
			case 'payingAccountUnavailable':
				return { value: 'Unknown', note: 'The litd account did not answer.' };
			default:
				return { value: 'No account', note: 'The mint pays from the whole node.' };
		}
	});
</script>

<div class="stack">
	<div class="banner {verdict.tone} verdict">
		<h2>{verdict.title}</h2>
		<p>{verdict.text}</p>
	</div>

	<dl class="tiles">
		<Stat
			label="Assets"
			value={held ? sats(held.totalReservesSatoshis) : 'Unknown'}
			note="Channels plus confirmed on-chain funds."
		/>
		<Stat
			label="Liabilities"
			value={sats(debt)}
			note="Ecash out, plus paid mints not claimed yet."
		/>
		<Stat label="litd account" value={account.value} note={account.note} />
		<Stat
			label="Held by pending melts"
			value={sats(report.pendingMeltAmountSatoshis + report.pendingMeltFeeReserveSatoshis)}
			note="Already counted as ecash out."
		/>
	</dl>

	<section class="card stack">
		<div class="between">
			<h2>Liabilities against the cap</h2>
			{#if used === null}
				<Badge tone="warn">No cap set</Badge>
			{:else if used >= 100}
				<Badge tone="bad">Cap reached</Badge>
			{:else if used >= NEARLY_FULL}
				<Badge tone="warn">Nearly full</Badge>
			{:else}
				<Badge tone="good">Room left</Badge>
			{/if}
		</div>
		{#if used !== null && cap !== undefined}
			<div
				class="meter"
				role="meter"
				aria-valuemin="0"
				aria-valuemax="100"
				aria-valuenow={Math.min(used, 100)}
				aria-label="Share of the liability cap in use"
			>
				<div style:width="{Math.min(used, 100)}%"></div>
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

	<details class="card">
		<summary>Where the money is</summary>
		<div class="split">
			<div class="scroll">
				<table>
					<caption class="hush">Assets and liabilities</caption>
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
							<tr class="soft">
								<th scope="row">On-chain, unconfirmed (not counted)</th>
								<td class="num">{sats(held.onchainUnconfirmedSatoshis)}</td>
							</tr>
							<tr class="soft">
								<th scope="row">Channels closing (not counted)</th>
								<td class="num">
									{held.limbo ? sats(held.limbo.channelLimboSatoshis) : 'Unknown'}
								</td>
							</tr>
							<tr class="soft">
								<th scope="row">Channels opening (not counted)</th>
								<td class="num">
									{held.channelPendingOpenSatoshis === undefined
										? 'Unknown'
										: sats(held.channelPendingOpenSatoshis)}
								</td>
							</tr>
							<tr class="soft">
								<th scope="row">Payments in flight (not counted)</th>
								<td class="num">
									{held.channelUnsettledSatoshis === undefined
										? 'Unknown'
										: sats(held.channelUnsettledSatoshis)}
								</td>
							</tr>
						{/if}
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
			</div>
			<div class="scroll">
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
						{#each report.keysets as keyset (keyset.keysetId)}
							<tr>
								<td><Identifier value={keyset.keysetId} label="keyset ID" /></td>
								<td class="num">{sats(keyset.issuedSatoshis)}</td>
								<td class="num">{sats(keyset.spentSatoshis)}</td>
								<td class="num">{sats(keyset.outstandingSatoshis)}</td>
							</tr>
						{/each}
						{#each report.ledgerAnomalies as keyset (keyset.keysetId)}
							<tr>
								<td>
									<Identifier value={keyset.keysetId} label="keyset ID" />
									<Badge tone="bad">Overspent</Badge>
								</td>
								<td class="num">{sats(keyset.issuedSatoshis)}</td>
								<td class="num">{sats(keyset.spentSatoshis)}</td>
								<td class="num">−{sats(keyset.excessSpentSatoshis)}</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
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
	.meter div {
		height: 100%;
		background: var(--mark);
	}
	summary {
		font-weight: 600;
		cursor: pointer;
	}
	.split {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 380px), 1fr));
		gap: 16px 40px;
		margin-top: 12px;
	}
</style>
