<script lang="ts">
	import { timestampFromMs } from '@bufbuild/protobuf/wkt';
	import { dateTime } from '#lib/format.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	interface Props {
		loading: boolean;
		loadedAtMilliseconds: number | null;
		onrefresh: () => void | Promise<void>;
	}

	let { loading, loadedAtMilliseconds, onrefresh }: Props = $props();

	let loadedAtBefore: number | null = null;
	let pendingFromClick = false;

	$effect(() => {
		const isLoading = loading;
		const loadedAt = loadedAtMilliseconds;

		if (!isLoading && pendingFromClick) {
			if (loadedAtBefore !== null && loadedAt !== null && loadedAt !== loadedAtBefore) {
				notice.announce({
					tone: 'good',
					text: `Updated ${dateTime(timestampFromMs(loadedAt))}.`
				});
			}
			pendingFromClick = false;
			loadedAtBefore = loadedAt;
		} else if (!isLoading) {
			loadedAtBefore = loadedAt;
		}
	});

	function refresh() {
		if (loading) return;
		loadedAtBefore = loadedAtMilliseconds;
		pendingFromClick = true;
		void onrefresh();
	}
</script>

{#if loadedAtMilliseconds !== null}
	<span class="soft small when">Updated {dateTime(timestampFromMs(loadedAtMilliseconds))}</span>
{/if}
<button
	type="button"
	aria-disabled={loading ? 'true' : undefined}
	aria-busy={loading}
	onclick={refresh}
>
	{loading ? 'Refreshing…' : 'Refresh'}
</button>
