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
		children: Snippet<[Control]>;
	}

	let { label, error = null, hint, children }: Props = $props();

	const id = $props.id();
	const errorId = `${id}-error`;
	const hintId = `${id}-hint`;
	let notes = $derived([
		...(error === null ? [] : [errorId]),
		...(hint === undefined ? [] : [hintId])
	]);
</script>

<div class="field">
	<label for={id}>{label}</label>
	{@render children({
		id,
		'aria-invalid': error === null ? undefined : 'true',
		'aria-describedby': notes.length === 0 ? undefined : notes.join(' ')
	})}
	{#if error !== null}<p id={errorId} class="field-error">{error}</p>{/if}
	{#if hint !== undefined}<small id={hintId}>{hint}</small>{/if}
</div>
