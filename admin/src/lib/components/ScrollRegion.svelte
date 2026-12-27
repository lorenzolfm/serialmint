<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		label: string;
		children: Snippet;
	}

	let { label, children }: Props = $props();

	const focusable = { tabindex: 0 } as const;

	let name = $derived.by(() => {
		const trimmed = label.trim();
		if (trimmed === '') throw new Error('ScrollRegion requires a non-empty label.');
		return trimmed;
	});
</script>

<div class="scroll" role="region" aria-label={name} {...focusable}>
	{@render children()}
</div>
