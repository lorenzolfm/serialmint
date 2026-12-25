<script lang="ts">
	import { onMount } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import { api } from '#lib/api/client.ts';
	import { createPasskey } from '#lib/api/webauthn.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { dateTime } from '#lib/format.ts';
	import type { Passkey } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { Loaded } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	const passkeys = new Loaded(
		async (signal) => (await api().listPasskeys({}, { signal })).passkeys
	);

	let adding = $state(false);
	let removing = $state.raw<Passkey | null>(null);
	let name = $state('');
	let nameError = $state<string | null>(null);
	const id = $props.id();
	const nameId = `${id}-name`;
	const nameErrorId = `${id}-name-error`;
	let first = $derived((passkeys.data?.length ?? 0) === 0);

	onMount(() => {
		void passkeys.refresh();
		return passkeys.stop;
	});

	function askAdd() {
		name = '';
		nameError = null;
		adding = true;
	}

	function validateAdd(): boolean {
		if (name.trim() === '') {
			nameError = 'Enter a name for this passkey.';
			return false;
		}
		nameError = null;
		return true;
	}

	async function add(proof: Proof) {
		const made = await createPasskey(await api().beginAddPasskey({}));
		await api().finishAddPasskey({ name: name.trim(), ...made, proof });
		adding = false;
		notice.show(`Passkey ${name.trim()} is added.`);
		await passkeys.refresh();
	}

	async function remove(proof: Proof) {
		if (removing === null) return;
		const gone = removing;
		await api().removePasskey({ credentialId: gone.credentialId, proof });
		removing = null;
		notice.show(`Passkey ${gone.name} is removed.`);
		await passkeys.refresh();
	}
</script>

<section class="card stack">
	<div class="between">
		<div>
			<h2>Passkeys</h2>
			<p class="soft small">
				You need one to move money, rotate keysets, change controls or grant permissions.
			</p>
		</div>
		{#if passkeys.data !== null}
			<button type="button" onclick={askAdd}>Add a passkey</button>
		{/if}
	</div>
	<Loadable
		of={passkeys}
		what="your passkeys"
		empty={(all) => all.length === 0}
		nothing="You have no passkey yet."
	>
		{#snippet children(all)}
			<ul>
				{#each all as passkey (passkey.name)}
					<li class="between">
						<div>
							<strong>{passkey.name}</strong>
							<p class="small soft">Added {dateTime(passkey.addedAt)}</p>
						</div>
						<button
							type="button"
							class="compact"
							aria-label="Remove passkey {passkey.name}"
							onclick={() => (removing = passkey)}
						>
							Remove
						</button>
					</li>
				{/each}
			</ul>
		{/snippet}
	</Loadable>
</section>

{#if adding}
	<ConfirmDialog
		title="Add a passkey?"
		confirmLabel="Add"
		stepUp={first ? 'password' : 'passkey-or-password'}
		validate={validateAdd}
		onconfirm={add}
		onclose={() => (adding = false)}
	>
		{#snippet effect()}
			<p>Whoever holds this passkey can sign in as you and approve actions that move money.</p>
		{/snippet}
		<div class="field">
			<label for={nameId}>Name</label>
			<input
				id={nameId}
				type="text"
				maxlength="64"
				autocomplete="off"
				required
				aria-invalid={nameError !== null ? 'true' : undefined}
				aria-describedby={nameError !== null ? nameErrorId : undefined}
				bind:value={name}
				oninput={() => (nameError = null)}
			/>
			{#if nameError !== null}
				<p id={nameErrorId} class="field-error">{nameError}</p>
			{/if}
			<small>For example, the device it lives on.</small>
		</div>
	</ConfirmDialog>
{/if}

{#if removing !== null}
	<ConfirmDialog
		title="Remove passkey {removing.name}?"
		confirmLabel="Remove"
		danger
		stepUp="passkey-or-password"
		onconfirm={remove}
		onclose={() => (removing = null)}
	>
		{#snippet effect()}
			<p>This passkey can no longer sign you in or approve anything.</p>
			{#if passkeys.data?.length === 1}
				<p class="banner warn">
					It is your last one. Until you add another, you can't do anything that needs a passkey.
				</p>
			{/if}
		{/snippet}
	</ConfirmDialog>
{/if}

<style>
	li {
		padding: 12px 0;
		border-top: 1px solid var(--line);
	}
</style>
