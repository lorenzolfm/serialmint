<script lang="ts" generics="Row, Cursor">
	import type { Paged } from '#lib/state/loaded.svelte.ts';

	let { of }: { of: Paged<Row, Cursor> } = $props();
</script>

{#if of.hasNext}
	{#if of.more.kind === 'failed'}
		<div class="banner bad between more-error" role="alert">
			<p>Could not load more rows. {of.more.message}</p>
			<button
				type="button"
				class="compact"
				disabled={!of.canLoadMore}
				onclick={() => void of.next()}
			>
				Try again
			</button>
		</div>
	{:else}
		<p class="more">
			<button type="button" disabled={!of.canLoadMore} onclick={() => void of.next()}>
				{of.more.kind === 'loading' ? 'Loading more…' : 'Load more'}
			</button>
		</p>
	{/if}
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
