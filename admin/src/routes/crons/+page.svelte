<script lang="ts">
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import { api } from '#lib/api/client.ts';
	import { ago, dateTime, duration, short } from '#lib/format.ts';
	import { CronRunOutcome } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import type { Cron } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { redactText } from '#lib/redact.ts';
	import { Loaded } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const PURPOSES: Readonly<Record<string, string>> = {
		'prune-cron-runs': 'Closes overdue cron runs and drops old ones.',
		'expire-totp-enrolments': 'Ends authenticator set-ups nobody finished.',
		'expire-passkey-challenges': 'Drops passkey challenges nobody answered.',
		'settle-mint-invoices': 'Finds paid invoices the live stream missed.',
		'settle-pending-melts': 'Asks LND how pending withdrawals ended.',
		'expire-quotes': 'Drops unpaid quotes after they expire.',
		'prune-expired-outbox': 'Drops old expired messages.',
		'check-solvency': 'Compares what the mint owes with what it holds.'
	};

	const focusableScrollRegion = { tabindex: 0 } as const;

	const crons = new Loaded((signal) => api().listCrons({}, { signal }));

	let picked = $state.raw<{ cron: Cron; on: boolean } | null>(null);

	onMount(() => {
		if (session.can('ListCrons')) void crons.refresh();
		return crons.stop;
	});

	function isOn(cron: Cron): boolean {
		if (cron.switch.case === 'changed') return cron.switch.value.enabled;
		return cron.defaultEnabled ?? crons.data?.enabledByDefault ?? true;
	}

	async function flip() {
		if (picked === null) return;
		const { cron, on } = picked;
		await api().setCronEnabled({
			key: cron.key,
			switch: on ? { case: 'off', value: {} } : { case: 'on', value: {} }
		});
		picked = null;
		notice.show(`${cron.key} is ${on ? 'off' : 'on'}.`);
		await crons.refresh();
	}
</script>

{#snippet run(cron: Cron)}
	{const latest = $derived(cron.latestRun)}
	{#if latest === undefined}
		<span class="soft">Has not run yet</span>
	{:else}
		{#if latest.outcome === CronRunOutcome.SUCCESS}
			<Badge tone="good">Succeeded</Badge>
		{:else if latest.outcome === CronRunOutcome.RUNNING}
			<Badge>Running</Badge>
		{:else if latest.outcome === CronRunOutcome.FAILURE}
			<Badge tone="bad">Failed</Badge>
		{:else if latest.outcome === CronRunOutcome.INTERRUPTED}
			<Badge tone="warn">Interrupted</Badge>
		{:else if latest.outcome === CronRunOutcome.ABANDONED}
			<Badge tone="warn">Never finished</Badge>
		{:else}
			<Badge tone="warn">Unknown</Badge>
		{/if}
		<p class="small soft" title={dateTime(latest.startedAt)}>{ago(latest.startedAt)}</p>
		{#if latest.error !== undefined}
			<p class="small error">{redactText(latest.error)}</p>
		{/if}
	{/if}
{/snippet}

<PageHead title="Crons" about="Jobs the mint runs on its own, and how the last run of each went.">
	{#if session.can('ListCrons')}
		<RefreshButton
			loading={crons.loading}
			loadedAtMilliseconds={crons.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={crons.refresh}
		/>
	{/if}
</PageHead>

<Gate needs="ListCrons">
	<section class="card" aria-label="All crons">
		<Loadable
			of={crons}
			what="crons"
			empty={(all) => all.crons.length === 0}
			nothing="The mint has no crons to run."
		>
			{#snippet children(all)}
				<div class="scroll" role="region" aria-label="Crons table" {...focusableScrollRegion}>
					<table>
						<thead>
							<tr>
								<th scope="col">Cron</th>
								<th scope="col">Every</th>
								<th scope="col">Last run</th>
								<th scope="col">Switch</th>
								{#if session.can('SetCronEnabled')}
									<th scope="col" class="end">Actions</th>
								{/if}
							</tr>
						</thead>
						<tbody>
							{#each all.crons as cron (cron.key)}
								<tr>
									<td>
										<code>{cron.key}</code>
										<p class="small soft">{PURPOSES[cron.key] ?? ''}</p>
									</td>
									<td>
										{duration(cron.interval)}
										<p class="small soft">at most {duration(cron.timeout)}</p>
									</td>
									<td>{@render run(cron)}</td>
									<td>
										{#if isOn(cron)}
											<Badge tone="good">On</Badge>
										{:else}
											<Badge tone="warn">Off</Badge>
										{/if}
										{#if cron.switch.case === 'changed'}
											<p class="small soft" title={dateTime(cron.switch.value.at)}>
												{ago(cron.switch.value.at)} by
												<span class="serial">{short(cron.switch.value.by)}</span>
											</p>
										{/if}
									</td>
									{#if session.can('SetCronEnabled')}
										<td class="end">
											<button
												type="button"
												class="compact"
												aria-label="Turn {isOn(cron) ? 'off' : 'on'} {cron.key}"
												onclick={() => (picked = { cron, on: isOn(cron) })}
											>
												Turn {isOn(cron) ? 'off' : 'on'}
											</button>
										</td>
									{/if}
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/snippet}
		</Loadable>
	</section>
</Gate>

{#if picked !== null}
	{const { cron, on } = $derived(picked)}
	<ConfirmDialog
		title="Turn {on ? 'off' : 'on'} {cron.key}?"
		confirmLabel="Turn {on ? 'off' : 'on'}"
		danger={on}
		onconfirm={flip}
		onclose={() => (picked = null)}
	>
		{#snippet effect()}
			{#if on}
				<p>No pod starts this job again until someone turns it back on.</p>
				<p>What it does: {PURPOSES[cron.key] ?? 'no description.'} That work stops too.</p>
			{:else}
				<p>The mint runs this job again every {duration(cron.interval)}.</p>
			{/if}
		{/snippet}
	</ConfirmDialog>
{/if}

<style>
	.error {
		max-width: 44ch;
		color: var(--bad);
		overflow-wrap: anywhere;
	}
</style>
