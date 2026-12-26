<script lang="ts">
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

	let expiresAt = $derived(utcTimestamp(until));

	onMount(() => {
		if (session.can('ListMcpTokens')) void tokens.refresh();
		return tokens.stop;
	});

	function askCreate() {
		name = '';
		until = '';
		nameError = null;
		untilError = null;
		creating = true;
	}

	function validate(): boolean {
		if (name === '') nameError = 'Enter a name for this token.';
		else if (!NAME.test(name)) nameError = NAME_REFUSED;
		else nameError = null;
		untilError = expiresAt === null ? 'Enter when the token ends in UTC.' : null;
		return nameError === null && untilError === null;
	}

	async function create(proof: Proof) {
		if (expiresAt === null) throw new UserError('Pick when the token ends.');
		const { token } = await api().createMcpToken({ name, expiresAt, proof });
		made = { name, token };
		creating = false;
		if (session.can('ListMcpTokens')) await tokens.refresh();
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
		<p><Identifier value={made.token} label="token" whole /></p>
		<div>
			<button type="button" class="primary" onclick={() => (made = null)}>I saved it</button>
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
		<Field label="Ends at (UTC)" error={untilError} hint="At most 30 days from now.">
			{#snippet children(control)}
				<input
					{...control}
					type="datetime-local"
					required
					bind:value={until}
					oninput={() => (untilError = null)}
				/>
			{/snippet}
		</Field>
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
