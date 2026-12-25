<script lang="ts">
	import { onMount } from 'svelte';
	import { Code } from '@connectrpc/connect';
	import Badge from '#lib/components/Badge.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import { api, methodName, methodPath } from '#lib/api/client.ts';
	import type { Method } from '#lib/api/client.ts';
	import { loggedRequest } from '#lib/api/logged-request.ts';
	import { dateTime, utcTimestamp } from '#lib/format.ts';
	import type { AdminLog } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { METHODS } from '#lib/permissions.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const ERROR_CODES = Object.values(Code).filter((code): code is Code => typeof code === 'number');

	const blank = {
		method: '' as Method | '',
		admin: '',
		result: 'any' as 'any' | 'ok' | 'failed',
		from: '',
		to: '',
		changesOnly: true
	};

	let form = $state({ ...blank });
	let used = { ...blank };

	const logs = new Paged<AdminLog, bigint>(async (before, signal) => {
		const answer = await api().listAdminLogs(
			{
				before,
				order: { direction: { case: 'desc', value: {} } },
				methods: used.method === '' ? [] : [methodPath(used.method)],
				adminPublicId: used.admin.trim() === '' ? undefined : used.admin.trim(),
				responseCodes: used.result === 'any' ? [] : used.result === 'ok' ? [0] : ERROR_CODES,
				from: utcTimestamp(used.from) ?? undefined,
				to: utcTimestamp(used.to) ?? undefined,
				mutationsOnly: used.changesOnly,
				redactPersonalData: true
			},
			{ signal }
		);
		return { rows: answer.logs, next: answer.nextBefore };
	});

	onMount(() => {
		if (session.can('ListAdminLogs')) void logs.refresh();
		return logs.stop;
	});

	function search(event: SubmitEvent) {
		event.preventDefault();
		used = { ...form };
		void logs.refresh();
	}

	function clear() {
		form = { ...blank };
		used = { ...blank };
		void logs.refresh();
	}

	function codeName(code: number): string {
		return (Code[code] ?? `Code ${code}`).replace(/([a-z])([A-Z])/g, '$1 $2');
	}
</script>

<PageHead
	title="Admin logs"
	about="Every call an admin made, newest first. Secrets are never kept."
/>

<Gate needs="ListAdminLogs">
	<form class="card filters" aria-label="Search the logs" onsubmit={search}>
		<label class="field">
			<span>Method</span>
			<select bind:value={form.method}>
				<option value="">Any</option>
				{#each METHODS as method (method)}<option value={method}>{method}</option>{/each}
			</select>
		</label>
		<label class="field">
			<span>Admin ID</span>
			<input type="text" autocomplete="off" spellcheck="false" bind:value={form.admin} />
		</label>
		<label class="field">
			<span>Result</span>
			<select bind:value={form.result}>
				<option value="any">Any</option>
				<option value="ok">Succeeded</option>
				<option value="failed">Failed</option>
			</select>
		</label>
		<label class="field">
			<span>From (UTC)</span>
			<input type="datetime-local" bind:value={form.from} />
		</label>
		<label class="field">
			<span>To (UTC)</span>
			<input type="datetime-local" bind:value={form.to} />
		</label>
		<label class="choice">
			<input type="checkbox" bind:checked={form.changesOnly} />
			<span>Only changes, not reads</span>
		</label>
		<div class="row">
			<button type="submit" class="primary">Search</button>
			<button type="button" class="quiet" onclick={clear}>Clear</button>
		</div>
	</form>

	<section class="card" aria-label="Log entries">
		<Loadable
			of={logs.first}
			what="the admin logs"
			empty={(page) => page.rows.length === 0}
			nothing="No call matches. Try a wider search."
			retry={logs.refresh}
		>
			{#snippet children(page)}
				<div class="scroll">
					<table>
						<thead>
							<tr>
								<th scope="col">Time</th>
								<th scope="col">Admin</th>
								<th scope="col">Method</th>
								<th scope="col">Result</th>
								<th scope="col">Request</th>
							</tr>
						</thead>
						<tbody>
							{#each page.rows as log (log.id)}
								{const sent = $derived(loggedRequest(log.method, log.requestBody))}
								<tr>
									<td class="when">{dateTime(log.at)}</td>
									<td>
										{#if log.session}
											<Identifier value={log.session.adminPublicId} label="admin ID" />
										{:else}
											<span class="soft">Not signed in</span>
										{/if}
									</td>
									<td><code>{methodName(log.method)}</code></td>
									<td>
										{#if log.responseCode === undefined}
											<Badge tone="warn">No result</Badge>
										{:else if log.responseCode === 0}
											<Badge tone="good">OK</Badge>
										{:else}
											<Badge tone="bad">{codeName(log.responseCode)}</Badge>
										{/if}
									</td>
									<td class="sent small">
										{#if sent === null}
											<span class="soft">Can't be shown</span>
										{:else}
											{#each sent as [key, value] (key)}
												<p><span class="soft">{key}</span> {value}</p>
											{:else}
												<span class="soft">Nothing to show</span>
											{/each}
										{/if}
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/snippet}
		</Loadable>
		<MoreRows of={logs} />
	</section>
</Gate>

<style>
	.filters {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 230px), 1fr));
		align-items: end;
		gap: 14px;
	}
	.filters .choice {
		min-height: 40px;
	}
	.sent {
		min-width: 220px;
		overflow-wrap: anywhere;
	}
</style>
