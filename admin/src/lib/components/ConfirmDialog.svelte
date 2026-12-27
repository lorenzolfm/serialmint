<script lang="ts">
	import { onMount, tick } from 'svelte';
	import type { Snippet } from 'svelte';
	import { failureOf } from '#lib/api/failure.ts';
	import { passwordProof, secondFactor } from '#lib/api/second-factor.ts';
	import { passkeyProof } from '#lib/api/webauthn.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import Field from '#lib/components/Field.svelte';
	import { session } from '#lib/state/session.svelte.ts';

	type Approval =
		| { stepUp?: 'none'; onconfirm: () => Promise<void> }
		| {
				stepUp: 'passkey' | 'password' | 'passkey-or-password';
				onconfirm: (proof: Proof) => Promise<void>;
		  };

	type Props = Approval & {
		title: string;
		confirmLabel: string;
		danger?: boolean;
		validate?: () => boolean;
		effect: Snippet;
		children?: Snippet;
		onclose: () => void;
	};

	let {
		title,
		confirmLabel,
		danger = false,
		validate,
		effect: effectSnippet,
		children,
		onclose,
		...approval
	}: Props = $props();

	let dialog: HTMLDialogElement;
	let opener: HTMLElement | null = null;
	let unmounted = false;
	let busy = $state(false);
	let error = $state<string | null>(null);
	let passwordError = $state<string | null>(null);
	let codeError = $state<string | null>(null);
	let withPassword = $state(false);
	let password = $state('');
	let code = $state('');

	const heading = $props.id();
	let stepUp = $derived(approval.stepUp ?? 'none');
	let needsPassword = $derived(
		stepUp === 'password' || (stepUp === 'passkey-or-password' && withPassword)
	);
	let totpOn = $derived(session.who?.totpOn ?? false);
	let label = $derived(
		stepUp === 'none' || needsPassword ? confirmLabel : `${confirmLabel} with passkey`
	);

	$effect(() => {
		if (!totpOn) {
			code = '';
			codeError = null;
		}
	});

	function restoreFocus() {
		if (opener !== null && opener.isConnected && !opener.matches(':disabled')) opener.focus();
		else document.getElementById('main')?.focus();
	}

	onMount(() => {
		const active = document.activeElement;
		if (active instanceof HTMLElement && active !== document.body) opener = active;
		dialog.showModal();
		return () => {
			unmounted = true;
			dialog.close();
			restoreFocus();
		};
	});

	async function confirm(event: SubmitEvent) {
		event.preventDefault();
		if (busy) return;
		error = null;
		const fieldsValid = validate?.() ?? true;
		passwordError = needsPassword && password === '' ? 'Enter your current password.' : null;
		codeError =
			needsPassword && totpOn && secondFactor(code).case === 'none'
				? 'Enter a code from your authenticator app or a recovery code.'
				: null;
		if (!fieldsValid || passwordError !== null || codeError !== null) {
			await tick();
			dialog.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
			return;
		}
		busy = true;
		try {
			if (approval.stepUp === undefined || approval.stepUp === 'none') {
				await approval.onconfirm();
			} else {
				await approval.onconfirm(
					needsPassword ? passwordProof(password, totpOn ? code : '') : await passkeyProof()
				);
			}
			password = '';
		} catch (thrown) {
			error = failureOf(thrown).message;
		} finally {
			code = '';
			busy = false;
		}
		if (unmounted) await restoreLostFocus();
	}

	async function restoreLostFocus() {
		await tick();
		const active = document.activeElement;
		if (active === document.body || active === opener) restoreFocus();
	}

	function dismiss() {
		if (!busy) dialog.close();
	}

	function togglePassword() {
		withPassword = !withPassword;
		password = '';
		code = '';
		passwordError = null;
		codeError = null;
	}

	function cancel(event: Event) {
		event.preventDefault();
		dismiss();
	}

	function closed() {
		if (unmounted) return;
		if (busy) {
			dialog.showModal();
		} else {
			password = '';
			code = '';
			passwordError = null;
			codeError = null;
			onclose();
		}
	}
</script>

<dialog bind:this={dialog} aria-labelledby={heading} oncancel={cancel} onclose={closed}>
	<form class="stack" novalidate onsubmit={(event) => void confirm(event)}>
		<h2 id={heading}>{title}</h2>
		<div class="effect stack">{@render effectSnippet()}</div>
		{@render children?.()}
		{#if needsPassword}
			<Field label="Current password" error={passwordError}>
				{#snippet children(control)}
					<input
						{...control}
						type="password"
						autocomplete="current-password"
						required
						bind:value={password}
						oninput={() => (passwordError = null)}
					/>
				{/snippet}
			</Field>
			{#if totpOn}
				<Field
					label="Authenticator or recovery code"
					error={codeError}
					hint="Enter a 6-digit code from your authenticator app or a recovery code."
				>
					{#snippet children(control)}
						<input
							{...control}
							type="text"
							autocomplete="one-time-code"
							required
							bind:value={code}
							oninput={() => (codeError = null)}
						/>
					{/snippet}
				</Field>
			{/if}
		{:else if stepUp !== 'none'}
			<p class="small soft">Your browser will ask for your passkey to approve this.</p>
		{/if}
		{#if stepUp === 'passkey-or-password'}
			<button type="button" class="quiet compact" onclick={togglePassword}>
				{withPassword ? 'Use a passkey instead' : 'Use your password instead'}
			</button>
		{/if}
		{#if error !== null}
			<p class="banner bad" role="alert">{error}</p>
		{/if}
		<div class="row actions">
			<button type="button" disabled={busy} onclick={dismiss}>Cancel</button>
			<button
				type="submit"
				class={danger ? 'danger' : 'primary'}
				aria-disabled={busy ? 'true' : undefined}
			>
				{busy ? 'Working…' : label}
			</button>
		</div>
	</form>
</dialog>

<style>
	dialog {
		width: min(560px, calc(100vw - 24px));
		max-height: calc(100dvh - 24px);
		padding: 24px;
		border: 1px solid var(--line);
		border-radius: 14px;
		background: var(--surface);
		color: var(--ink);
		overflow-y: auto;
	}
	dialog::backdrop {
		background: rgb(4 20 18 / 0.6);
	}
	h2 {
		font: 400 24px / 1.15 var(--display);
	}
	.effect {
		gap: 8px;
	}
	.actions {
		justify-content: end;
	}
	.quiet {
		justify-self: start;
		padding-left: 0;
	}
</style>
