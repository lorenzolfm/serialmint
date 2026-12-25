<script lang="ts">
	import { short } from '#lib/format.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	interface Props {
		value: string;
		label: string;
		whole?: boolean;
	}

	let { value, label, whole = false }: Props = $props();
	let copied = $state(false);

	async function copy() {
		try {
			await navigator.clipboard.writeText(value);
			copied = true;
			notice.announce(`Copied ${label}`);
		} catch {
			copied = false;
			notice.announce(`Could not copy ${label}.`);
		}
	}
</script>

<span class="identifier">
	<span class={['serial', { whole }]} title={value}>{whole ? value : short(value)}</span>
	<button type="button" class="quiet" onclick={() => void copy()} onblur={() => (copied = false)}>
		{copied ? 'Copied' : 'Copy'}<span class="hush">{` ${label}`}</span>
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
