<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Control {
		id: string;
		'aria-invalid': 'true' | undefined;
		'aria-describedby': string | undefined;
	}

	interface Props {
		label: string;
		error?: string | null;
		hint?: string | undefined;
		invalid?: boolean;
		describedBy?: string | undefined;
		children: Snippet<[Control]>;
	}

	let { label, error = null, hint, invalid = false, describedBy, children }: Props = $props();

	const id = $props.id();
	const errorId = `${id}-error`;
	const hintId = `${id}-hint`;
	let externalIds = $derived(
		describedBy === undefined ? [] : describedBy.split(/\s+/).filter((token) => token.length > 0)
	);
	let notes = $derived([
		...(error === null ? [] : [errorId]),
		...externalIds,
		...(hint === undefined ? [] : [hintId])
	]);
</script>

<div class="field">
	<label for={id}>{label}</label>
	{@render children({
		id,
		'aria-invalid': error !== null || invalid ? 'true' : undefined,
		'aria-describedby': notes.length === 0 ? undefined : notes.join(' ')
	})}
	{#if error !== null}<p id={errorId} class="field-error">{error}</p>{/if}
	{#if hint !== undefined}<small id={hintId}>{hint}</small>{/if}
</div>

<style>
	.field {
		min-width: 0;
	}
</style>
