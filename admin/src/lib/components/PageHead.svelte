<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		title: string;
		about: string;
		children?: Snippet;
	}

	let { title, about, children }: Props = $props();
</script>

<svelte:head>
	<title>{title} · serialmint admin</title>
</svelte:head>

<header>
	<div>
		<h1>{title}</h1>
		<p class="soft">{about}</p>
	</div>
	{#if children}
		<div class="row">{@render children()}</div>
	{/if}
</header>

<style>
	header {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		justify-content: space-between;
		gap: 16px;
	}
	p {
		margin-top: 6px;
		max-width: 68ch;
	}
</style>
