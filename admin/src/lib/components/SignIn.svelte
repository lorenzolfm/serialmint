<script lang="ts">
	import { onMount } from 'svelte';
	import { failureOf } from '#lib/api/failure.ts';
	import { passkeysSupported } from '#lib/api/webauthn.ts';
	import { session } from '#lib/state/session.svelte.ts';

	let email = $state('');
	let password = $state('');
	let code = $state('');
	let busy = $state<'password' | 'passkey' | null>(null);
	let error = $state<string | null>(null);
	let passkeys = $state(true);

	onMount(() => {
		passkeys = passkeysSupported();
	});

	async function attempt(way: 'password' | 'passkey') {
		if (busy !== null) return;
		busy = way;
		error = null;
		try {
			if (way === 'passkey') await session.signInWithPasskey();
			else await session.signIn(email, password, code);
			password = '';
			code = '';
		} catch (thrown) {
			error = failureOf(thrown).message;
			if (way === 'password') code = '';
		} finally {
			busy = null;
		}
	}

	function submit(event: SubmitEvent) {
		event.preventDefault();
		void attempt('password');
	}
</script>

<svelte:head>
	<title>Sign in · serialmint admin</title>
</svelte:head>

<main>
	<div class="card stack">
		<div>
			<p class="brand">serialmint <span>admin</span></p>
			<h1>Sign in</h1>
		</div>
		{#if session.problem !== null && error === null}
			<p class="banner warn" role="status">{session.problem}</p>
		{/if}
		{#if error !== null}
			<p class="banner bad" role="alert">{error}</p>
		{/if}
		<button
			type="button"
			class="primary"
			disabled={busy !== null || !passkeys}
			onclick={() => void attempt('passkey')}
		>
			{busy === 'passkey' ? 'Waiting for your passkey…' : 'Sign in with a passkey'}
		</button>
		{#if !passkeys}
			<p class="small soft">This browser does not support passkeys.</p>
		{/if}
		<p class="or soft small"><span>or with your password</span></p>
		<form class="stack" onsubmit={submit}>
			<label class="field">
				<span>Email</span>
				<input type="email" autocomplete="username" required bind:value={email} />
			</label>
			<label class="field">
				<span>Password</span>
				<input type="password" autocomplete="current-password" required bind:value={password} />
			</label>
			<label class="field">
				<span>Authenticator or recovery code</span>
				<input type="text" autocomplete="one-time-code" bind:value={code} />
				<small>Leave it empty if you have no authenticator app set up.</small>
			</label>
			<button type="submit" disabled={busy !== null}>
				{busy === 'password' ? 'Signing in…' : 'Sign in with password'}
			</button>
		</form>
		<p class="small soft">Signing in here ends any other session you have open.</p>
	</div>
</main>

<style>
	main {
		display: grid;
		place-items: center;
		min-height: 100dvh;
		padding: 24px;
	}
	.card {
		width: min(420px, 100%);
		padding: 28px;
	}
	.brand {
		font: 400 18px / 1.1 var(--display);
	}
	.brand span {
		color: var(--copper);
	}
	h1 {
		margin-top: 14px;
	}
	.or {
		display: flex;
		align-items: center;
		gap: 12px;
	}
	.or::before,
	.or::after {
		content: '';
		flex: 1;
		height: 1px;
		background: var(--line);
	}
</style>
