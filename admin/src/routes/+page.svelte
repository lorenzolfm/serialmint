<script lang="ts">
	import { timestampFromDate } from '@bufbuild/protobuf/wkt';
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
	let refreshedAt = $derived.by(() => {
		const times = [
			seesSolvency ? solvency.loadedAt : null,
			seesActivity ? activity.loadedAt : null
		].filter((one): one is Date => one !== null);
		if (times.length === 0) return null;
		return new Date(Math.max(...times.map((one) => one.getTime())));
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
		{#if refreshedAt !== null}
			<span class="soft small when">Updated {dateTime(timestampFromDate(refreshedAt))}</span>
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
