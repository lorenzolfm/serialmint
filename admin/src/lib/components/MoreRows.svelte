<script lang="ts" generics="Row, Cursor">
	import type { Paged } from '#lib/state/loaded.svelte.ts';

	let { of }: { of: Paged<Row, Cursor> } = $props();
</script>

{#if of.hasNext}
	<p class="more">
		<button type="button" disabled={of.first.loading} onclick={() => void of.next()}>
			{of.more ? 'Loading more…' : 'Load more'}
		</button>
	</p>
{/if}

<style>
	.more {
		margin-top: 16px;
		text-align: center;
	}
</style>
