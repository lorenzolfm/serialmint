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

	type Change = 'mint' | 'melt' | 'motd-set' | 'motd-clear';

	const MOTD_BYTES_MAX = 1024;

	const controls = new Loaded((signal) => api().getControls({}, { signal }));

	let change = $state<Change | null>(null);
	let message = $state('');
	let messageError = $state<string | null>(null);
	let mintOff = $derived(controls.data?.mintDisabled ?? false);
	let meltOff = $derived(controls.data?.meltDisabled ?? false);
	let motd = $derived(message.trim());
	let motdBytes = $derived(utf8Bytes(motd));
	let effectiveMotd = $derived(controls.data?.effectiveMotd ?? controls.data?.motd);
	let configuredMotd = $derived(controls.data?.configuredMotd);

	onMount(() => {
		if (session.can('GetControls')) void controls.refresh();
		return controls.stop;
	});

	function ask(next: Change) {
		message = controls.data?.motd ?? '';
		messageError = null;
		change = next;
	}

	function validate(): boolean {
		if (change !== 'motd-set') return true;
		if (motd === '') {
			messageError = 'Enter a message to show wallets.';
			return false;
		}
		if (motdBytes > MOTD_BYTES_MAX) {
			messageError = `Keep the message within ${number(MOTD_BYTES_MAX)} bytes.`;
			return false;
		}
		messageError = null;
		return true;
	}

	const words = $derived.by(() => {
		switch (change) {
			case 'mint':
				return mintOff
					? { title: 'Turn minting on?', label: 'Turn minting on', told: 'Minting is on.' }
					: { title: 'Turn minting off?', label: 'Turn minting off', told: 'Minting is off.' };
			case 'melt':
				return meltOff
					? { title: 'Turn melting on?', label: 'Turn melting on', told: 'Melting is on.' }
					: { title: 'Turn melting off?', label: 'Turn melting off', told: 'Melting is off.' };
			case 'motd-clear':
				return {
					title: 'Clear the message?',
					label: 'Clear message',
					told: 'The message is cleared.'
				};
			default:
				return { title: 'Change the message?', label: 'Set message', told: 'The message is set.' };
		}
	});

	async function apply(proof: Proof) {
		const told = words.told;
		await api().setControls({
			...(change === 'mint' ? { mintDisabled: !mintOff } : {}),
			...(change === 'melt' ? { meltDisabled: !meltOff } : {}),
			motdUpdate:
				change === 'motd-set'
					? { case: 'set', value: motd }
					: change === 'motd-clear'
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
								<button type="button" aria-label="{turn} minting" onclick={() => ask('mint')}>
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
								<button type="button" aria-label="{turn} melting" onclick={() => ask('melt')}>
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
							<button type="button" onclick={() => ask('motd-set')}>
								{now.motd === undefined ? 'Set a message' : 'Change message'}
							</button>
							{#if now.motd !== undefined}
								<button type="button" class="quiet" onclick={() => ask('motd-clear')}>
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
	<ConfirmDialog
		title={words.title}
		confirmLabel={words.label}
		danger={(change === 'mint' && !mintOff) || (change === 'melt' && !meltOff)}
		stepUp="passkey"
		{validate}
		onconfirm={apply}
		onclose={() => (change = null)}
	>
		{#snippet effect()}
			{#if change === 'mint' && mintOff}
				<p>Anyone can ask for new mint quotes again, up to the mint's limits.</p>
			{:else if change === 'mint'}
				<p>The mint refuses every new mint quote from now on, on all pods.</p>
				<p>Invoices already given out can still be paid, and their ecash claimed.</p>
			{:else if change === 'melt' && meltOff}
				<p>Holders can withdraw their ecash to Lightning again.</p>
			{:else if change === 'melt'}
				<p>
					The mint refuses new melt quotes and new melts from now on, so nobody can withdraw to
					Lightning.
				</p>
				<p>Melts already pending go on.</p>
			{:else if change === 'motd-clear'}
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
		{#if change === 'motd-set'}
			<Field
				label="Message"
				error={messageError}
				hint="{number(motdBytes)} / {number(MOTD_BYTES_MAX)} bytes"
			>
				{#snippet children(control)}
					<textarea {...control} required bind:value={message} oninput={() => (messageError = null)}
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
