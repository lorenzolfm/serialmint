<script lang="ts" generics="Row, Cursor">
	import { onDestroy } from 'svelte';
	import { plural } from '#lib/format.ts';
	import type { Paged } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	interface Props {
		of: Paged<Row, Cursor>;
		focusTarget?: HTMLElement | (() => HTMLElement | null);
	}

	let { of, focusTarget }: Props = $props();

	let container = $state<HTMLDivElement | null>(null);
	let mounted = true;
	let previousHasNext = false;
	let refreshedDuringLoad = false;

	let loading = $derived(of.more.kind === 'loading');
	let failed = $derived(of.more.kind === 'failed');

	onDestroy(() => {
		mounted = false;
	});

	function resolveFocusTarget(): HTMLElement | null {
		if (typeof focusTarget === 'function') return focusTarget();
		if (focusTarget !== undefined) return focusTarget;
		return document.getElementById('main');
	}

	$effect.pre(() => {
		const hasNext = of.hasNext;
		if (previousHasNext && !hasNext && container?.contains(document.activeElement)) {
			const target = resolveFocusTarget();
			if (target !== null && target.isConnected) target.focus();
		}
		previousHasNext = hasNext;
	});

	$effect(() => {
		if (of.first.loading) refreshedDuringLoad = true;
	});

	function announceLoaded(added: number, endOfList: boolean) {
		if (endOfList) {
			const text =
				added > 0
					? `Loaded ${plural(added, 'more row')}. End of list.`
					: 'No more rows to load. End of list.';
			notice.announce({ tone: 'good', text });
			return;
		}
		const text = added > 0 ? `Loaded ${plural(added, 'more row')}.` : 'No additional rows loaded.';
		notice.announce({ tone: 'good', text });
	}

	async function loadMore() {
		if (!of.canLoadMore) return;
		const beforeSnapshot = of.first.snapshot;
		const beforeCount = of.rows?.length ?? 0;
		refreshedDuringLoad = false;
		await of.next();
		if (
			!mounted ||
			refreshedDuringLoad ||
			of.more.kind !== 'idle' ||
			of.first.loading ||
			of.first.error !== null ||
			of.first.snapshot === null ||
			of.first.snapshot === beforeSnapshot
		) {
			return;
		}
		const added = Math.max(0, (of.rows?.length ?? 0) - beforeCount);
		announceLoaded(added, !of.hasNext);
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
				{#if failed}
					Try again
				{:else if loading}
					Loading more…
				{:else}
					Load more
				{/if}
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
