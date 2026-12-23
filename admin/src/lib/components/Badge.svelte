<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		tone?: 'good' | 'warn' | 'bad' | 'plain';
		children: Snippet;
	}

	let { tone = 'plain', children }: Props = $props();

	const signs = { good: '✓', warn: '!', bad: '✕', plain: '' } as const;
</script>

<span class="badge {tone}">
	{#if signs[tone]}<span aria-hidden="true">{signs[tone]}</span>{/if}
	{@render children()}
</span>

<style>
	.badge {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		padding: 2px 9px;
		border-radius: 999px;
		background: var(--raised);
		color: var(--soft);
		font-size: 13px;
		font-weight: 600;
		white-space: nowrap;
	}
	.good {
		background: var(--good-wash);
		color: var(--good);
	}
	.warn {
		background: var(--warn-wash);
		color: var(--warn);
	}
	.bad {
		background: var(--bad-wash);
		color: var(--bad);
	}
</style>
