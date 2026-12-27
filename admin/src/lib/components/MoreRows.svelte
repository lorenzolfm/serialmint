<script lang="ts" generics="Row, Cursor">
	import { onDestroy, untrack } from 'svelte';
	import { plural } from '#lib/format.ts';
	import type { MoreState, Paged } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	const LABELS: Readonly<Record<MoreState['kind'], string>> = {
		idle: 'Load more',
		loading: 'Loading more…',
		failed: 'Try again'
	};

	interface Props {
		of: Paged<Row, Cursor>;
		focusTarget?: HTMLElement | (() => HTMLElement | null);
	}

	let { of, focusTarget }: Props = $props();

	let container = $state.raw<HTMLDivElement | null>(null);
	let mounted = true;

	let loading = $derived(of.more.kind === 'loading');

	onDestroy(() => {
		mounted = false;
	});

	function resolveFocusTarget(): HTMLElement | null {
		const preferred = typeof focusTarget === 'function' ? focusTarget() : focusTarget;
		if (preferred !== undefined && preferred !== null && preferred.isConnected) {
			return preferred;
		}
		const main = document.getElementById('main');
		return main !== null && main.isConnected ? main : null;
	}

	function loadedAnnouncement(added: number, endOfList: boolean): string {
		if (!Number.isSafeInteger(added) || added < 0) {
			throw new RangeError('added must be a non-negative safe integer');
		}
		if (endOfList) {
			return added > 0
				? `Loaded ${plural(added, 'more row')}. End of list.`
				: 'No more rows to load. End of list.';
		}
		return added > 0 ? `Loaded ${plural(added, 'more row')}.` : 'No additional rows loaded.';
	}

	$effect.pre(() => {
		if (of.hasNext) return;
		const region = untrack(() => container);
		if (region !== null && region.contains(document.activeElement)) {
			const target = resolveFocusTarget();
			if (target !== null) target.focus();
		}
	});

	async function loadMore() {
		if (!of.canLoadMore) return;
		const outcome = await of.next();
		if (!mounted || outcome.kind !== 'loaded') return;
		notice.announce({
			tone: 'good',
			text: loadedAnnouncement(outcome.added, outcome.endOfList)
		});
	}
</script>

{#if of.hasNext}
	<div bind:this={container}>
		{#if of.more.kind === 'failed'}
			<p class="banner bad more-error" role="alert">
				Could not load more rows. {of.more.message}
			</p>
		{/if}
		<p class="more">
			<button
				type="button"
				aria-disabled={!of.canLoadMore ? 'true' : undefined}
				aria-busy={loading}
				onclick={() => void loadMore()}
			>
				{LABELS[of.more.kind]}
			</button>
		</p>
	</div>
{/if}

<style>
	.more {
		margin-top: 16px;
		text-align: center;
	}
	.more-error {
		margin-top: 16px;
	}
</style>
