<script lang="ts">
	import type { Timestamp } from '@bufbuild/protobuf/wkt';
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import DateRangeFilter from '#lib/components/DateRangeFilter.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api } from '#lib/api/client.ts';
	import { CLOCK_TICK_MS, dateTime, plural, short, utcClock, utcTimestamp } from '#lib/format.ts';
	import type { McpCall, McpCallOutcome } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { isInvertedRange } from '#lib/log-filters.ts';
	import type { UtcMinute } from '#lib/log-filters.ts';
	import {
		DEFAULT_MCP_CALL_FILTERS,
		MCP_CALL_OUTCOMES,
		MCP_TOOLS,
		applyMcpCallFilters,
		mcpCallFiltersDirty,
		parseMcpCallFilters,
		serializeMcpCallFilters
	} from '#lib/mcp-call-filters.ts';
	import type {
		AppliedMcpCallFilters,
		McpCallOutcomeCase,
		McpCallOutcomeFilter,
		McpToolName
	} from '#lib/mcp-call-filters.ts';
	import { redactText, redactValue } from '#lib/redact.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	type BadgeTone = 'good' | 'warn' | 'bad' | 'plain';

	const OUTCOME_BADGES: Readonly<
		Record<McpCallOutcomeCase, { readonly tone: BadgeTone; readonly label: string }>
	> = {
		answered: { tone: 'good', label: 'Answered' },
		invalidArguments: { tone: 'warn', label: 'Invalid arguments' },
		refused: { tone: 'warn', label: 'Refused' },
		forbidden: { tone: 'bad', label: 'Forbidden' },
		failed: { tone: 'bad', label: 'Failed' }
	};

	const OUTCOME_OPTIONS: readonly {
		readonly value: McpCallOutcomeFilter;
		readonly label: string;
	}[] = [
		{ value: '', label: 'Any' },
		...MCP_CALL_OUTCOMES.map((value) => ({ value, label: OUTCOME_BADGES[value].label }))
	];

	const decoder = new TextDecoder('utf-8', { fatal: true });

	function assert(condition: boolean, message: string): asserts condition {
		if (!condition) throw new Error(message);
	}

	assert(
		MCP_CALL_OUTCOMES.length === Object.keys(OUTCOME_BADGES).length,
		'MCP_CALL_OUTCOMES must list every McpCallOutcome variant'
	);
	assert(
		new Set(MCP_CALL_OUTCOMES).size === MCP_CALL_OUTCOMES.length,
		'MCP_CALL_OUTCOMES must not repeat variants'
	);

	function requireUtcTimestamp(minute: UtcMinute | ''): Timestamp | undefined {
		if (minute === '') return undefined;
		const parsed = utcTimestamp(minute);
		assert(parsed !== null, 'validated UTC minute must convert to a Timestamp');
		return parsed;
	}

	function outcomeDisplay(outcome: McpCallOutcome | undefined): {
		readonly tone: BadgeTone;
		readonly label: string;
	} {
		if (outcome === undefined) return { tone: 'warn', label: 'Unanswered' };
		const kind = outcome.kind.case;
		return kind === undefined ? { tone: 'plain', label: 'Unknown' } : OUTCOME_BADGES[kind];
	}

	function formatHex(bytes: Uint8Array): string {
		const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
		assert(hex.length === bytes.length * 2, 'hex output must hold two characters per byte');
		return hex;
	}

	interface DraftFilters {
		token: string;
		tool: McpToolName | '';
		outcome: McpCallOutcomeFilter;
		from: string;
		to: string;
	}

	function toDraft(filters: AppliedMcpCallFilters): DraftFilters {
		return {
			token: filters.token,
			tool: filters.tool,
			outcome: filters.outcome,
			from: filters.from,
			to: filters.to
		};
	}

	function argumentsContext(call: McpCall): string {
		const tool = call.tool.trim();
		const context = tool === '' ? ` for call ${call.id}` : ` for ${tool} call ${call.id}`;
		assert(context.startsWith(' for '), 'argumentsContext must start with a leading space');
		assert(!context.includes('  '), 'argumentsContext must not contain repeated spaces');
		return context;
	}

	function isEmptyJsonObject(value: unknown): boolean {
		return (
			value !== null &&
			typeof value === 'object' &&
			!Array.isArray(value) &&
			Object.keys(value).length === 0
		);
	}

	function formatArguments(bytes: Uint8Array): string | null {
		if (bytes.length === 0) return null;
		let text: string;
		try {
			text = decoder.decode(bytes);
		} catch {
			return `0x${formatHex(bytes)}`;
		}
		let parsed: unknown;
		try {
			parsed = JSON.parse(text);
		} catch {
			return redactText(text);
		}
		if (isEmptyJsonObject(parsed)) return null;
		try {
			return JSON.stringify(redactValue(parsed), null, 2);
		} catch {
			return redactText(text);
		}
	}

	const uid = $props.id();
	const loadMoreNoteId = `${uid}-load-more-note`;

	const initial = parseMcpCallFilters(page.url.searchParams);
	let form = $state<DraftFilters>(toDraft(initial));
	let applied = $state<AppliedMcpCallFilters>(initial);
	let syncedQuery = serializeMcpCallFilters(initial).toString();
	let syncGeneration = 0;
	let now = $state(utcClock());
	let rangeAlert = $state(false);

	const inverted = $derived(isInvertedRange(form.from, form.to));
	const dirty = $derived(mcpCallFiltersDirty(form, applied));

	const calls = new Paged<McpCall, bigint>(async (before, signal) => {
		assert(
			!isInvertedRange(applied.from, applied.to),
			'listMcpCalls cannot send an inverted UTC range'
		);
		const answer = await api().listMcpCalls(
			{
				before,
				order: { direction: { case: 'desc', value: {} } },
				tokenPublicId: applied.token === '' ? undefined : applied.token,
				tools: applied.tool === '' ? [] : [applied.tool],
				outcomes: applied.outcome === '' ? [] : [{ kind: { case: applied.outcome, value: {} } }],
				from: requireUtcTimestamp(applied.from),
				to: requireUtcTimestamp(applied.to)
			},
			{ signal }
		);
		return { rows: answer.calls, next: answer.nextBefore };
	});

	const searching = $derived(calls.first.loading);

	$effect(() => {
		const parsed = parseMcpCallFilters(page.url.searchParams);
		const query = serializeMcpCallFilters(parsed).toString();
		if (query === syncedQuery) return;
		syncGeneration += 1;
		syncedQuery = query;
		form = toDraft(parsed);
		applied = parsed;
		rangeAlert = false;
		if (session.can('ListMcpCalls')) void calls.refresh();
	});

	onMount(() => {
		if (session.can('ListMcpCalls')) void calls.refresh();
		const timer = setInterval(() => {
			now = utcClock();
		}, CLOCK_TICK_MS);
		return () => {
			clearInterval(timer);
			calls.stop();
		};
	});

	function refuseInverted(event: Event) {
		if (!inverted) return;
		event.preventDefault();
		rangeAlert = true;
	}

	function syncUrl(filters: AppliedMcpCallFilters) {
		const nextQuery = serializeMcpCallFilters(filters).toString();
		assert(!nextQuery.startsWith('?'), 'serialized query must omit leading question mark');
		const previousQuery = syncedQuery;
		syncedQuery = nextQuery;
		const expectedSearch = nextQuery === '' ? '' : `?${nextQuery}`;
		if (nextQuery === previousQuery && page.url.search === expectedSearch) return;
		const href: '/mcp-calls' | `/mcp-calls?${string}` =
			nextQuery === '' ? '/mcp-calls' : `/mcp-calls?${nextQuery}`;
		const generation = ++syncGeneration;
		void goto(resolve(href), { reset: false }).catch(() => {
			if (generation !== syncGeneration) return;
			syncedQuery = serializeMcpCallFilters(parseMcpCallFilters(page.url.searchParams)).toString();
		});
	}

	function search(event: SubmitEvent) {
		event.preventDefault();
		const next = applyMcpCallFilters(form);
		if (next === null) {
			rangeAlert = true;
			return;
		}
		rangeAlert = false;
		applied = next;
		syncUrl(next);
		void calls.refresh();
	}

	function discard() {
		form = toDraft(applied);
		rangeAlert = false;
	}

	function clear() {
		form = toDraft(DEFAULT_MCP_CALL_FILTERS);
		applied = DEFAULT_MCP_CALL_FILTERS;
		rangeAlert = false;
		syncUrl(DEFAULT_MCP_CALL_FILTERS);
		void calls.refresh();
	}
</script>

<PageHead
	title="MCP calls"
	about="Every read an agent made over MCP, newest first. Arguments are redacted."
>
	{#if session.can('ListMcpCalls')}
		<RefreshButton
			loading={calls.first.loading}
			loadedAtMilliseconds={calls.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={calls.refresh}
			announce={false}
		/>
	{/if}
</PageHead>

<Gate needs="ListMcpCalls">
	<form
		class="card filters"
		aria-label="Search MCP calls"
		oninvalidcapture={refuseInverted}
		onsubmit={search}
	>
		<label class="field">
			<span>Token ID</span>
			<input type="text" autocomplete="off" spellcheck="false" bind:value={form.token} />
		</label>
		<label class="field">
			<span>Tool</span>
			<select bind:value={form.tool}>
				<option value="">Any</option>
				{#each MCP_TOOLS as tool (tool)}
					<option value={tool}>{tool}</option>
				{/each}
			</select>
		</label>
		<label class="field">
			<span>Outcome</span>
			<select bind:value={form.outcome}>
				{#each OUTCOME_OPTIONS as option (option.value)}
					<option value={option.value}>{option.label}</option>
				{/each}
			</select>
		</label>
		<DateRangeFilter bind:from={form.from} bind:to={form.to} bind:rangeAlert />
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
			<p class="small soft">
				Times are in UTC · Now: <span class="serial">{now}</span>
			</p>
			<div class="row">
				<button type="button" class="quiet" onclick={clear}>Clear</button>
				<button type="submit" class="primary" disabled={searching}>
					{searching ? 'Searching…' : 'Search'}
				</button>
			</div>
		</div>
	</form>

	<section class="card" aria-label="MCP calls">
		<Loadable
			of={calls.first}
			what="MCP calls"
			empty={(page) => page.rows.length === 0}
			nothing="No MCP call matches. Try a wider search."
			status={(page) => `Showing ${plural(page.rows.length, 'MCP call')}.`}
			retry={calls.refresh}
		>
			{#snippet children(page)}
				<ScrollRegion label="MCP calls table">
					<table>
						<thead>
							<tr>
								<th scope="col">Time</th>
								<th scope="col">Token</th>
								<th scope="col">Tool</th>
								<th scope="col">Outcome</th>
								<th scope="col">Arguments</th>
							</tr>
						</thead>
						<tbody>
							{#each page.rows as call (call.id)}
								{const badge = $derived(outcomeDisplay(call.outcome))}
								{const trace = $derived(
									call.traceId !== undefined && call.traceId.length > 0
										? formatHex(call.traceId)
										: null
								)}
								{const args = $derived(formatArguments(call.arguments))}
								<tr>
									<td class="when">{dateTime(call.at)}</td>
									<td>
										<span class="token-name">{call.tokenName}</span>
										<p class="small">
											<Identifier
												value={call.tokenPublicId}
												label="token ID for {call.tokenName} call {call.id}"
											/>
										</p>
										<p class="small soft">
											by
											<Identifier
												value={call.adminPublicId}
												label="admin ID for {call.tokenName} call {call.id}"
											/>
										</p>
									</td>
									<td>
										<code>{call.tool}</code>
										{#if call.commit}
											<p class="small soft">
												commit <span class="serial" title={call.commit}>{short(call.commit)}</span>
											</p>
										{/if}
										{#if trace !== null}
											<p class="small soft">
												trace <span class="serial" title={trace}>{short(trace)}</span>
											</p>
										{/if}
									</td>
									<td>
										<Badge tone={badge.tone}>{badge.label}</Badge>
									</td>
									<td class="args">
										{#if args !== null}
											<details>
												<summary>
													Show arguments<span class="hush">{argumentsContext(call)}</span>
												</summary>
												<ScrollRegion as="pre" label="Arguments for call {call.id}">
													{args}
												</ScrollRegion>
											</details>
										{:else}
											<span class="soft">None</span>
										{/if}
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</ScrollRegion>
			{/snippet}
		</Loadable>
		{#if dirty && calls.hasNext && calls.first.error === null}
			<div class="more-guard">
				<button type="button" disabled aria-describedby={loadMoreNoteId}>Load more</button>
				<p id={loadMoreNoteId} class="small soft">
					Apply or discard filter changes to load more rows.
				</p>
			</div>
		{:else}
			<MoreRows of={calls} />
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
	.filters .field {
		min-width: 0;
	}
	.full {
		grid-column: 1 / -1;
	}
	.actions {
		align-items: center;
	}
	.token-name {
		font-weight: 600;
	}
	.args {
		min-width: 200px;
	}
	summary {
		position: relative;
		color: var(--accent);
		font-weight: 600;
		font-size: 13px;
		cursor: pointer;
		white-space: nowrap;
	}
	details :global(pre) {
		margin-top: 8px;
		padding: 10px 12px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--raised);
		font-size: 13px;
		max-width: 420px;
	}
	.more-guard {
		display: grid;
		justify-items: center;
		gap: 6px;
		margin-top: 16px;
		text-align: center;
	}
</style>
