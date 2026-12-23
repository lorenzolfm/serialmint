<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { Method } from '#lib/api/client.ts';
	import { session } from '#lib/state/session.svelte.ts';

	interface Props {
		needs: Method;
		children: Snippet;
	}

	let { needs, children }: Props = $props();
</script>

{#if session.can(needs)}
	{@render children()}
{:else}
	<p class="banner">
		You need the <code>{needs}</code> permission to see this. Another admin can grant it.
	</p>
{/if}
