<script lang="ts">
	import { timestampFromMs } from '@bufbuild/protobuf/wkt';
	import { onMount } from 'svelte';
	import ActivityPanel from '#lib/components/ActivityPanel.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import SolvencyPanel from '#lib/components/SolvencyPanel.svelte';
	import { api } from '#lib/api/client.ts';
	import { dateTime } from '#lib/format.ts';
	import { Loaded } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const solvency = new Loaded((signal) => api().getSolvency({}, { signal }));
	const activity = new Loaded((signal) => api().getActivity({}, { signal }));

	let seesSolvency = $derived(session.can('GetSolvency'));
	let seesActivity = $derived(session.can('GetActivity'));
	let refreshing = $derived(
		(seesSolvency && solvency.loading) || (seesActivity && activity.loading)
	);
	let oldest = $derived.by(() => {
		const shown = [
			seesSolvency ? solvency.snapshot : null,
			seesActivity ? activity.snapshot : null
		].filter((one) => one !== null);
		if (shown.length === 0) return null;
		return timestampFromMs(Math.min(...shown.map((one) => one.loadedAtMilliseconds)));
	});

	function refresh() {
		if (seesSolvency) void solvency.refresh();
		if (seesActivity) void activity.refresh();
	}

	onMount(() => {
		refresh();
		return () => {
			solvency.stop();
			activity.stop();
		};
	});
</script>

<PageHead title="Dashboard" about="What the mint owes, what it holds, and how it is being used.">
	{#if seesSolvency || seesActivity}
		{#if oldest !== null}
			<span class="soft small when">Updated {dateTime(oldest)}</span>
		{/if}
		<button type="button" disabled={refreshing} onclick={refresh}>
			{refreshing ? 'Refreshing…' : 'Refresh'}
		</button>
	{/if}
</PageHead>

{#if !seesSolvency && !seesActivity}
	<p class="banner">
		Your account can't see any figures yet. Another admin can grant you <code>GetSolvency</code> and
		<code>GetActivity</code>.
	</p>
{/if}
{#if seesSolvency}
	<Loadable of={solvency} what="solvency">
		{#snippet children(report)}<SolvencyPanel {report} />{/snippet}
	</Loadable>
{/if}
{#if seesActivity}
	<Loadable of={activity} what="activity">
		{#snippet children(data)}<ActivityPanel activity={data} />{/snippet}
	</Loadable>
{/if}
