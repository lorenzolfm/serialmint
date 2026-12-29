<script lang="ts">
	import type { Timestamp } from '@bufbuild/protobuf/wkt';
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api } from '#lib/api/client.ts';
	import { CLOCK_TICK_MS, dateTime, short, utcClock, utcTimestamp } from '#lib/format.ts';
	import type { McpCall, McpCallOutcome } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { isInvertedRange, parseUtcMinute } from '#lib/log-filters.ts';
	import type { UtcMinute } from '#lib/log-filters.ts';
	import { redactJson } from '#lib/redact.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	type OutcomeCase = Exclude<McpCallOutcome['kind']['case'], undefined>;
	type OutcomeFilter = '' | OutcomeCase;
	type BadgeTone = 'good' | 'warn' | 'bad' | 'plain';

	interface DraftFilters {
		tokenPublicId: string;
		tool: string;
		outcome: OutcomeFilter;
		from: string;
		to: string;
	}

	interface AppliedFilters {
		readonly tokenPublicId: string;
		readonly tool: string;
		readonly outcome: OutcomeFilter;
		readonly from: UtcMinute | '';
		readonly to: UtcMinute | '';
	}

	const DEFAULT_FILTERS: AppliedFilters = {
		tokenPublicId: '',
		tool: '',
		outcome: '',
		from: '',
		to: ''
	};

	const OUTCOME_CASES: readonly OutcomeCase[] = [
		'answered',
		'invalidArguments',
		'refused',
		'forbidden',
		'failed'
	];

	const OUTCOME_BADGES: Readonly<
		Record<OutcomeCase, { readonly tone: BadgeTone; readonly label: string }>
	> = {
		answered: { tone: 'good', label: 'Answered' },
		invalidArguments: { tone: 'warn', label: 'Invalid arguments' },
		refused: { tone: 'warn', label: 'Refused' },
		forbidden: { tone: 'bad', label: 'Forbidden' },
		failed: { tone: 'bad', label: 'Failed' }
	};

	const OUTCOME_OPTIONS: readonly { readonly value: OutcomeFilter; readonly label: string }[] = [
		{ value: '', label: 'Any' },
		...OUTCOME_CASES.map((value) => ({ value, label: OUTCOME_BADGES[value].label }))
	];

	const decoder = new TextDecoder('utf-8', { fatal: true });

	function assert(condition: boolean, message: string): asserts condition {
		if (!condition) throw new Error(message);
	}

	assert(
		OUTCOME_CASES.length === Object.keys(OUTCOME_BADGES).length,
		'OUTCOME_CASES must list every McpCallOutcome variant'
	);
	assert(
		new Set(OUTCOME_CASES).size === OUTCOME_CASES.length,
		'OUTCOME_CASES must not repeat variants'
	);

	function requireUtcTimestamp(minute: UtcMinute | ''): Timestamp | undefined {
		if (minute === '') return undefined;
		const parsed = utcTimestamp(minute);
		assert(parsed !== null, 'validated UTC minute must convert to a Timestamp');
		return parsed;
	}

	function normalizeFilters(draft: DraftFilters): AppliedFilters {
		const from = parseUtcMinute(draft.from);
		const to = parseUtcMinute(draft.to);
		assert(!isInvertedRange(from, to), 'applied filters cannot have an inverted UTC range');
		return {
			tokenPublicId: draft.tokenPublicId.trim(),
			tool: draft.tool.trim(),
			outcome: draft.outcome,
			from,
			to
		};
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

	function argumentsContext(call: McpCall): string {
		const tool = call.tool.trim();
		const context = tool === '' ? ` for call ${call.id}` : ` for ${tool} call ${call.id}`;
		assert(context.startsWith(' for '), 'argumentsContext must start with a leading space');
		assert(!context.includes('  '), 'argumentsContext must not contain repeated spaces');
		return context;
	}

	function formatArguments(bytes: Uint8Array): string {
		try {
			return redactJson(decoder.decode(bytes));
		} catch {
			return `0x${formatHex(bytes)}`;
		}
	}

	let form = $state<DraftFilters>({ ...DEFAULT_FILTERS });
	let applied = $state<AppliedFilters>(DEFAULT_FILTERS);
	let now = $state(utcClock());
	let rangeAlert = $state(false);

	const inverted = $derived(isInvertedRange(form.from, form.to));

	const calls = new Paged<McpCall, bigint>(async (before, signal) => {
		assert(
			!isInvertedRange(applied.from, applied.to),
			'listMcpCalls cannot send an inverted UTC range'
		);
		const answer = await api().listMcpCalls(
			{
				before,
				order: { direction: { case: 'desc', value: {} } },
				tokenPublicId: applied.tokenPublicId === '' ? undefined : applied.tokenPublicId,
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

	function clearRangeAlert() {
		rangeAlert = false;
	}

	function refuseInverted(event: Event) {
		if (!inverted) return;
		event.preventDefault();
		rangeAlert = true;
	}

	function search(event: SubmitEvent) {
		event.preventDefault();
		if (inverted) {
			rangeAlert = true;
			return;
		}
		rangeAlert = false;
		applied = normalizeFilters(form);
		void calls.refresh();
	}

	function clear() {
		form = { ...DEFAULT_FILTERS };
		applied = DEFAULT_FILTERS;
		rangeAlert = false;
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
			<input type="text" autocomplete="off" spellcheck="false" bind:value={form.tokenPublicId} />
		</label>
		<label class="field">
			<span>Tool</span>
			<input
				type="text"
				autocomplete="off"
				spellcheck="false"
				placeholder="get_solvency"
				bind:value={form.tool}
			/>
		</label>
		<label class="field">
			<span>Outcome</span>
			<select bind:value={form.outcome}>
				{#each OUTCOME_OPTIONS as option (option.value)}
					<option value={option.value}>{option.label}</option>
				{/each}
			</select>
		</label>
		<label class="field">
			<span>From (UTC)</span>
			<input
				type="datetime-local"
				max={form.to || undefined}
				bind:value={form.from}
				oninput={clearRangeAlert}
			/>
		</label>
		<label class="field">
			<span>To (UTC)</span>
			<input
				type="datetime-local"
				min={form.from || undefined}
				bind:value={form.to}
				oninput={clearRangeAlert}
			/>
		</label>
		{#if rangeAlert && inverted}
			<p class="full banner bad small" role="alert">From (UTC) must be at or before To (UTC).</p>
		{/if}
		<div class="full between actions">
			<p class="small soft">
				Times are in UTC · Now: <span class="serial">{now}</span>
			</p>
			<div class="row">
				<button type="submit" class="primary" disabled={searching}>
					{searching ? 'Searching…' : 'Search'}
				</button>
				<button type="button" class="quiet" onclick={clear}>Clear</button>
			</div>
		</div>
	</form>

	<section class="card" aria-label="MCP calls">
		<Loadable
			of={calls.first}
			what="MCP calls"
			empty={(page) => page.rows.length === 0}
			nothing="No MCP call matches. Try a wider search."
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
										{#if call.arguments.length > 0}
											<details>
												<summary>
													Show arguments<span class="hush">{argumentsContext(call)}</span>
												</summary>
												<pre class="scroll">{formatArguments(call.arguments)}</pre>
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
		<MoreRows of={calls} />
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
	pre {
		margin-top: 8px;
		padding: 10px 12px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--raised);
		font-size: 13px;
		max-width: 420px;
	}
</style>
