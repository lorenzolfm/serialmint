<script lang="ts">
	import { onMount } from 'svelte';
	import Field from '#lib/components/Field.svelte';
	import {
		checkExpiry,
		maxExpiryMinuteMs,
		nextWholeMinuteMs,
		presetExpiryLocal
	} from '#lib/expiry.ts';
	import type { ExpiryOptions, ExpiryPreset } from '#lib/expiry.ts';
	import { CLOCK_TICK_MS, utcClock, utcLocal } from '#lib/format.ts';

	interface Props {
		label?: string;
		value?: string;
		activePreset?: string | null;
		nowMs?: number;
		presets: readonly ExpiryPreset[];
		options: ExpiryOptions;
		maxHint?: string;
		error?: string | null;
		oninput?: () => void;
	}

	function describedBy(existing: string | undefined, extra: string | null): string | undefined {
		const ids = [...(extra === null ? [] : [extra]), ...(existing === undefined ? [] : [existing])];
		return ids.length === 0 ? undefined : ids.join(' ');
	}

	let {
		label = 'Ends at (UTC)',
		value = $bindable(''),
		activePreset = $bindable<string | null>(null),
		nowMs = $bindable(Date.now()),
		presets,
		options,
		maxHint,
		error = null,
		oninput
	}: Props = $props();

	const rangeErrorId = $props.id();

	let check = $derived(checkExpiry(value, nowMs, options));
	let rangeError = $derived(check.kind === 'invalid' ? check.message : null);
	let clockHint = $derived(
		maxHint === undefined
			? `Times are in UTC · Now: ${utcClock(nowMs)}`
			: `Times are in UTC · Now: ${utcClock(nowMs)} · ${maxHint}`
	);

	onMount(() => {
		const timer = setInterval(() => {
			nowMs = Date.now();
		}, CLOCK_TICK_MS);
		return () => clearInterval(timer);
	});

	function pickPreset(preset: ExpiryPreset) {
		const now = Date.now();
		nowMs = now;
		value = presetExpiryLocal(preset.offsetMs, now, options.lifetimeMsMax);
		activePreset = preset.label;
		oninput?.();
	}

	function handleInput() {
		activePreset = null;
		oninput?.();
	}
</script>

<Field {label} error={rangeError === null ? error : null} hint={clockHint}>
	{#snippet children(control)}
		<div class="presets row" role="group" aria-label="Expiry presets">
			{#each presets as preset (preset.label)}
				<button
					type="button"
					class="compact preset"
					aria-pressed={activePreset === preset.label}
					onclick={() => pickPreset(preset)}
				>
					{preset.label}
				</button>
			{/each}
		</div>
		<input
			{...control}
			type="datetime-local"
			required
			min={utcLocal(nextWholeMinuteMs(nowMs))}
			max={utcLocal(maxExpiryMinuteMs(nowMs, options.lifetimeMsMax))}
			aria-invalid={error !== null || rangeError !== null ? 'true' : undefined}
			aria-describedby={describedBy(
				control['aria-describedby'],
				rangeError === null ? null : rangeErrorId
			)}
			bind:value
			oninput={handleInput}
		/>
	{/snippet}
</Field>
{#if rangeError !== null}
	<p id={rangeErrorId} class="banner bad small" role="alert">{rangeError}</p>
{/if}

<style>
	.presets {
		gap: 8px;
	}
	.preset[aria-pressed='true'] {
		border-color: var(--accent);
		background: var(--good-wash);
		color: var(--accent);
	}
</style>
