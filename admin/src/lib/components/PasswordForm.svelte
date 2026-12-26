<script lang="ts">
	import { api } from '#lib/api/client.ts';
	import { failureOf } from '#lib/api/failure.ts';
	import { secondFactor } from '#lib/api/second-factor.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const SHORTEST = 15;

	let { onchanged }: { onchanged: () => Promise<void> } = $props();

	let current = $state('');
	let next = $state('');
	let again = $state('');
	let code = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	let totpOn = $derived(session.who?.totpOn ?? false);

	$effect(() => {
		if (!totpOn) code = '';
	});

	async function change(event: SubmitEvent) {
		event.preventDefault();
		if (busy) return;
		error = null;
		if ([...next].length < SHORTEST) {
			error = `The new password needs at least ${SHORTEST} characters.`;
			return;
		}
		if (next !== again) {
			error = 'The two new passwords are different.';
			return;
		}
		const factor = secondFactor(totpOn ? code : '');
		if (totpOn && factor.case === 'none') {
			error = 'Enter a code from your authenticator app or a recovery code.';
			return;
		}
		busy = true;
		try {
			await api().changePassword({
				currentPassword: current,
				newPassword: next,
				secondFactor: factor
			});
			current = '';
			next = '';
			again = '';
			try {
				await onchanged();
			} catch (thrown) {
				error = `Your password is changed. ${failureOf(thrown).message}`;
			}
		} catch (thrown) {
			error = failureOf(thrown).message;
		} finally {
			code = '';
			busy = false;
		}
	}
</script>

<form class="stack" onsubmit={(event) => void change(event)}>
	<label class="field">
		<span>Current password</span>
		<input type="password" autocomplete="current-password" required bind:value={current} />
	</label>
	<label class="field">
		<span>New password</span>
		<input type="password" autocomplete="new-password" required bind:value={next} />
		<small>At least {SHORTEST} characters.</small>
	</label>
	<label class="field">
		<span>New password again</span>
		<input type="password" autocomplete="new-password" required bind:value={again} />
	</label>
	{#if totpOn}
		<label class="field">
			<span>Authenticator or recovery code</span>
			<input type="text" autocomplete="one-time-code" required bind:value={code} />
			<small>Enter a 6-digit code from your authenticator app or a recovery code.</small>
		</label>
	{/if}
	{#if error !== null}
		<p class="banner bad" role="alert">{error}</p>
	{/if}
	<div class="row">
		<button type="submit" class="primary" disabled={busy}>
			{busy ? 'Changing…' : 'Change password'}
		</button>
	</div>
</form>
