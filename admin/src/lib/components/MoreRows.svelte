<script lang="ts" generics="Row, Cursor">
	import type { Paged } from '#lib/state/loaded.svelte.ts';

	let { of }: { of: Paged<Row, Cursor> } = $props();
</script>

{#if of.hasNext}
	{#if of.moreError !== null}
		<div class="banner bad between more-error" role="alert">
			<p>Could not load more rows. {of.moreError}</p>
			<button
				type="button"
				class="compact"
				disabled={of.first.loading || of.more}
				onclick={() => void of.next()}
			>
				Try again
			</button>
		</div>
	{:else}
		<p class="more">
			<button type="button" disabled={of.first.loading || of.more} onclick={() => void of.next()}>
				{of.more ? 'Loading more…' : 'Load more'}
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
