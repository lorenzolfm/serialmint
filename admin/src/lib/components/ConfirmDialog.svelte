<script lang="ts">
	import { onMount } from 'svelte';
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
		ready?: boolean;
		effect: Snippet;
		children?: Snippet;
		onclose: () => void;
	};

	let {
		title,
		confirmLabel,
		danger = false,
		ready = true,
		effect,
		children,
		onclose,
		...approval
	}: Props = $props();

	let dialog: HTMLDialogElement;
	let unmounted = false;
	let busy = $state(false);
	let error = $state<string | null>(null);
	let withPassword = $state(false);
	let password = $state('');
	let code = $state('');

	const heading = $props.id();
	let stepUp = $derived(approval.stepUp ?? 'none');
	let needsPassword = $derived(
		stepUp === 'password' || (stepUp === 'passkey-or-password' && withPassword)
	);
	let label = $derived(
		stepUp === 'none' || needsPassword ? confirmLabel : `${confirmLabel} with passkey`
	);

	function disabled(element: HTMLElement): boolean {
		return element.matches(':disabled') || element.getAttribute('aria-disabled') === 'true';
	}

	function restoreFocus(opener: HTMLElement | null) {
		if (opener !== null && opener.isConnected && !disabled(opener)) {
			opener.focus();
			return;
		}
		document.getElementById('main')?.focus();
	}

	onMount(() => {
		const active = document.activeElement;
		const opener =
			active instanceof HTMLElement &&
			active !== document.body &&
			active !== document.documentElement &&
			!dialog.contains(active)
				? active
				: null;
		dialog.showModal();
		return () => {
			unmounted = true;
			if (dialog.open) dialog.close();
			restoreFocus(opener);
		};
	});

	async function confirm(event: SubmitEvent) {
		event.preventDefault();
		if (busy || !ready) return;
		busy = true;
		error = null;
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
	}

	function dismiss() {
		if (!busy && dialog.open) dialog.close();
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
	<form class="stack" onsubmit={(event) => void confirm(event)}>
		<h2 id={heading}>{title}</h2>
		<div class="effect stack">{@render effect()}</div>
		{@render children?.()}
		{#if needsPassword}
			<label class="field">
				<span>Current password</span>
				<input type="password" autocomplete="current-password" required bind:value={password} />
			</label>
			<label class="field">
				<span>Authenticator or recovery code</span>
				<input type="text" autocomplete="one-time-code" bind:value={code} />
				<small>Leave it empty if you have no authenticator app set up.</small>
			</label>
		{:else if stepUp !== 'none'}
			<p class="small soft">Your browser will ask for your passkey to approve this.</p>
		{/if}
		{#if stepUp === 'passkey-or-password'}
			<button type="button" class="quiet compact" onclick={() => (withPassword = !withPassword)}>
				{withPassword ? 'Use a passkey instead' : 'Use your password instead'}
			</button>
		{/if}
		{#if error !== null}
			<p class="banner bad" role="alert">{error}</p>
		{/if}
		<div class="row actions">
			<button type="button" disabled={busy} onclick={dismiss}>Cancel</button>
			<button type="submit" class={danger ? 'danger' : 'primary'} disabled={busy || !ready}>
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
