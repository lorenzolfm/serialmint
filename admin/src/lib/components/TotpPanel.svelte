<script lang="ts">
	import { tick } from 'svelte';
	import { encode } from 'uqr';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import RecoveryCodes from '#lib/components/RecoveryCodes.svelte';
	import { api } from '#lib/api/client.ts';
	import { failureOf } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	type Stage =
		| { kind: 'idle' }
		| { kind: 'enrolling'; uri: string; password: string; code: string }
		| { kind: 'recovery'; codes: readonly [string, ...string[]] };

	type RefreshOutcome = { ok: true } | { ok: false; thrown: unknown };

	let stage = $state<Stage>({ kind: 'idle' });
	let busy = $state(false);
	let error = $state<string | null>(null);
	let removing = $state(false);
	let refreshEpoch = 0;
	let setupPrompt = $state.raw<HTMLParagraphElement>();
	let setupButton = $state.raw<HTMLButtonElement>();
	let removeButton = $state.raw<HTMLButtonElement>();
	let recoveryView = $state.raw<RecoveryCodes>();

	let uri = $derived(stage.kind === 'enrolling' ? stage.uri : null);
	let qr = $derived(uri === null ? null : encode(uri, { ecc: 'M', border: 3 }));
	let squares = $derived(
		qr?.data
			.flatMap((row, y) => row.map((dark, x) => (dark ? `M${x} ${y}h1v1h-1z` : '')))
			.join('') ?? ''
	);
	let setupKey = $derived(uri === null ? '' : (new URL(uri).searchParams.get('secret') ?? ''));

	$effect(() => {
		if (session.who?.totpOn && stage.kind === 'enrolling') stage = { kind: 'idle' };
	});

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

	function focusView() {
		if (stage.kind === 'recovery') recoveryView?.focus();
		else if (session.who?.totpOn) removeButton?.focus();
		else if (stage.kind === 'enrolling' && qr !== null) setupPrompt?.focus();
		else setupButton?.focus();
	}

	async function focusViewAfterTick() {
		await tick();
		focusView();
	}

	async function reportRefresh(epoch: number, refresh: Promise<RefreshOutcome>) {
		const refreshed = await refresh;
		if (!refreshed.ok && epoch === refreshEpoch) {
			const unsaved =
				stage.kind === 'recovery' ? 'Save your recovery codes before you reload. ' : '';
			error = `Your authenticator app is on. ${unsaved}${failureOf(refreshed.thrown).message}`;
		}
	}

	function start() {
		void attempt(async () => {
			refreshEpoch += 1;
			stage = {
				kind: 'enrolling',
				uri: (await api().enrolTotp({})).otpauthUri,
				password: '',
				code: ''
			};
			await focusViewAfterTick();
		});
	}

	function finish(event: SubmitEvent) {
		event.preventDefault();
		void attempt(async () => {
			if (stage.kind !== 'enrolling') return;
			try {
				const answer = await api().confirmTotp({
					password: stage.password,
					totpCode: stage.code.replace(/\s/g, '')
				});
				const [first, ...rest] = answer.recoveryCodes;
				stage =
					first === undefined ? { kind: 'idle' } : { kind: 'recovery', codes: [first, ...rest] };
				session.setTotpOn(true);
				notice.show('Your authenticator app is on.');
			} catch (thrown) {
				if (stage.kind === 'enrolling') stage.code = '';
				throw thrown;
			}
			const epoch = ++refreshEpoch;
			const refresh: Promise<RefreshOutcome> = session.identify().then(
				() => ({ ok: true }),
				(thrown: unknown) => ({ ok: false, thrown })
			);
			void reportRefresh(epoch, refresh);
			await focusViewAfterTick();
		});
	}

	function cancel() {
		if (busy) return;
		stage = { kind: 'idle' };
		error = null;
		void focusViewAfterTick();
	}

	function dismissRecovery() {
		stage = { kind: 'idle' };
		error = null;
		void focusViewAfterTick();
	}

	async function remove(proof: Proof) {
		refreshEpoch += 1;
		await api().removeTotp({ proof });
		session.setTotpOn(false);
		removing = false;
		notice.show('The authenticator app is removed.');
		await session.identify();
	}
</script>

<section class="card stack">
	<div class="between">
		<h2>Authenticator app</h2>
		{#if session.who?.totpOn}
			<Badge tone="good">On</Badge>
		{:else}
			<Badge tone="warn">Off</Badge>
		{/if}
	</div>

	{#if stage.kind === 'recovery'}
		<RecoveryCodes bind:this={recoveryView} codes={stage.codes} onsaved={dismissRecovery} />
	{:else if session.who?.totpOn}
		<p class="soft">Signing in with your password also asks for a code from your app.</p>
		<div>
			<button
				type="button"
				aria-label="Remove authenticator app"
				bind:this={removeButton}
				onclick={() => (removing = true)}
			>
				Remove
			</button>
		</div>
	{:else if stage.kind === 'enrolling' && qr !== null}
		<p tabindex="-1" bind:this={setupPrompt}>
			Scan this with your authenticator app, then enter the code it shows.
		</p>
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
				<input
					type="password"
					autocomplete="current-password"
					required
					bind:value={stage.password}
				/>
			</label>
			<label class="field">
				<span>Code from the app</span>
				<input
					type="text"
					inputmode="numeric"
					autocomplete="one-time-code"
					required
					bind:value={stage.code}
				/>
			</label>
			<div class="row">
				<button type="submit" class="primary" disabled={busy}>
					{busy ? 'Checking…' : 'Turn on'}
				</button>
				<button type="button" disabled={busy} onclick={cancel}>Cancel</button>
			</div>
		</form>
	{:else}
		<p class="soft">Add a second step to signing in with your password.</p>
		<div>
			<button type="button" disabled={busy} bind:this={setupButton} onclick={start}>
				Set up an authenticator app
			</button>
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
</style>
