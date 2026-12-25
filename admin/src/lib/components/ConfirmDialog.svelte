<script lang="ts">
	import { onMount, tick } from 'svelte';
	import type { Snippet } from 'svelte';
	import { failureOf } from '#lib/api/failure.ts';
	import { passwordProof } from '#lib/api/second-factor.ts';
	import { passkeyProof } from '#lib/api/webauthn.ts';
	import type { Proof } from '#lib/api/webauthn.ts';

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
		effect,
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
	let withPassword = $state(false);
	let password = $state('');
	let code = $state('');

	const heading = $props.id();
	const passwordId = `${heading}-password`;
	const passwordErrorId = `${heading}-password-error`;
	let stepUp = $derived(approval.stepUp ?? 'none');
	let needsPassword = $derived(
		stepUp === 'password' || (stepUp === 'passkey-or-password' && withPassword)
	);
	let label = $derived(
		stepUp === 'none' || needsPassword ? confirmLabel : `${confirmLabel} with passkey`
	);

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
		const passwordValid = !needsPassword || password !== '';
		passwordError = passwordValid ? null : 'Enter your current password.';
		if (!fieldsValid || !passwordValid) {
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
					needsPassword ? passwordProof(password, code) : await passkeyProof()
				);
			}
		} catch (thrown) {
			error = failureOf(thrown).message;
		} finally {
			password = '';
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
		passwordError = null;
	}

	function cancel(event: Event) {
		event.preventDefault();
		dismiss();
	}

	function closed() {
		if (unmounted) return;
		if (busy) dialog.showModal();
		else onclose();
	}
</script>

<dialog bind:this={dialog} aria-labelledby={heading} oncancel={cancel} onclose={closed}>
	<form class="stack" novalidate onsubmit={(event) => void confirm(event)}>
		<h2 id={heading}>{title}</h2>
		<div class="effect stack">{@render effect()}</div>
		{@render children?.()}
		{#if needsPassword}
			<div class="field">
				<label for={passwordId}>Current password</label>
				<input
					id={passwordId}
					type="password"
					autocomplete="current-password"
					required
					aria-invalid={passwordError !== null ? 'true' : undefined}
					aria-describedby={passwordError !== null ? passwordErrorId : undefined}
					bind:value={password}
					oninput={() => (passwordError = null)}
				/>
				{#if passwordError !== null}
					<p id={passwordErrorId} class="field-error">{passwordError}</p>
				{/if}
			</div>
			<label class="field">
				<span>Authenticator or recovery code</span>
				<input type="text" autocomplete="one-time-code" bind:value={code} />
				<small>Leave it empty if you have no authenticator app set up.</small>
			</label>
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
			<button type="submit" class={danger ? 'danger' : 'primary'} disabled={busy}>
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
