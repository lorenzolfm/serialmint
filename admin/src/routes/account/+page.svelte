<script lang="ts">
	import Identifier from '#lib/components/Identifier.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import PasskeysPanel from '#lib/components/PasskeysPanel.svelte';
	import PasswordForm from '#lib/components/PasswordForm.svelte';
	import TotpPanel from '#lib/components/TotpPanel.svelte';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	async function changed() {
		await session.identify();
		notice.show('Your password is changed.');
	}
</script>

<PageHead title="Account" about="How you sign in, and how you approve what matters.">
	<Identifier value={session.who?.publicId ?? ''} label="your admin ID" />
</PageHead>

<div class="columns">
	<div class="stack">
		<PasskeysPanel />
		<TotpPanel />
	</div>
	<section class="card stack">
		<h2>Password</h2>
		<PasswordForm onchanged={changed} />
	</section>
</div>

<style>
	.columns {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 380px), 1fr));
		gap: 16px;
		align-items: start;
	}
</style>
