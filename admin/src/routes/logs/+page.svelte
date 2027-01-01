<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { Code } from '@connectrpc/connect';
	import Badge from '#lib/components/Badge.svelte';
	import DateRangeFilter from '#lib/components/DateRangeFilter.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api, methodName, methodPath } from '#lib/api/client.ts';
	import { loggedRequest } from '#lib/api/logged-request.ts';
	import { CLOCK_TICK_MS, dateTime, plural, utcClock, utcTimestamp } from '#lib/format.ts';
	import type { AdminLog } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import {
		DEFAULT_LOG_FILTERS,
		isInvertedRange,
		logFiltersDirty,
		logFiltersHref,
		normalizeLogFilters,
		parseLogFilters,
		serializeLogFilters
	} from '#lib/log-filters.ts';
	import { MUTATION_METHODS, READ_METHODS, isReadOnly } from '#lib/permissions.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const ERROR_CODES = Object.values(Code).filter((code): code is Code => typeof code === 'number');

	const uid = $props.id();
	const readOnlyNoteId = `${uid}-read-only-note`;
	const loadMoreNoteId = `${uid}-load-more-note`;

	const initial = parseLogFilters(page.url.searchParams);
	let form = $state({ ...initial });
	let applied = $state(normalizeLogFilters(initial));
	let appliedChangesOnly = initial.changesOnly;
	let syncedQuery = serializeLogFilters(initial).toString();
	let now = $state(utcClock());
	let rangeAlert = $state(false);

	const readOnly = $derived(form.method !== '' && isReadOnly(form.method));
	const changesOnly = $derived(!readOnly && form.changesOnly);
	const inverted = $derived(isInvertedRange(form.from, form.to));
	const dirty = $derived(logFiltersDirty(form, applied));

	const logs = new Paged<AdminLog, bigint>(async (before, signal) => {
		const answer = await api().listAdminLogs(
			{
				before,
				order: { direction: { case: 'desc', value: {} } },
				methods: applied.method === '' ? [] : [methodPath(applied.method)],
				adminPublicId: applied.admin === '' ? undefined : applied.admin,
				responseCodes: applied.result === 'any' ? [] : applied.result === 'ok' ? [0] : ERROR_CODES,
				from: utcTimestamp(applied.from) ?? undefined,
				to: utcTimestamp(applied.to) ?? undefined,
				mutationsOnly: applied.changesOnly,
				redactPersonalData: true
			},
			{ signal }
		);
		return { rows: answer.logs, next: answer.nextBefore };
	});

	const searching = $derived(logs.first.loading);

	$effect(() => {
		const parsed = parseLogFilters(page.url.searchParams);
		const query = serializeLogFilters(parsed).toString();
		if (query === syncedQuery) return;
		syncedQuery = query;
		form = { ...parsed };
		applied = normalizeLogFilters(parsed);
		appliedChangesOnly = parsed.changesOnly;
		rangeAlert = false;
		if (session.can('ListAdminLogs')) void logs.refresh();
	});

	onMount(() => {
		if (session.can('ListAdminLogs')) void logs.refresh();
		const timer = setInterval(() => {
			now = utcClock();
		}, CLOCK_TICK_MS);
		return () => {
			clearInterval(timer);
			logs.stop();
		};
	});

	function refuseInverted(event: Event) {
		if (!inverted) return;
		event.preventDefault();
		rangeAlert = true;
	}

	function syncUrl(href: '/logs' | `/logs?${string}`, nextQuery: string) {
		const previousQuery = syncedQuery;
		syncedQuery = nextQuery;
		const expectedSearch = nextQuery === '' ? '' : `?${nextQuery}`;
		if (nextQuery === previousQuery && page.url.search === expectedSearch) return;
		void goto(resolve(href), { reset: false }).catch(() => {
			syncedQuery = serializeLogFilters(parseLogFilters(page.url.searchParams)).toString();
		});
	}

	function search(event: SubmitEvent) {
		event.preventDefault();
		if (inverted) {
			rangeAlert = true;
			return;
		}
		rangeAlert = false;
		const next = normalizeLogFilters({ ...form, changesOnly });
		applied = next;
		appliedChangesOnly = form.changesOnly;
		syncUrl(logFiltersHref(next), serializeLogFilters(next).toString());
		void logs.refresh();
	}

	function discard() {
		form = { ...applied, changesOnly: appliedChangesOnly };
		rangeAlert = false;
	}

	function clear() {
		form = { ...DEFAULT_LOG_FILTERS };
		applied = { ...DEFAULT_LOG_FILTERS };
		appliedChangesOnly = DEFAULT_LOG_FILTERS.changesOnly;
		rangeAlert = false;
		syncUrl('/logs', '');
		void logs.refresh();
	}

	function codeName(code: number): string {
		return (Code[code] ?? `Code ${code}`).replace(/([a-z])([A-Z])/g, '$1 $2');
	}
</script>

<PageHead
	title="Admin logs"
	about="Every call an admin made, newest first. Secrets are never kept."
>
	{#if session.can('ListAdminLogs')}
		<RefreshButton
			loading={logs.first.loading}
			loadedAtMilliseconds={logs.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={logs.refresh}
			announce={false}
		/>
	{/if}
</PageHead>

<Gate needs="ListAdminLogs">
	<form
		class="card filters"
		aria-label="Search the logs"
		oninvalidcapture={refuseInverted}
		onsubmit={search}
	>
		<label class="field">
			<span>Method</span>
			<select bind:value={form.method}>
				<option value="">Any</option>
				<optgroup label="Changes">
					{#each MUTATION_METHODS as method (method)}
						<option value={method}>{method}</option>
					{/each}
				</optgroup>
				<optgroup label="Reads">
					{#each READ_METHODS as method (method)}
						<option value={method}>{method}</option>
					{/each}
				</optgroup>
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
		<DateRangeFilter bind:from={form.from} bind:to={form.to} bind:rangeAlert />
		<p class="full small soft">
			Times are in UTC · Now: <span class="serial">{now}</span>
		</p>
		{#if dirty}
			<div class="full banner warn between small" role="status">
				<p>Filter changes are not applied yet. Results below still match your previous search.</p>
				<div class="row">
					<button type="submit" class="primary compact" disabled={searching}>
						Apply changes
					</button>
					<button type="button" class="compact" onclick={discard}>Discard</button>
				</div>
			</div>
		{/if}
		<div class="full between actions">
			<div class="scope">
				<label class={readOnly ? 'choice disabled' : 'choice'}>
					<input
						type="checkbox"
						checked={changesOnly}
						disabled={readOnly}
						aria-describedby={readOnly ? readOnlyNoteId : undefined}
						onchange={(event) => (form.changesOnly = event.currentTarget.checked)}
					/>
					<span>Only changes, not reads</span>
				</label>
				{#if readOnly}
					<p id={readOnlyNoteId} class="small soft note">
						Includes reads because this method is read-only.
					</p>
				{/if}
			</div>
			<div class="row">
				<button type="button" class="quiet" onclick={clear}>Clear</button>
				<button type="submit" class="primary" disabled={searching}>
					{searching ? 'Searching…' : 'Search'}
				</button>
			</div>
		</div>
	</form>

	<section class="card" aria-label="Log entries">
		<Loadable
			of={logs.first}
			what="the admin logs"
			empty={(page) => page.rows.length === 0}
			nothing="No call matches. Try a wider search."
			status={(page) => `Showing ${plural(page.rows.length, 'log entry', 'log entries')}.`}
			retry={logs.refresh}
		>
			{#snippet children(page)}
				<ScrollRegion label="Admin logs table">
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
											<Identifier
												value={log.session.adminPublicId}
												label="admin ID for log {log.id}"
											/>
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
											{#each sent as [key, value], index (`${index}:${key}`)}
												<p><span class="soft">{key}:</span> {value}</p>
											{:else}
												<span class="soft">Nothing to show</span>
											{/each}
										{/if}
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</ScrollRegion>
			{/snippet}
		</Loadable>
		{#if dirty && logs.hasNext && logs.first.error === null}
			<div class="more-guard">
				<button type="button" disabled aria-describedby={loadMoreNoteId}>Load more</button>
				<p id={loadMoreNoteId} class="small soft">
					Apply or discard filter changes to load more rows.
				</p>
			</div>
		{:else}
			<MoreRows of={logs} />
		{/if}
	</section>
</Gate>

<style>
	.filters {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 230px), 1fr));
		align-items: end;
		gap: 14px;
	}
	.full {
		grid-column: 1 / -1;
	}
	.actions {
		align-items: flex-end;
	}
	.scope {
		display: grid;
		gap: 4px;
	}
	.choice.disabled {
		color: var(--soft);
		cursor: not-allowed;
	}
	.note {
		padding-left: 28px;
	}
	.sent {
		min-width: 220px;
		overflow-wrap: anywhere;
	}
	.more-guard {
		display: grid;
		justify-items: center;
		gap: 6px;
		margin-top: 16px;
		text-align: center;
	}
</style>
