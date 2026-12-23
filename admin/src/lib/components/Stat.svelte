<script lang="ts">
	interface Props {
		label: string;
		value: string;
		note?: string;
		tone?: 'plain' | 'bad';
	}

	let { label, value, note, tone = 'plain' }: Props = $props();
</script>

<div class="stat">
	<dt>{label}</dt>
	<dd class={{ bad: tone === 'bad' }}>
		{#if tone === 'bad'}<span aria-hidden="true">!</span>{/if}
		{value}
	</dd>
	{#if note}<dd class="note">{note}</dd>{/if}
</div>

<style>
	.stat {
		padding: 16px 18px;
		border: 1px solid var(--line);
		border-radius: var(--radius);
		background: var(--surface);
	}
	dt {
		color: var(--soft);
		font-size: 13px;
	}
	dd {
		margin-top: 4px;
		font-size: 24px;
		font-weight: 600;
		line-height: 1.2;
	}
	.bad {
		color: var(--bad);
	}
	.note {
		color: var(--soft);
		font-size: 13px;
		font-weight: 400;
		line-height: 1.4;
	}
</style>
