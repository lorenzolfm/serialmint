<script lang="ts">
	import { short } from '#lib/format.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	type Copy = 'idle' | 'copied' | 'failed';

	const WORDS: Readonly<Record<Copy, string>> = {
		idle: 'Copy',
		copied: 'Copied',
		failed: 'Could not copy'
	};

	interface Props {
		value: string;
		label: string;
		whole?: boolean;
	}

	let { value, label, whole = false }: Props = $props();
	let copy = $state<Copy>('idle');

	async function write() {
		try {
			await navigator.clipboard.writeText(value);
			copy = 'copied';
			notice.announce({ tone: 'good', text: `Copied ${label}` });
		} catch {
			copy = 'failed';
			notice.announce({ tone: 'bad', text: `Could not copy ${label}` });
		}
	}
</script>

<span class="identifier">
	<span class={['serial', { whole }]} title={value}>{whole ? value : short(value)}</span>
	<button type="button" class="quiet" onclick={() => void write()} onblur={() => (copy = 'idle')}>
		{WORDS[copy]}<span class="hush">{` ${label}`}</span>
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
		position: relative;
		min-height: 24px;
		padding: 3px 6px;
		font-size: 12px;
	}
</style>
