<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { timestampDate } from '@bufbuild/protobuf/wkt';
	import type { Timestamp } from '@bufbuild/protobuf/wkt';
	import { onMount, tick } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import { api } from '#lib/api/client.ts';
	import { UserError } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { ago, dateTime, short, utcTimestamp } from '#lib/format.ts';
	import type { McpToken } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const NAME_HINT =
		'Letters, digits, spaces, dots, underscores and hyphens. ' +
		"No other token that isn't revoked can have it.";
	const NAME_REFUSED = 'Start with a letter or digit, and use only the characters listed below.';
	const NAME = /^[A-Za-z0-9][A-Za-z0-9 ._-]{0,63}$/;
	const MINUTE_MS = 60_000;
	const DAY_MS = 24 * 60 * MINUTE_MS;
	const LIFE_MS_MAX = 720 * 60 * MINUTE_MS;
	const CLOCK_TICK_MS = 15_000;
	const PRESETS = [
		{ label: '1 day', days: 1 },
		{ label: '7 days', days: 7 },
		{ label: '30 days', days: 30 }
	] as const;
	const LEAVE_PROMPT = 'Leave without saving this MCP token? It is never shown again.';
	const MCP_ENDPOINT = 'POST /mcp';
	const MCP_HEADER = 'Authorization: Bearer ${SERIALMINT_MCP_TOKEN}';
	const MCP_CONFIG = JSON.stringify(
		{
			mcpServers: {
				serialmint: {
					type: 'http',
					url: 'http://127.0.0.1:50053/mcp',
					headers: {
						Authorization: 'Bearer ${SERIALMINT_MCP_TOKEN}'
					}
				}
			}
		},
		null,
		2
	);

	type PresetDays = (typeof PRESETS)[number]['days'];
	type CopyState = 'idle' | 'copied' | 'failed';
	type ExpiryCheck =
		| { readonly kind: 'empty' }
		| { readonly kind: 'invalid'; readonly message: string }
		| { readonly kind: 'valid'; readonly timestamp: Timestamp };

	interface ValidCreate {
		readonly name: string;
		readonly expiresAt: Timestamp;
	}

	type TokenFlow =
		| { readonly kind: 'idle' }
		| {
				readonly kind: 'creating';
				name: string;
				until: string;
				nameError: string | null;
				untilError: string | null;
				nowMs: number;
				submitted: ValidCreate | null;
		  }
		| {
				readonly kind: 'revealed';
				readonly id: symbol;
				readonly name: string;
				readonly token: string;
				configCopy: CopyState;
		  };

	function utcLocal(epochMs: number): string {
		if (!Number.isFinite(epochMs)) throw new RangeError('epochMs must be finite');
		return new Date(epochMs).toISOString().slice(0, 16);
	}

	function utcClock(epochMs: number): string {
		return `${utcLocal(epochMs).replace('T', ' ')} UTC`;
	}

	function presetUntil(days: PresetDays, nowMs: number): string {
		const offsetMs = Math.min(days * DAY_MS, LIFE_MS_MAX - MINUTE_MS);
		return utcLocal(nowMs + offsetMs);
	}

	function checkExpiry(raw: string, nowMs: number): ExpiryCheck {
		if (!Number.isFinite(nowMs)) throw new RangeError('nowMs must be finite');
		if (raw === '') return { kind: 'empty' };
		const timestamp = utcTimestamp(raw);
		if (timestamp === null) {
			return { kind: 'invalid', message: 'Enter a valid UTC date and time.' };
		}
		const expiresMs = timestampDate(timestamp).getTime();
		if (expiresMs <= nowMs) return { kind: 'invalid', message: 'Pick a UTC time after now.' };
		if (expiresMs > nowMs + LIFE_MS_MAX) {
			return {
				kind: 'invalid',
				message: 'A token can last at most 30 days (720 hours) from now.'
			};
		}
		return { kind: 'valid', timestamp };
	}

	function describedBy(existing: string | undefined, extra: string | null): string | undefined {
		const ids = [...(extra === null ? [] : [extra]), ...(existing === undefined ? [] : [existing])];
		return ids.length === 0 ? undefined : ids.join(' ');
	}

	function createdNotice(name: string): string {
		return `Token ${name} is created. Save it now. It is never shown again.`;
	}

	function canFocus(button: HTMLButtonElement | null): button is HTMLButtonElement {
		return button !== null && button.isConnected && !button.disabled;
	}

	const rangeErrorId = $props.id();

	const tokens = new Paged<McpToken, string>(async (after, signal) => {
		const answer = await api().listMcpTokens({ after }, { signal });
		return { rows: answer.tokens, next: answer.nextAfter };
	});

	let revoking = $state.raw<McpToken | null>(null);
	let flow = $state<TokenFlow>({ kind: 'idle' });
	let createButton = $state.raw<HTMLButtonElement | null>(null);
	let madeHeading = $state.raw<HTMLHeadingElement | null>(null);
	let mounted = true;

	let expiry = $derived(flow.kind === 'creating' ? checkExpiry(flow.until, flow.nowMs) : null);
	let untilRangeError = $derived(expiry?.kind === 'invalid' ? expiry.message : null);

	beforeNavigate((navigation) => {
		if (flow.kind !== 'revealed') return;
		if (navigation.type === 'leave' || !window.confirm(LEAVE_PROMPT)) navigation.cancel();
	});

	onMount(() => {
		if (session.can('ListMcpTokens')) void tokens.refresh();
		return () => {
			mounted = false;
			tokens.stop();
		};
	});

	$effect(() => {
		if (flow.kind !== 'creating') return;
		const timer = setInterval(() => {
			if (flow.kind === 'creating') flow.nowMs = Date.now();
		}, CLOCK_TICK_MS);
		return () => clearInterval(timer);
	});

	function askCreate() {
		if (flow.kind !== 'idle') return;
		const nowMs = Date.now();
		flow = {
			kind: 'creating',
			name: '',
			until: presetUntil(7, nowMs),
			nameError: null,
			untilError: null,
			nowMs,
			submitted: null
		};
	}

	function closeCreate() {
		if (flow.kind === 'creating') flow = { kind: 'idle' };
	}

	function pickPreset(days: PresetDays) {
		if (flow.kind !== 'creating') return;
		const nowMs = Date.now();
		flow.nowMs = nowMs;
		flow.until = presetUntil(days, nowMs);
		flow.untilError = null;
	}

	function clearNameError() {
		if (flow.kind === 'creating') flow.nameError = null;
	}

	function clearUntilError() {
		if (flow.kind === 'creating') flow.untilError = null;
	}

	function validate(): boolean {
		if (flow.kind !== 'creating') return false;
		flow.nowMs = Date.now();
		if (flow.name === '') flow.nameError = 'Enter a name for this token.';
		else if (!NAME.test(flow.name)) flow.nameError = NAME_REFUSED;
		else flow.nameError = null;
		const checked = checkExpiry(flow.until, flow.nowMs);
		flow.untilError = checked.kind === 'empty' ? 'Enter when the token ends in UTC.' : null;
		if (flow.nameError === null && checked.kind === 'valid') {
			flow.submitted = { name: flow.name, expiresAt: checked.timestamp };
			return true;
		}
		flow.submitted = null;
		return false;
	}

	async function create(proof: Proof) {
		if (flow.kind !== 'creating' || flow.submitted === null) {
			throw new UserError('Pick when the token ends.');
		}
		const { name, expiresAt } = flow.submitted;
		const { token } = await api().createMcpToken({ name, expiresAt, proof });
		if (!mounted) return;
		const revealedId = Symbol('mcp-token');
		flow = {
			kind: 'revealed',
			id: revealedId,
			name,
			token,
			configCopy: 'idle'
		};
		notice.show(createdNotice(name));
		await tick();
		if (!mounted || flow.kind !== 'revealed' || flow.id !== revealedId) return;
		if (madeHeading !== null && madeHeading.isConnected) madeHeading.focus();
		if (session.can('ListMcpTokens')) void tokens.refresh();
	}

	async function copyConfig() {
		if (flow.kind !== 'revealed') return;
		const revealedId = flow.id;
		try {
			await navigator.clipboard.writeText(MCP_CONFIG);
			if (flow.kind === 'revealed' && flow.id === revealedId) {
				flow.configCopy = 'copied';
				notice.announce({ tone: 'good', text: 'Copied MCP client config' });
			}
		} catch {
			if (flow.kind === 'revealed' && flow.id === revealedId) {
				flow.configCopy = 'failed';
			}
		}
	}

	function forgetCopiedConfig() {
		if (flow.kind === 'revealed' && flow.configCopy === 'copied') flow.configCopy = 'idle';
	}

	function focusDismissTarget() {
		if (canFocus(createButton)) createButton.focus();
		else document.getElementById('main')?.focus();
	}

	async function markSaved() {
		if (flow.kind !== 'revealed') return;
		const savedNotice = createdNotice(flow.name);
		flow = { kind: 'idle' };
		if (notice.told?.tone === 'good' && notice.told.text === savedNotice) notice.clear();
		await tick();
		if (!mounted || flow.kind !== 'idle' || revoking !== null) return;
		focusDismissTarget();
	}

	async function revoke() {
		if (revoking === null) return;
		const { name: revoked, publicId } = revoking;
		await api().revokeMcpToken({ publicId });
		revoking = null;
		notice.show(`${revoked} is revoked.`);
		await tokens.refresh();
	}
</script>

<PageHead
	title="MCP tokens"
	about="Agents read the mint with these. Each reads what its admin may read, and changes nothing."
>
	{#if session.can('ListMcpTokens')}
		<RefreshButton
			loading={tokens.first.loading}
			loadedAtMilliseconds={tokens.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={tokens.refresh}
		/>
	{/if}
	{#if session.can('CreateMcpToken')}
		<button
			bind:this={createButton}
			type="button"
			class="primary"
			disabled={flow.kind !== 'idle'}
			onclick={askCreate}
		>
			Create a token
		</button>
	{/if}
</PageHead>

{#if flow.kind === 'revealed'}
	<section class="card stack" aria-labelledby="made">
		<h2 bind:this={madeHeading} id="made" tabindex="-1">The token {flow.name}</h2>
		<p class="banner warn">
			<strong>Save this token now.</strong> It is never shown again. Whoever has it can read what you
			may read.
		</p>
		<div class="token-group">
			<span class="small soft">One-time token</span>
			<div class="token-box">
				<Identifier value={flow.token} label="token" whole />
			</div>
		</div>
		<div class="setup stack">
			<div class="between">
				<h3>Connect your MCP client</h3>
				<button
					type="button"
					class="compact"
					onclick={() => void copyConfig()}
					onblur={forgetCopiedConfig}
				>
					{flow.configCopy === 'copied' ? 'Copied' : 'Copy config'}
				</button>
			</div>
			<div class="setup-meta">
				<div class="meta-item">
					<span class="small soft">Endpoint</span>
					<code class="meta-value">{MCP_ENDPOINT}</code>
				</div>
				<div class="meta-item">
					<span class="small soft">Header</span>
					<code class="meta-value">{MCP_HEADER}</code>
				</div>
			</div>
			<pre class="setup-code">{MCP_CONFIG}</pre>
			{#if flow.configCopy === 'failed'}
				<p class="banner bad small" role="alert">
					Could not copy the client config. Select and copy it by hand.
				</p>
			{/if}
		</div>
		<div class="row">
			<button type="button" class="primary" onclick={() => void markSaved()}>I saved it</button>
			<span class="small soft">
				Leaving this page asks for confirmation until you save the token.
			</span>
		</div>
	</section>
{/if}

<Gate needs="ListMcpTokens">
	<section class="card" aria-label="All MCP tokens">
		<Loadable
			of={tokens.first}
			what="MCP tokens"
			empty={(all) => all.rows.length === 0}
			nothing="Nobody has made an MCP token yet."
			retry={tokens.refresh}
		>
			{#snippet children(all)}
				<div class="scroll">
					<table>
						<thead>
							<tr>
								<th scope="col">Token</th>
								<th scope="col">Made</th>
								<th scope="col">Ends</th>
								<th scope="col">Status</th>
								{#if session.can('RevokeMcpToken')}
									<th scope="col" class="end">Actions</th>
								{/if}
							</tr>
						</thead>
						<tbody>
							{#each all.rows as token (token.publicId)}
								<tr>
									<td>
										{token.name}
										<p class="small">
											<Identifier value={token.publicId} label="ID of {token.name}" />
										</p>
									</td>
									<td>
										{dateTime(token.createdAt)}
										<p class="small soft">
											by <span class="serial">{short(token.createdBy)}</span>
											{#if token.createdBy === session.who?.publicId}<Badge>You</Badge>{/if}
										</p>
									</td>
									<td>
										{dateTime(token.expiresAt)}
										<p class="small soft">{ago(token.expiresAt)}</p>
									</td>
									<td>
										{#if token.state.case === 'active'}
											<Badge tone="good">Active</Badge>
										{:else if token.state.case === 'expired'}
											<Badge>Expired</Badge>
										{:else if token.state.case === 'revoked'}
											<Badge>Revoked</Badge>
											<p class="small soft">
												{dateTime(token.state.value.at)} by
												<span class="serial">{short(token.state.value.by)}</span>
											</p>
										{:else}
											<Badge tone="warn">Unknown</Badge>
										{/if}
									</td>
									{#if session.can('RevokeMcpToken')}
										<td class="end">
											{#if token.state.case !== 'revoked'}
												<button
													type="button"
													class="compact"
													aria-label="Revoke {token.name}"
													onclick={() => (revoking = token)}
												>
													Revoke
												</button>
											{/if}
										</td>
									{/if}
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/snippet}
		</Loadable>
		<MoreRows of={tokens} />
	</section>
</Gate>

{#if flow.kind === 'creating'}
	{const draft = $derived(flow)}
	<ConfirmDialog
		title="Create an MCP token?"
		confirmLabel="Create token"
		stepUp="passkey"
		{validate}
		onconfirm={create}
		onclose={closeCreate}
	>
		{#snippet effect()}
			<p>
				Whoever has it can read what you may read, for as long as you may. It can't change anything.
			</p>
		{/snippet}
		<Field label="Name" error={draft.nameError} hint={NAME_HINT}>
			{#snippet children(control)}
				<input
					{...control}
					type="text"
					required
					maxlength="64"
					bind:value={draft.name}
					oninput={clearNameError}
				/>
			{/snippet}
		</Field>
		<Field
			label="Ends at (UTC)"
			error={untilRangeError === null ? draft.untilError : null}
			hint={`Times are in UTC · Now: ${utcClock(draft.nowMs)} · At most 30 days from now.`}
		>
			{#snippet children(control)}
				<div class="presets row" role="group" aria-label="Expiry presets">
					{#each PRESETS as preset (preset.days)}
						<button
							type="button"
							class="compact preset"
							aria-pressed={draft.until === presetUntil(preset.days, draft.nowMs)}
							onclick={() => pickPreset(preset.days)}
						>
							{preset.label}
						</button>
					{/each}
				</div>
				<input
					{...control}
					type="datetime-local"
					required
					min={utcLocal(draft.nowMs + MINUTE_MS)}
					max={utcLocal(draft.nowMs + LIFE_MS_MAX - MINUTE_MS)}
					aria-invalid={draft.untilError !== null || untilRangeError !== null ? 'true' : undefined}
					aria-describedby={describedBy(
						control['aria-describedby'],
						untilRangeError === null ? null : rangeErrorId
					)}
					bind:value={draft.until}
					oninput={clearUntilError}
				/>
			{/snippet}
		</Field>
		{#if untilRangeError !== null}
			<p id={rangeErrorId} class="banner bad small" role="alert">{untilRangeError}</p>
		{/if}
	</ConfirmDialog>
{/if}

{#if revoking !== null}
	<ConfirmDialog
		title="Revoke {revoking.name}?"
		confirmLabel="Revoke token"
		danger
		onconfirm={revoke}
		onclose={() => (revoking = null)}
	>
		{#snippet effect()}
			<p>Whatever uses this token is refused from its next request on. This can't be undone.</p>
		{/snippet}
	</ConfirmDialog>
{/if}

<style>
	.presets {
		gap: 8px;
	}
	.preset[aria-pressed='true'] {
		border-color: var(--accent);
		background: var(--good-wash);
		color: var(--accent);
	}
	.token-group {
		display: grid;
		gap: 6px;
	}
	.token-box {
		padding: 10px 14px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--raised);
	}
	.token-box :global(.identifier) {
		display: flex;
		justify-content: space-between;
		gap: 12px;
		width: 100%;
	}
	.setup {
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--raised);
		gap: 12px;
	}
	.setup-meta {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 220px), 1fr));
		gap: 12px;
	}
	.meta-item {
		display: grid;
		gap: 4px;
		min-width: 0;
	}
	.meta-value {
		padding: 8px 10px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--surface);
		overflow-x: auto;
		white-space: nowrap;
	}
	.setup-code {
		padding: 12px 14px;
		border: 1px solid var(--line);
		border-radius: 8px;
		background: var(--surface);
		overflow-x: auto;
		line-height: 1.5;
	}
</style>
