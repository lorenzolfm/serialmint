<script lang="ts">
	import Field from '#lib/components/Field.svelte';
	import { isInvertedRange, parseUtcMinute } from '#lib/log-filters.ts';

	interface Props {
		from: string;
		to: string;
		rangeAlert?: boolean;
	}

	let { from = $bindable(), to = $bindable(), rangeAlert = $bindable(false) }: Props = $props();

	const id = $props.id();
	const alertId = `${id}-alert`;
	const fromMinute = $derived(parseUtcMinute(from));
	const toMinute = $derived(parseUtcMinute(to));
	const inverted = $derived(isInvertedRange(fromMinute, toMinute));
	const showAlert = $derived(rangeAlert && inverted);
	const alertRef = $derived(showAlert ? alertId : undefined);

	function clearAlert() {
		rangeAlert = false;
	}
</script>

<Field label="From (UTC)" errorDescribedBy={alertRef}>
	{#snippet children(control)}
		<input
			{...control}
			type="datetime-local"
			max={toMinute || undefined}
			bind:value={from}
			oninput={clearAlert}
		/>
	{/snippet}
</Field>
<Field label="To (UTC)" errorDescribedBy={alertRef}>
	{#snippet children(control)}
		<input
			{...control}
			type="datetime-local"
			min={fromMinute || undefined}
			bind:value={to}
			oninput={clearAlert}
		/>
	{/snippet}
</Field>
{#if showAlert}
	<p id={alertId} class="full banner bad small" role="alert">
		From (UTC) must be at or before To (UTC).
	</p>
{/if}

<style>
	.full {
		grid-column: 1 / -1;
	}
</style>
