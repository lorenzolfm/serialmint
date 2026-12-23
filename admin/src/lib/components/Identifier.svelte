<script lang="ts">
	import { short } from '#lib/format.ts';

	interface Props {
		value: string;
		label: string;
		whole?: boolean;
	}

	let { value, label, whole = false }: Props = $props();
	let copied = $state(false);

	async function copy() {
		await navigator.clipboard.writeText(value);
		copied = true;
	}
</script>

<span class="identifier">
	<span class={['serial', { whole }]} title={value}>{whole ? value : short(value)}</span>
	<button
		type="button"
		class="quiet"
		aria-label="Copy {label}"
		onclick={() => void copy()}
		onblur={() => (copied = false)}
	>
		{copied ? 'Copied' : 'Copy'}
	</button>
</span>

<style>
	.identifier {
		display: inline-flex;
		align-items: center;
		gap: 4px;
	}
	.serial {
		white-space: nowrap;
	}
	.whole {
		white-space: normal;
		overflow-wrap: anywhere;
	}
	button {
		min-height: 24px;
		padding: 0 6px;
		font-size: 12px;
	}
</style>
