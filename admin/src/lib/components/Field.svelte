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
		errorDescribedBy?: string | undefined;
		children: Snippet<[Control]>;
	}

	function assert(condition: boolean, message: string): asserts condition {
		if (!condition) throw new Error(message);
	}

	function parseIdTokens(raw: string): readonly string[] {
		const trimmed = raw.trim();
		assert(trimmed.length > 0, 'errorDescribedBy must name at least one element id');
		const tokens = trimmed.split(/\s+/);
		for (const token of tokens) {
			assert(token.length > 0, 'aria-describedby token must be non-empty');
		}
		return tokens;
	}

	let { label, error = null, hint, errorDescribedBy, children }: Props = $props();

	const id = $props.id();
	const errorId = `${id}-error`;
	const hintId = `${id}-hint`;
	const externalErrorIds = $derived(
		errorDescribedBy === undefined ? [] : parseIdTokens(errorDescribedBy)
	);
	const notes = $derived(
		Array.from(
			new Set([
				...(error === null ? [] : [errorId]),
				...externalErrorIds,
				...(hint === undefined ? [] : [hintId])
			])
		)
	);
	const invalid = $derived(error !== null || externalErrorIds.length > 0);
</script>

<div class="field">
	<label for={id}>{label}</label>
	{@render children({
		id,
		'aria-invalid': invalid ? 'true' : undefined,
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
