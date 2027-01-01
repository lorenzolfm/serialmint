<script lang="ts">
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Field from '#lib/components/Field.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api } from '#lib/api/client.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { dateTime, duration, number, sats, short } from '#lib/format.ts';
	import { utf8Bytes } from '#lib/parse.ts';
	import { Loaded } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	type PendingChange =
		| { readonly kind: 'mint'; readonly disable: boolean }
		| { readonly kind: 'melt'; readonly disable: boolean }
		| { readonly kind: 'motd-set'; message: string; error: string | null }
		| { readonly kind: 'motd-clear' };

	interface DialogCopy {
		readonly title: string;
		readonly label: string;
		readonly told: string;
	}

	const MOTD_BYTES_MAX = 1024;

	const controls = new Loaded((signal) => api().getControls({}, { signal }));

	let change = $state<PendingChange | null>(null);
	let effectiveMotd = $derived(controls.data?.effectiveMotd ?? controls.data?.motd);
	let configuredMotd = $derived(controls.data?.configuredMotd);

	onMount(() => {
		if (session.can('GetControls')) void controls.refresh();
		return controls.stop;
	});

	function dialogCopy(pending: PendingChange): DialogCopy {
		switch (pending.kind) {
			case 'mint':
				return pending.disable
					? { title: 'Turn minting off?', label: 'Turn minting off', told: 'Minting is off.' }
					: { title: 'Turn minting on?', label: 'Turn minting on', told: 'Minting is on.' };
			case 'melt':
				return pending.disable
					? { title: 'Turn melting off?', label: 'Turn melting off', told: 'Melting is off.' }
					: { title: 'Turn melting on?', label: 'Turn melting on', told: 'Melting is on.' };
			case 'motd-clear':
				return {
					title: 'Clear the message?',
					label: 'Clear message',
					told: 'The message is cleared.'
				};
			case 'motd-set':
				return { title: 'Change the message?', label: 'Set message', told: 'The message is set.' };
		}
	}

	function clearMessageError() {
		if (change !== null && change.kind === 'motd-set') change.error = null;
	}

	function validate(): boolean {
		if (change === null || change.kind !== 'motd-set') return true;
		const trimmed = change.message.trim();
		if (trimmed === '') {
			change.error = 'Enter a message to show wallets.';
			return false;
		}
		if (utf8Bytes(trimmed) > MOTD_BYTES_MAX) {
			change.error = `Keep the message within ${number(MOTD_BYTES_MAX)} bytes.`;
			return false;
		}
		change.error = null;
		return true;
	}

	async function apply(proof: Proof) {
		const pending = change;
		if (pending === null) return;
		const { told } = dialogCopy(pending);
		await api().setControls({
			...(pending.kind === 'mint' ? { mintDisabled: pending.disable } : {}),
			...(pending.kind === 'melt' ? { meltDisabled: pending.disable } : {}),
			motdUpdate:
				pending.kind === 'motd-set'
					? { case: 'set', value: pending.message.trim() }
					: pending.kind === 'motd-clear'
						? { case: 'clear', value: {} }
						: { case: 'keep', value: {} },
			proof
		});
		change = null;
		notice.show(told);
		await controls.refresh();
	}
</script>

<PageHead title="Controls" about="What the mint accepts right now, and what it tells wallets.">
	{#if session.can('GetControls')}
		<RefreshButton
			loading={controls.loading}
			loadedAtMilliseconds={controls.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={controls.refresh}
		/>
	{/if}
</PageHead>

<Gate needs="GetControls">
	<Loadable of={controls} what="the controls">
		{#snippet children(now)}
			<div class="stack">
				<div class="pair">
					<section class="card stack">
						<div class="between">
							<h2>Minting</h2>
							{#if now.mintDisabled}
								<Badge tone="warn">Off</Badge>
							{:else}
								<Badge tone="good">On</Badge>
							{/if}
						</div>
						<p class="soft">
							{now.mintDisabled
								? 'The mint refuses new mint quotes. Nobody can add money.'
								: 'Anyone can ask for an invoice and turn sats into ecash.'}
						</p>
						{#if session.can('SetControls')}
							{const turn = $derived(now.mintDisabled ? 'Turn on' : 'Turn off')}
							<div>
								<button
									type="button"
									aria-label="{turn} minting"
									onclick={() => (change = { kind: 'mint', disable: !now.mintDisabled })}
								>
									{turn}
								</button>
							</div>
						{/if}
					</section>
					<section class="card stack">
						<div class="between">
							<h2>Melting</h2>
							{#if now.meltDisabled}
								<Badge tone="warn">Off</Badge>
							{:else}
								<Badge tone="good">On</Badge>
							{/if}
						</div>
						<p class="soft">
							{now.meltDisabled
								? 'The mint refuses new melts. Nobody can withdraw to Lightning.'
								: 'Anyone with ecash can withdraw it to Lightning.'}
						</p>
						{#if session.can('SetControls')}
							{const turn = $derived(now.meltDisabled ? 'Turn on' : 'Turn off')}
							<div>
								<button
									type="button"
									aria-label="{turn} melting"
									onclick={() => (change = { kind: 'melt', disable: !now.meltDisabled })}
								>
									{turn}
								</button>
							</div>
						{/if}
					</section>
				</div>

				<section class="card stack">
					<div class="between">
						<h2>Message of the day</h2>
						{#if now.motd !== undefined}
							<Badge>Override</Badge>
						{:else if effectiveMotd !== undefined}
							<Badge>From MINT_MOTD</Badge>
						{/if}
					</div>
					{#if effectiveMotd !== undefined}
						<p class="message">{effectiveMotd}</p>
						{#if now.motd === undefined}
							<p class="small soft">
								Set in <code>MINT_MOTD</code>. Setting a message here overrides it without
								redeploying.
							</p>
						{/if}
					{:else if configuredMotd?.case === 'configuredMotdUnset'}
						<p class="soft">No message is shown to wallets.</p>
					{:else}
						<p class="soft">
							No message is set here. Wallets see <code>MINT_MOTD</code>, if the mint has one.
						</p>
					{/if}
					{#if session.can('SetControls')}
						<div class="row">
							<button
								type="button"
								onclick={() =>
									(change = { kind: 'motd-set', message: now.motd ?? '', error: null })}
							>
								{now.motd === undefined ? 'Set a message' : 'Change message'}
							</button>
							{#if now.motd !== undefined}
								<button
									type="button"
									class="quiet"
									onclick={() => (change = { kind: 'motd-clear' })}
								>
									Clear message
								</button>
							{/if}
						</div>
					{/if}
				</section>

				{#if now.limits}
					<section class="card stack">
						<div>
							<h2 id="limits">Limits</h2>
							<p class="soft small">
								These come from the mint's configuration. Change the variable and deploy again.
							</p>
						</div>
						<ScrollRegion labelledBy="limits">
							<table>
								<thead>
									<tr>
										<th scope="col">Limit</th>
										<th scope="col" class="num">Value</th>
										<th scope="col">Variable</th>
									</tr>
								</thead>
								<tbody>
									<tr>
										<th scope="row">Most ecash the mint may owe</th>
										<td class="num">
											{now.limits.liabilitiesMaxSatoshis === undefined
												? 'No cap'
												: sats(now.limits.liabilitiesMaxSatoshis)}
										</td>
										<td><code>MINT_LIABILITIES_MAX</code></td>
									</tr>
									<tr>
										<th scope="row">Smallest mint</th>
										<td class="num">{sats(now.limits.mintMinSatoshis)}</td>
										<td><code>MINT_MIN_AMOUNT</code></td>
									</tr>
									<tr>
										<th scope="row">Largest mint</th>
										<td class="num">{sats(now.limits.mintMaxSatoshis)}</td>
										<td><code>MINT_MAX_AMOUNT</code></td>
									</tr>
									<tr>
										<th scope="row">Smallest melt</th>
										<td class="num">{sats(now.limits.meltMinSatoshis)}</td>
										<td><code>MELT_MIN_AMOUNT</code></td>
									</tr>
									<tr>
										<th scope="row">Largest melt</th>
										<td class="num">{sats(now.limits.meltMaxSatoshis)}</td>
										<td><code>MELT_MAX_AMOUNT</code></td>
									</tr>
									<tr>
										<th scope="row">Life of a mint quote</th>
										<td class="num">{duration(now.limits.mintQuoteLife)}</td>
										<td><code>MINT_QUOTE_LIFE_SECONDS</code></td>
									</tr>
									<tr>
										<th scope="row">Life of a melt quote</th>
										<td class="num">{duration(now.limits.meltQuoteLife)}</td>
										<td><code>MELT_QUOTE_LIFE_SECONDS</code></td>
									</tr>
								</tbody>
							</table>
						</ScrollRegion>
					</section>
				{/if}

				<p class="small soft">
					{#if now.lastChange}
						Last changed {dateTime(now.lastChange.at)} by
						<span class="serial" title={now.lastChange.byPublicId}>
							{short(now.lastChange.byPublicId)}
						</span>.
					{:else}
						Nobody has changed these controls yet.
					{/if}
				</p>
			</div>
		{/snippet}
	</Loadable>
</Gate>

{#if change !== null}
	{const pending = $derived(change)}
	{const words = $derived(dialogCopy(pending))}
	<ConfirmDialog
		title={words.title}
		confirmLabel={words.label}
		danger={(pending.kind === 'mint' || pending.kind === 'melt') && pending.disable}
		stepUp="passkey"
		{validate}
		onconfirm={apply}
		onclose={() => (change = null)}
	>
		{#snippet effect()}
			{#if pending.kind === 'mint' && !pending.disable}
				<p>Anyone can ask for new mint quotes again, up to the mint's limits.</p>
			{:else if pending.kind === 'mint'}
				<p>The mint refuses every new mint quote from now on, on all pods.</p>
				<p>Invoices already given out can still be paid, and their ecash claimed.</p>
			{:else if pending.kind === 'melt' && !pending.disable}
				<p>Holders can withdraw their ecash to Lightning again.</p>
			{:else if pending.kind === 'melt'}
				<p>
					The mint refuses new melt quotes and new melts from now on, so nobody can withdraw to
					Lightning.
				</p>
				<p>Melts already pending go on.</p>
			{:else if pending.kind === 'motd-clear'}
				{#if configuredMotd?.case === 'configuredMotdText'}
					<p>Wallets stop seeing this message and will see <code>MINT_MOTD</code> instead:</p>
					<p class="banner fallback">{configuredMotd.value}</p>
				{:else if configuredMotd?.case === 'configuredMotdUnset'}
					<p>
						Wallets stop seeing this message. No <code>MINT_MOTD</code> is set, so wallets will see no
						message.
					</p>
				{:else}
					<p>
						Wallets stop seeing this message. They see <code>MINT_MOTD</code> instead, if the mint has
						one.
					</p>
				{/if}
			{:else}
				<p>Wallets show this message to everyone who uses the mint. It is public.</p>
			{/if}
		{/snippet}
		{#if pending.kind === 'motd-set'}
			{const motdBytes = $derived(utf8Bytes(pending.message.trim()))}
			<Field
				label="Message"
				error={pending.error}
				hint="{number(motdBytes)} / {number(MOTD_BYTES_MAX)} bytes"
			>
				{#snippet children(control)}
					<textarea {...control} required bind:value={pending.message} oninput={clearMessageError}
					></textarea>
				{/snippet}
			</Field>
		{/if}
	</ConfirmDialog>
{/if}

<style>
	.pair {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
		gap: 16px;
	}
	.message {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font-size: 17px;
	}
	.fallback {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
</style>
