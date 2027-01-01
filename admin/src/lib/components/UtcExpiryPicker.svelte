<script lang="ts">
	import { onMount } from 'svelte';
	import Field from '#lib/components/Field.svelte';
	import {
		assertExpiryPresets,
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
		defaultPreset?: string;
		nowMs?: number;
		presets: readonly ExpiryPreset[];
		options: ExpiryOptions;
		maxHint?: string;
		error?: string | null;
		oninput?: () => void;
		onpreset?: (value: string) => void;
	}

	type PresetSelection =
		| { readonly kind: 'initial' }
		| { readonly kind: 'picked'; readonly label: string; readonly value: string }
		| { readonly kind: 'manual' };

	function assert(condition: boolean, message: string): asserts condition {
		if (!condition) throw new RangeError(message);
	}

	let {
		label = 'Ends at (UTC)',
		value = $bindable(''),
		defaultPreset,
		nowMs = $bindable(Date.now()),
		presets,
		options,
		maxHint,
		error = null,
		oninput,
		onpreset
	}: Props = $props();

	const rangeErrorId = $props.id();
	let selection = $state<PresetSelection>({ kind: 'initial' });

	let validPresets = $derived.by(() => {
		assert(label.trim() !== '', 'label must not be blank');
		if (maxHint !== undefined) assert(maxHint.trim() !== '', 'maxHint must not be blank');
		assert(Number.isFinite(nowMs), 'nowMs must be finite');
		assertExpiryPresets(presets, options.lifetimeMsMax, defaultPreset);
		return presets;
	});
	let check = $derived(checkExpiry(value, nowMs, options));
	let rangeError = $derived(check.kind === 'invalid' ? check.message : null);
	let activePreset = $derived.by(() => {
		if (check.kind !== 'valid') return null;
		if (selection.kind === 'manual') return null;
		if (selection.kind === 'picked') {
			return selection.value === value ? selection.label : null;
		}
		return defaultPreset ?? null;
	});
	let clockHint = $derived(
		maxHint === undefined
			? `Times are in UTC · Now: ${utcClock(nowMs)}`
			: `Times are in UTC · Now: ${utcClock(nowMs)} · ${maxHint}`
	);

	onMount(() => {
		assert(CLOCK_TICK_MS > 0, 'CLOCK_TICK_MS must be positive');
		const timer = setInterval(() => {
			const now = Date.now();
			assert(Number.isFinite(now), 'nowMs must be finite');
			nowMs = now;
		}, CLOCK_TICK_MS);
		return () => clearInterval(timer);
	});

	function pickPreset(preset: ExpiryPreset) {
		const now = Date.now();
		assert(Number.isFinite(now), 'nowMs must be finite');
		const nextValue = presetExpiryLocal(preset, now, options);
		nowMs = now;
		value = nextValue;
		selection = { kind: 'picked', label: preset.label, value: nextValue };
		oninput?.();
		onpreset?.(nextValue);
	}

	function handleInput() {
		selection = { kind: 'manual' };
		oninput?.();
	}
</script>

<Field
	{label}
	error={rangeError === null ? error : null}
	errorDescribedBy={rangeError === null ? undefined : rangeErrorId}
	hint={clockHint}
>
	{#snippet children(control)}
		<div class="presets row" role="group" aria-label="Expiry presets">
			{#each validPresets as preset (preset.label)}
				<button
					type="button"
					class="compact"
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
</style>
