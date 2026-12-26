<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { timestampDate } from '@bufbuild/protobuf/wkt';
	import type { Timestamp } from '@bufbuild/protobuf/wkt';
	import { onMount } from 'svelte';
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
	const MAX_LIFE_MS = 720 * 60 * MINUTE_MS;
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

	function utcLocal(at: number): string {
		return new Date(at).toISOString().slice(0, 16);
	}

	function utcClock(at: number): string {
		return `${utcLocal(at).replace('T', ' ')} UTC`;
	}

	function presetUntil(days: number, at: number): string {
		return utcLocal(Math.min(at + days * DAY_MS, at + MAX_LIFE_MS - MINUTE_MS));
	}

	function rangeError(raw: string, at: Timestamp | null, current: number): string | null {
		if (raw === '') return null;
		if (at === null) return 'Enter a valid UTC date and time.';
		const ms = timestampDate(at).getTime();
		if (ms <= current) return 'Pick a UTC time after now.';
		if (ms > current + MAX_LIFE_MS) {
			return 'A token can last at most 30 days (720 hours) from now.';
		}
		return null;
	}

	const tokens = new Paged<McpToken, string>(async (after, signal) => {
		const answer = await api().listMcpTokens({ after }, { signal });
		return { rows: answer.tokens, next: answer.nextAfter };
	});

	let creating = $state(false);
	let revoking = $state.raw<McpToken | null>(null);
	let made = $state.raw<{ name: string; token: string } | null>(null);
	let name = $state('');
	let until = $state('');
	let nameError = $state<string | null>(null);
	let untilError = $state<string | null>(null);
	let now = $state(Date.now());
	let configCopy = $state<'idle' | 'copied' | 'failed'>('idle');

	let expiresAt = $derived(utcTimestamp(until));
	let nowUtc = $derived(utcClock(now));
	let minUntil = $derived(utcLocal(now + MINUTE_MS));
	let maxUntil = $derived(utcLocal(now + MAX_LIFE_MS - MINUTE_MS));
	let untilRangeError = $derived(rangeError(until, expiresAt, now));

	beforeNavigate((navigation) => {
		if (made === null) return;
		if (navigation.type === 'leave' || !window.confirm(LEAVE_PROMPT)) navigation.cancel();
	});

	onMount(() => {
		if (session.can('ListMcpTokens')) void tokens.refresh();
		const timer = setInterval(() => {
			now = Date.now();
		}, 15_000);
		return () => {
			clearInterval(timer);
			tokens.stop();
		};
	});

	function askCreate() {
		now = Date.now();
		name = '';
		until = presetUntil(7, now);
		nameError = null;
		untilError = null;
		creating = true;
	}

	function pickPreset(days: number) {
		now = Date.now();
		until = presetUntil(days, now);
		untilError = null;
	}

	function validate(): boolean {
		now = Date.now();
		if (name === '') nameError = 'Enter a name for this token.';
		else if (!NAME.test(name)) nameError = NAME_REFUSED;
		else nameError = null;
		const range = rangeError(until, expiresAt, now);
		if (until === '') untilError = 'Enter when the token ends in UTC.';
		else untilError = null;
		return nameError === null && untilError === null && range === null;
	}

	async function create(proof: Proof) {
		if (expiresAt === null) throw new UserError('Pick when the token ends.');
		const { token } = await api().createMcpToken({ name, expiresAt, proof });
		made = { name, token };
		configCopy = 'idle';
		creating = false;
		if (session.can('ListMcpTokens')) await tokens.refresh();
	}

	async function copyConfig() {
		try {
			await navigator.clipboard.writeText(MCP_CONFIG);
			configCopy = 'copied';
		} catch {
			configCopy = 'failed';
		}
	}

	function forgetCopiedConfig() {
		if (configCopy === 'copied') configCopy = 'idle';
	}

	function markSaved() {
		made = null;
		configCopy = 'idle';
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
		<button type="button" class="primary" disabled={made !== null} onclick={askCreate}>
			Create a token
		</button>
	{/if}
</PageHead>

{#if made !== null}
	<section class="card stack" aria-labelledby="made">
		<h2 id="made">The token {made.name}</h2>
		<p class="banner warn">
			<strong>Save this token now.</strong> It is never shown again. Whoever has it can read what you
			may read.
		</p>
		<div class="token-group">
			<span class="small soft">One-time token</span>
			<div class="token-box">
				<Identifier value={made.token} label="token" whole />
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
					{configCopy === 'copied' ? 'Copied' : 'Copy config'}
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
			{#if configCopy === 'failed'}
				<p class="banner bad small" role="alert">
					Could not copy the client config. Select and copy it by hand.
				</p>
			{/if}
		</div>
		<div class="row">
			<button type="button" class="primary" onclick={markSaved}>I saved it</button>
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

{#if creating}
	<ConfirmDialog
		title="Create an MCP token?"
		confirmLabel="Create token"
		stepUp="passkey"
		{validate}
		onconfirm={create}
		onclose={() => (creating = false)}
	>
		{#snippet effect()}
			<p>
				Whoever has it can read what you may read, for as long as you may. It can't change anything.
			</p>
		{/snippet}
		<Field label="Name" error={nameError} hint={NAME_HINT}>
			{#snippet children(control)}
				<input
					{...control}
					type="text"
					required
					maxlength="64"
					bind:value={name}
					oninput={() => (nameError = null)}
				/>
			{/snippet}
		</Field>
		<Field
			label="Ends at (UTC)"
			error={untilRangeError === null ? untilError : null}
			hint={`Times are in UTC · Now: ${nowUtc} · At most 30 days from now.`}
		>
			{#snippet children(control)}
				<div class="presets row" role="group" aria-label="Expiry presets">
					{#each PRESETS as preset (preset.days)}
						<button
							type="button"
							class="compact preset"
							aria-pressed={until === presetUntil(preset.days, now)}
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
					min={minUntil}
					max={maxUntil}
					aria-invalid={untilError !== null || untilRangeError !== null ? 'true' : undefined}
					bind:value={until}
					oninput={() => (untilError = null)}
				/>
			{/snippet}
		</Field>
		{#if untilRangeError !== null}
			<p class="banner bad small" role="alert">{untilRangeError}</p>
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
