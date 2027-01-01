<script lang="ts">
	import { onMount } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api } from '#lib/api/client.ts';
	import { ago, dateTime, plural } from '#lib/format.ts';
	import type { DeadMessage } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { reasonProblem } from '#lib/parse.ts';
	import { redactJson, redactText } from '#lib/redact.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const messages = new Paged<DeadMessage, bigint>(async (after, signal) => {
		const answer = await api().listDeadMessages({ after }, { signal });
		return { rows: answer.messages, next: answer.nextAfter };
	});

	let picked = $state.raw<{ message: DeadMessage; way: 'revive' | 'dismiss' } | null>(null);
	let reason = $state('');
	let reasonError = $state<string | null>(null);

	onMount(() => {
		if (session.can('ListDeadMessages')) void messages.refresh();
		return messages.stop;
	});

	function ask(message: DeadMessage, way: 'revive' | 'dismiss') {
		reason = '';
		reasonError = null;
		picked = { message, way };
	}

	function validate(): boolean {
		if (picked?.way !== 'dismiss') return true;
		reasonError = reasonProblem(reason);
		return reasonError === null;
	}

	async function confirm() {
		if (picked === null) return;
		const { message, way } = picked;
		if (way === 'revive') await api().reviveMessage({ id: message.id });
		else await api().dismissMessage({ id: message.id, reason });
		picked = null;
		notice.show(
			way === 'revive'
				? `Message ${message.id} is queued again.`
				: `Message ${message.id} is deleted.`
		);
		await messages.refresh();
	}
</script>

<PageHead
	title="Dead messages"
	about="Work the mint queued for itself and gave up on after too many failed attempts."
>
	{#if session.can('ListDeadMessages')}
		<RefreshButton
			loading={messages.first.loading}
			loadedAtMilliseconds={messages.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={messages.refresh}
		/>
	{/if}
</PageHead>

<Gate needs="ListDeadMessages">
	<Loadable
		of={messages.first}
		what="dead messages"
		empty={(page) => page.rows.length === 0}
		nothing="No dead messages. Everything the mint queued went through."
		retry={messages.refresh}
	>
		{#snippet children(page)}
			<ul class="stack">
				{#each page.rows as message (message.id)}
					<li class="card stack">
						<div class="between">
							<h2>Message {message.id} <code class="soft">{message.address}</code></h2>
							<div class="row">
								{#if session.can('ReviveMessage')}
									<button
										type="button"
										class="compact"
										aria-label="Revive message {message.id}"
										onclick={() => ask(message, 'revive')}
									>
										Revive
									</button>
								{/if}
								{#if session.can('DismissMessage')}
									<button
										type="button"
										class="compact"
										aria-label="Dismiss message {message.id}"
										onclick={() => ask(message, 'dismiss')}
									>
										Dismiss
									</button>
								{/if}
							</div>
						</div>
						<p class="banner bad error">{redactText(message.lastError)}</p>
						<dl class="facts">
							<div>
								<dt>Died</dt>
								<dd title={dateTime(message.deadAt)}>{ago(message.deadAt)}</dd>
							</div>
							<div>
								<dt>Queued</dt>
								<dd>{dateTime(message.createdAt)}</dd>
							</div>
							<div>
								<dt>Tried</dt>
								<dd>
									{plural(message.attempts, 'time')}, revived {plural(message.revivals, 'time')}
								</dd>
							</div>
							{#if message.expiresAt}
								<div>
									<dt>Expires</dt>
									<dd>{dateTime(message.expiresAt)}</dd>
								</div>
							{/if}
						</dl>
						<details>
							<summary>Contents<span class="hush">{` for message ${message.id}`}</span></summary>
							<ScrollRegion as="pre" label="Message {message.id} contents">
								{redactJson(message.payload)}
							</ScrollRegion>
						</details>
					</li>
				{/each}
			</ul>
		{/snippet}
	</Loadable>
	<MoreRows of={messages} />
</Gate>

{#if picked !== null}
	{const { message, way } = $derived(picked)}
	<ConfirmDialog
		title={way === 'revive' ? `Revive message ${message.id}?` : `Dismiss message ${message.id}?`}
		confirmLabel={way === 'revive' ? 'Revive message' : 'Delete message'}
		danger={way === 'dismiss'}
		{validate}
		onconfirm={confirm}
		onclose={() => (picked = null)}
	>
		{#snippet effect()}
			{#if way === 'revive'}
				<p>The mint tries this message again right away, with a fresh set of attempts.</p>
				<p>For a melt, that can send its Lightning payment again. Check LND first.</p>
			{:else}
				<p>This deletes the message for good. Whatever it asked for never happens.</p>
				<p>The mint refuses this while a pending melt still needs the message.</p>
			{/if}
		{/snippet}
		{#if way === 'dismiss'}
			<Field label="Reason, kept in the admin log" error={reasonError}>
				{#snippet children(control)}
					<textarea
						{...control}
						required
						maxlength="1024"
						bind:value={reason}
						oninput={() => (reasonError = null)}></textarea>
				{/snippet}
			</Field>
		{/if}
	</ConfirmDialog>
{/if}

<style>
	h2 code {
		font-size: 14px;
		font-weight: 400;
	}
	.error {
		overflow-wrap: anywhere;
	}
	details {
		min-width: 0;
	}
	summary {
		position: relative;
		font-weight: 600;
		font-size: 14px;
		cursor: pointer;
	}
	details :global(pre) {
		margin-top: 8px;
		padding: 12px;
		border-radius: 8px;
		background: var(--raised);
		font-size: 13px;
	}
</style>
