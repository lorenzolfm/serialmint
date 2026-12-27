<script lang="ts">
	import type { Snippet } from 'svelte';

	type NameProps = { label: string; labelledBy?: never } | { label?: never; labelledBy: string };

	type Props = NameProps & {
		as?: 'div' | 'pre';
		children: Snippet;
	};

	type Naming =
		| { readonly ariaLabel: string; readonly ariaLabelledBy: undefined }
		| { readonly ariaLabel: undefined; readonly ariaLabelledBy: string };

	let { label, labelledBy, as = 'div', children }: Props = $props();

	const focusable = { tabindex: 0 } as const;

	let tag = $derived.by((): 'div' | 'pre' => {
		if (as === 'div' || as === 'pre') return as;
		throw new Error('ScrollRegion requires as to be "div" or "pre".');
	});

	let naming = $derived.by((): Naming => {
		if (label !== undefined && labelledBy !== undefined) {
			throw new Error('ScrollRegion accepts either label or labelledBy, not both.');
		}
		if (label !== undefined) {
			const trimmed = label.trim();
			if (trimmed === '') throw new Error('ScrollRegion requires a non-empty label.');
			return { ariaLabel: trimmed, ariaLabelledBy: undefined };
		}
		if (labelledBy !== undefined) {
			const trimmed = labelledBy.trim();
			if (trimmed === '') throw new Error('ScrollRegion requires a non-empty labelledBy.');
			return { ariaLabel: undefined, ariaLabelledBy: trimmed };
		}
		throw new Error('ScrollRegion requires a non-empty label or labelledBy.');
	});
</script>

{#if tag === 'pre'}
	<pre
		class="scroll"
		role="region"
		aria-label={naming.ariaLabel}
		aria-labelledby={naming.ariaLabelledBy}
		{...focusable}>{@render children()}</pre>
{:else}
	<div
		class="scroll"
		role="region"
		aria-label={naming.ariaLabel}
		aria-labelledby={naming.ariaLabelledBy}
		{...focusable}
	>
		{@render children()}
	</div>
{/if}
