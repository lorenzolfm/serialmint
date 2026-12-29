<script lang="ts" generics="T">
	import type { Snippet } from 'svelte';
	import type { Loaded } from '#lib/state/loaded.svelte.ts';

	interface Props {
		of: Loaded<T>;
		what: string;
		empty?: (data: T) => boolean;
		nothing?: string;
		retry?: () => Promise<void>;
		children: Snippet<[T]>;
	}

	let { of, what, empty, nothing, retry, children }: Props = $props();

	let subject = $derived.by(() => {
		const trimmed = what.trim();
		if (trimmed === '') throw new Error('Loadable requires a non-empty what.');
		return trimmed;
	});

	$effect.pre(() => {
		void subject;
	});
</script>

{#if of.error !== null}
	<div class="banner bad between" role="alert">
		<p>Could not load {subject}. {of.error}</p>
		<button type="button" class="compact" onclick={() => void (retry ?? of.refresh)()}>
			Try again<span class="hush">{` to load ${subject}`}</span>
		</button>
	</div>
{/if}

{#if of.data !== null}
	<div class={['held', { stale: of.loading }]} aria-busy={of.loading}>
		{#if empty?.(of.data)}
			<p class="nothing">{nothing}</p>
		{:else}
			{@render children(of.data)}
		{/if}
	</div>
{:else if of.loading}
	<div class="waiting" role="status">
		<span class="hush">Loading {subject}…</span>
		<span class="bar"></span>
		<span class="bar"></span>
		<span class="bar"></span>
	</div>
{/if}

<style>
	button {
		position: relative;
	}
	.held {
		min-width: 0;
	}
	.stale {
		opacity: 0.6;
	}
	.nothing {
		padding: 28px 0;
		color: var(--soft);
		text-align: center;
	}
	.waiting {
		display: grid;
		gap: 12px;
		padding: 8px 0;
	}
	.bar {
		height: 16px;
		border-radius: 6px;
		background: var(--raised);
		animation: breathe 1.4s ease-in-out infinite;
	}
	.bar:nth-child(3) {
		width: 82%;
	}
	.bar:nth-child(4) {
		width: 64%;
	}
	@keyframes breathe {
		50% {
			opacity: 0.45;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.bar {
			animation: none;
		}
	}
</style>
