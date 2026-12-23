<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import type { Snippet } from 'svelte';
	import { afterNavigate } from '$app/navigation';
	import Frame from '#lib/components/Frame.svelte';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	let { children }: { children: Snippet } = $props();

	onMount(() => void session.restore());
	afterNavigate(() => notice.clear());
</script>

<Frame>{@render children()}</Frame>
