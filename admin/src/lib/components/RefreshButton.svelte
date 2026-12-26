<script lang="ts">
	import { timestampFromMs } from '@bufbuild/protobuf/wkt';
	import { dateTime } from '#lib/format.ts';

	interface Props {
		loading: boolean;
		loadedAtMilliseconds: number | null;
		onrefresh: () => void | Promise<void>;
	}

	let { loading, loadedAtMilliseconds, onrefresh }: Props = $props();
</script>

{#if loadedAtMilliseconds !== null}
	<span class="soft small when">Updated {dateTime(timestampFromMs(loadedAtMilliseconds))}</span>
{/if}
<button type="button" disabled={loading} onclick={() => void onrefresh()}>
	{loading ? 'Refreshing…' : 'Refresh'}
</button>
