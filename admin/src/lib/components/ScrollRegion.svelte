<script lang="ts">
	import type { Snippet } from 'svelte';

	type NameProps = { label: string; labelledBy?: never } | { label?: never; labelledBy: string };

	type Tag = 'div' | 'pre' | 'code';

	type Props = NameProps & {
		as?: Tag;
		class?: string;
		children: Snippet;
	};

	type Naming =
		| { readonly ariaLabel: string; readonly ariaLabelledBy: undefined }
		| { readonly ariaLabel: undefined; readonly ariaLabelledBy: string };

	let { label, labelledBy, as = 'div', class: className, children }: Props = $props();

	const focusable = { tabindex: 0 } as const;

	let tag = $derived.by((): Tag => {
		if (as === 'div' || as === 'pre' || as === 'code') return as;
		throw new Error('ScrollRegion requires as to be "div", "pre", or "code".');
	});

	let classes = $derived.by(() => {
		if (className === undefined) return 'scroll';
		if (typeof className !== 'string') {
			throw new Error('ScrollRegion requires class to be a string.');
		}
		const trimmed = className.trim();
		if (trimmed === '') return 'scroll';
		return Array.from(new Set(['scroll', ...trimmed.split(/\s+/)])).join(' ');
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
		class={classes}
		role="region"
		aria-label={naming.ariaLabel}
		aria-labelledby={naming.ariaLabelledBy}
		{...focusable}>{@render children()}</pre>
{:else if tag === 'code'}
	<code
		class={classes}
		role="region"
		aria-label={naming.ariaLabel}
		aria-labelledby={naming.ariaLabelledBy}
		{...focusable}
	>
		{@render children()}
	</code>
{:else}
	<div
		class={classes}
		role="region"
		aria-label={naming.ariaLabel}
		aria-labelledby={naming.ariaLabelledBy}
		{...focusable}
	>
		{@render children()}
	</div>
{/if}
