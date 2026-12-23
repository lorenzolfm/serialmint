<script lang="ts">
	import { resolve } from '$app/paths';
	import PageHead from '#lib/components/PageHead.svelte';
</script>

<PageHead title="Not found" about="There is no page at this address." />
<p><a href={resolve('/')}>Go to the dashboard</a></p>
