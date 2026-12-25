<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { encode } from 'uqr';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import { api } from '#lib/api/client.ts';
	import { failureOf } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const LEAVE_PROMPT = 'Leave without saving your recovery codes? They are never shown again.';

	let uri = $state<string | null>(null);
	let password = $state('');
	let code = $state('');
	let recovery = $state.raw<readonly string[]>([]);
	let copied = $state(false);
	let busy = $state(false);
	let error = $state<string | null>(null);
	let removing = $state(false);

	beforeNavigate((navigation) => {
		if (recovery.length === 0) return;
		if (!window.confirm(LEAVE_PROMPT)) navigation.cancel();
	});

	function guardUnload(event: BeforeUnloadEvent) {
		if (recovery.length === 0) return;
		event.preventDefault();
	}

	let qr = $derived(uri === null ? null : encode(uri, { ecc: 'M', border: 3 }));
	let squares = $derived(
		qr?.data
			.flatMap((row, y) => row.map((dark, x) => (dark ? `M${x} ${y}h1v1h-1z` : '')))
			.join('') ?? ''
	);
	let setupKey = $derived(uri === null ? '' : (new URL(uri).searchParams.get('secret') ?? ''));

	async function attempt(work: () => Promise<void>) {
		if (busy) return;
		busy = true;
		error = null;
		try {
			await work();
		} catch (thrown) {
			error = failureOf(thrown).message;
		} finally {
			busy = false;
		}
	}

	function start() {
		void attempt(async () => {
			uri = (await api().enrolTotp({})).otpauthUri;
		});
	}

	function finish(event: SubmitEvent) {
		event.preventDefault();
		void attempt(async () => {
			try {
				const answer = await api().confirmTotp({ password, totpCode: code.replace(/\s/g, '') });
				recovery = answer.recoveryCodes;
				copied = false;
				uri = null;
				session.setTotpOn(true);
			} finally {
				password = '';
				code = '';
			}
			try {
				await session.identify();
			} catch (thrown) {
				error = `Your authenticator app is on. ${failureOf(thrown).message}`;
			}
		});
	}

	async function copyCodes() {
		try {
			await navigator.clipboard.writeText(recovery.join('\n'));
			copied = true;
			error = null;
		} catch {
			copied = false;
			error = 'Could not copy the recovery codes. Download them or copy them by hand.';
		}
	}

	function downloadCodes() {
		const blob = new Blob([`${recovery.join('\n')}\n`], { type: 'text/plain' });
		const url = URL.createObjectURL(blob);
		const link = document.createElement('a');
		link.href = url;
		link.download = 'serialmint-recovery-codes.txt';
		link.click();
		URL.revokeObjectURL(url);
	}

	function dismissRecovery() {
		recovery = [];
		copied = false;
		error = null;
	}

	async function remove(proof: Proof) {
		await api().removeTotp({ proof });
		removing = false;
		notice.show('The authenticator app is removed.');
		await session.identify();
	}
</script>

<svelte:window onbeforeunload={guardUnload} />

<section class="card stack">
	<div class="between">
		<h2>Authenticator app</h2>
		{#if session.who?.totpOn}
			<Badge tone="good">On</Badge>
		{:else}
			<Badge tone="warn">Off</Badge>
		{/if}
	</div>

	{#if recovery.length > 0}
		<div class="banner warn">
			<p>
				<strong>Save these recovery codes now.</strong> They are never shown again. Each one signs you
				in once if you lose your authenticator app.
			</p>
		</div>
		<ul class="codes serial">
			{#each recovery as one (one)}<li>{one}</li>{/each}
		</ul>
		<div class="row">
			<button type="button" onclick={() => void copyCodes()} onblur={() => (copied = false)}>
				{copied ? 'Copied' : 'Copy all'}
			</button>
			<button type="button" onclick={downloadCodes}>Download .txt</button>
			<button type="button" class="primary" onclick={dismissRecovery}>I saved them</button>
		</div>
	{:else if session.who?.totpOn}
		<p class="soft">Signing in with your password also asks for a code from your app.</p>
		<div>
			<button type="button" aria-label="Remove authenticator app" onclick={() => (removing = true)}>
				Remove
			</button>
		</div>
	{:else if uri !== null && qr !== null}
		<p>Scan this with your authenticator app, then enter the code it shows.</p>
		<svg
			viewBox="0 0 {qr.size} {qr.size}"
			role="img"
			aria-label="QR code for your authenticator app"
		>
			<rect width={qr.size} height={qr.size} />
			<path d={squares} />
		</svg>
		<p class="small soft">
			Can't scan it? Enter this key: <Identifier value={setupKey} label="setup key" whole />
		</p>
		<form class="stack" onsubmit={finish}>
			<label class="field">
				<span>Current password</span>
				<input type="password" autocomplete="current-password" required bind:value={password} />
			</label>
			<label class="field">
				<span>Code from the app</span>
				<input
					type="text"
					inputmode="numeric"
					autocomplete="one-time-code"
					required
					bind:value={code}
				/>
			</label>
			<div class="row">
				<button type="submit" class="primary" disabled={busy}>
					{busy ? 'Checking…' : 'Turn on'}
				</button>
				<button type="button" disabled={busy} onclick={() => (uri = null)}>Cancel</button>
			</div>
		</form>
	{:else}
		<p class="soft">Add a second step to signing in with your password.</p>
		<div>
			<button type="button" disabled={busy} onclick={start}>Set up an authenticator app</button>
		</div>
	{/if}
	{#if error !== null}<p class="banner bad" role="alert">{error}</p>{/if}
</section>

{#if removing}
	<ConfirmDialog
		title="Remove the authenticator app?"
		confirmLabel="Remove"
		danger
		stepUp="passkey-or-password"
		onconfirm={remove}
		onclose={() => (removing = false)}
	>
		{#snippet effect()}
			<p>Your password alone will sign you in, and your recovery codes stop working.</p>
		{/snippet}
	</ConfirmDialog>
{/if}

<style>
	svg {
		width: 200px;
		border-radius: 8px;
	}
	rect {
		fill: #ffffff;
	}
	path {
		fill: #0a2b27;
	}
	.codes {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
		gap: 8px 20px;
		padding: 14px 16px;
		border-radius: 8px;
		background: var(--raised);
		font-size: 16px;
	}
</style>
