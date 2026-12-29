<script lang="ts">
	import Field from '#lib/components/Field.svelte';

	interface Props {
		from: string;
		to: string;
		inverted: boolean;
		rangeAlert: boolean;
		oninput?: () => void;
	}

	let { from = $bindable(), to = $bindable(), inverted, rangeAlert, oninput }: Props = $props();

	const alertId = $props.id();
	let showAlert = $derived(rangeAlert && inverted);
	let alertRef = $derived(showAlert ? alertId : undefined);
</script>

<Field label="From (UTC)" invalid={showAlert} describedBy={alertRef}>
	{#snippet children(control)}
		<input {...control} type="datetime-local" max={to || undefined} bind:value={from} {oninput} />
	{/snippet}
</Field>
<Field label="To (UTC)" invalid={showAlert} describedBy={alertRef}>
	{#snippet children(control)}
		<input {...control} type="datetime-local" min={from || undefined} bind:value={to} {oninput} />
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
