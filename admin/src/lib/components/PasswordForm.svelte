<script lang="ts">
	import { tick } from 'svelte';
	import { api } from '#lib/api/client.ts';
	import { failureOf } from '#lib/api/failure.ts';
	import { secondFactor } from '#lib/api/second-factor.ts';
	import type { SecondFactor } from '#lib/api/second-factor.ts';
	import Field from '#lib/components/Field.svelte';
	import { session } from '#lib/state/session.svelte.ts';

	const SHORTEST = 15;
	const PASSWORDS_DIFFERENT = 'The two new passwords are different.';

	type FieldErrors = Record<'current' | 'next' | 'again' | 'code', string | null>;
	type ValidatedChange =
		| { ok: true; currentPassword: string; newPassword: string; secondFactor: SecondFactor }
		| { ok: false; errors: FieldErrors };

	function noErrors(): FieldErrors {
		return { current: null, next: null, again: null, code: null };
	}

	function validateChange(
		currentPassword: string,
		newPassword: string,
		confirmPassword: string,
		codeText: string,
		requireCode: boolean
	): ValidatedChange {
		const factor = secondFactor(requireCode ? codeText : '');
		const errors: FieldErrors = {
			current: currentPassword === '' ? 'Enter your current password.' : null,
			next:
				[...newPassword].length < SHORTEST
					? `The new password needs at least ${SHORTEST} characters.`
					: null,
			again:
				confirmPassword === ''
					? 'Enter the new password again.'
					: newPassword !== confirmPassword
						? PASSWORDS_DIFFERENT
						: null,
			code:
				requireCode && factor.case === 'none'
					? 'Enter a code from your authenticator app or a recovery code.'
					: null
		};
		if (
			errors.current !== null ||
			errors.next !== null ||
			errors.again !== null ||
			errors.code !== null
		) {
			return { ok: false, errors };
		}
		return { ok: true, currentPassword, newPassword, secondFactor: factor };
	}

	let { onchanged }: { onchanged: () => Promise<void> } = $props();

	let form = $state.raw<HTMLFormElement>();
	let current = $state('');
	let next = $state('');
	let again = $state('');
	let code = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	let fieldErrors = $state<FieldErrors>(noErrors());
	let totpOn = $derived(session.who?.totpOn ?? false);

	$effect(() => {
		if (!totpOn) {
			code = '';
			fieldErrors.code = null;
		}
	});

	function clearNextError() {
		fieldErrors.next = null;
		if (fieldErrors.again === PASSWORDS_DIFFERENT) fieldErrors.again = null;
	}

	async function change(event: SubmitEvent) {
		event.preventDefault();
		if (busy) return;
		error = null;
		const validated = validateChange(current, next, again, code, totpOn);
		if (!validated.ok) {
			fieldErrors = validated.errors;
			await tick();
			form?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
			return;
		}
		fieldErrors = noErrors();
		busy = true;
		try {
			await api().changePassword({
				currentPassword: validated.currentPassword,
				newPassword: validated.newPassword,
				secondFactor: validated.secondFactor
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

<form bind:this={form} class="stack" novalidate onsubmit={(event) => void change(event)}>
	<Field label="Current password" error={fieldErrors.current}>
		{#snippet children(control)}
			<input
				{...control}
				type="password"
				autocomplete="current-password"
				required
				bind:value={current}
				oninput={() => (fieldErrors.current = null)}
			/>
		{/snippet}
	</Field>
	<Field label="New password" error={fieldErrors.next} hint="At least {SHORTEST} characters.">
		{#snippet children(control)}
			<input
				{...control}
				type="password"
				autocomplete="new-password"
				required
				bind:value={next}
				oninput={clearNextError}
			/>
		{/snippet}
	</Field>
	<Field label="New password again" error={fieldErrors.again}>
		{#snippet children(control)}
			<input
				{...control}
				type="password"
				autocomplete="new-password"
				required
				bind:value={again}
				oninput={() => (fieldErrors.again = null)}
			/>
		{/snippet}
	</Field>
	{#if totpOn}
		<Field
			label="Authenticator or recovery code"
			error={fieldErrors.code}
			hint="Enter a 6-digit code from your authenticator app or a recovery code."
		>
			{#snippet children(control)}
				<input
					{...control}
					type="text"
					autocomplete="one-time-code"
					required
					bind:value={code}
					oninput={() => (fieldErrors.code = null)}
				/>
			{/snippet}
		</Field>
	{/if}
	{#if error !== null}
		<p class="banner bad" role="alert">{error}</p>
	{/if}
	<div class="row">
		<button type="submit" class="primary" aria-disabled={busy ? 'true' : undefined}>
			{busy ? 'Changing…' : 'Change password'}
		</button>
	</div>
</form>
