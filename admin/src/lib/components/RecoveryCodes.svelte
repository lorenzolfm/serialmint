<script lang="ts">
	import { onMount } from 'svelte';
	import { beforeNavigate } from '$app/navigation';
	import { notice } from '#lib/state/notice.svelte.ts';

	const LEAVE_PROMPT = 'Leave without saving your recovery codes? They are never shown again.';

	interface Props {
		codes: readonly string[];
		onsaved: () => void;
	}

	let { codes, onsaved }: Props = $props();
	let copy = $state<'idle' | 'copied' | 'failed'>('idle');
	let copyAttempt = 0;
	let warning: HTMLDivElement | undefined;

	export function focus() {
		warning?.focus();
	}

	onMount(() => () => {
		copyAttempt += 1;
	});

	beforeNavigate((navigation) => {
		if (navigation.type === 'leave' || !window.confirm(LEAVE_PROMPT)) navigation.cancel();
	});

	async function copyAll() {
		const attempt = ++copyAttempt;
		copy = 'idle';
		try {
			await navigator.clipboard.writeText(codes.join('\n'));
			if (attempt !== copyAttempt) return;
			copy = 'copied';
			notice.announce({ tone: 'good', text: 'Recovery codes copied.' });
		} catch {
			if (attempt !== copyAttempt) return;
			copy = 'failed';
		}
	}

	function forgetCopied() {
		if (copy === 'copied') copy = 'idle';
	}

	function download() {
		const blob = new Blob([`${codes.join('\n')}\n`], { type: 'text/plain' });
		const url = URL.createObjectURL(blob);
		const link = document.createElement('a');
		link.href = url;
		link.download = 'serialmint-recovery-codes.txt';
		link.click();
		URL.revokeObjectURL(url);
	}
</script>

<div class="banner warn" tabindex="-1" bind:this={warning}>
	<p>
		<strong>Save these recovery codes now.</strong> They are never shown again. Each one signs you in
		once if you lose your authenticator app.
	</p>
</div>
<ul class="codes serial">
	{#each codes as code (code)}<li>{code}</li>{/each}
</ul>
<div class="row">
	<button type="button" onclick={() => void copyAll()} onblur={forgetCopied}>
		{copy === 'copied' ? 'Copied' : 'Copy all'}
	</button>
	<button type="button" onclick={download}>Download .txt</button>
	<button type="button" class="primary" onclick={onsaved}>I saved them</button>
</div>
{#if copy === 'failed'}
	<p class="banner bad" role="alert">
		Could not copy the recovery codes. Download them or copy them by hand.
	</p>
{/if}

<style>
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
