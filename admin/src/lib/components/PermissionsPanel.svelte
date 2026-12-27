<script lang="ts">
	import { timestampDate } from '@bufbuild/protobuf/wkt';
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Field from '#lib/components/Field.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import { api, methodName, methodPath } from '#lib/api/client.ts';
	import type { Method } from '#lib/api/client.ts';
	import { UserError } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { dateTime, short, utcTimestamp } from '#lib/format.ts';
	import type { Permission } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { expiryOf, isLive, meaningOf, missing } from '#lib/permissions.ts';
	import { Loaded } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const PAGES_MAX = 100;
	const MINUTE_MS = 60_000;
	const HOUR_MS = 60 * MINUTE_MS;
	const EXPIRY_MAX_HOURS = 8760;
	const EXPIRY_MAX_MS = EXPIRY_MAX_HOURS * HOUR_MS;
	const EXPIRY_HINT = 'Must be in the future and at most 365 days (8,760 hours) from now, in UTC.';
	const PRESETS = [
		{ label: '+1h', offsetMs: HOUR_MS },
		{ label: '+24h', offsetMs: 24 * HOUR_MS },
		{ label: '+7d', offsetMs: 7 * 24 * HOUR_MS },
		{ label: '+30d', offsetMs: 30 * 24 * HOUR_MS }
	] as const;

	function utcLocal(epochMs: number): string {
		return new Date(epochMs).toISOString().slice(0, 16);
	}

	let { publicId }: { publicId: string } = $props();

	const permissions = new Loaded(async (signal) => {
		const all: Permission[] = [];
		let after: bigint | undefined;
		for (let page = 0; page < PAGES_MAX; page += 1) {
			const answer = await api().listPermissions({ publicId, after }, { signal });
			all.push(...answer.permissions);
			after = answer.nextAfter;
			if (after === undefined) return all;
		}
		throw new UserError('This admin has too many past permissions to list. Use the CLI instead.');
	});

	let asking = $state<'grant' | 'revoke' | null>(null);
	let method = $state<Method | ''>('');
	let ends = $state(false);
	let until = $state('');
	let windowAt = $state(Date.now());
	let methodError = $state<string | null>(null);
	let untilError = $state<string | null>(null);

	let live = $derived(permissions.data?.filter((one) => isLive(one)) ?? []);
	let past = $derived(permissions.data?.filter((one) => !isLive(one)) ?? []);
	let grantable = $derived(missing(permissions.data ?? []));
	let own = $derived(publicId === session.who?.publicId);
	let expiry = $derived(ends ? utcTimestamp(until) : null);
	let minUntil = $derived(utcLocal((Math.floor(windowAt / MINUTE_MS) + 1) * MINUTE_MS));
	let maxUntil = $derived(utcLocal(windowAt + EXPIRY_MAX_MS));

	onMount(() => {
		void permissions.refresh();
		return permissions.stop;
	});

	function askGrant() {
		method = '';
		ends = false;
		until = '';
		windowAt = Date.now();
		methodError = null;
		untilError = null;
		asking = 'grant';
	}

	function toggleEnds() {
		windowAt = Date.now();
		untilError = null;
	}

	function applyPreset(offsetMs: number) {
		const now = Date.now();
		windowAt = now;
		until = utcLocal(now + offsetMs);
		untilError = null;
	}

	function askRevoke(held: Permission) {
		method = methodName(held.method) as Method;
		asking = 'revoke';
	}

	function expiryProblem(): string | null {
		if (!ends) return null;
		if (expiry === null) return 'Enter when the permission ends in UTC.';
		const now = Date.now();
		const target = timestampDate(expiry).getTime();
		if (target <= now) return 'Choose a UTC time in the future.';
		if (target > now + EXPIRY_MAX_MS) {
			return 'Choose a UTC time within 365 days (8,760 hours) from now.';
		}
		return null;
	}

	function validate(): boolean {
		if (asking !== 'grant') return true;
		methodError = method === '' ? 'Pick a permission to grant.' : null;
		untilError = expiryProblem();
		return methodError === null && untilError === null;
	}

	async function confirm(proof: Proof) {
		if (method === '') throw new UserError('Pick a permission.');
		const path = methodPath(method);
		if (asking === 'revoke') {
			await api().revokePermission({ publicId, method: path, proof });
			notice.show(`${method} is revoked.`);
		} else {
			if (ends && expiry === null) throw new UserError('Pick when the permission ends.');
			await api().grantPermission({
				publicId,
				method: path,
				expiry:
					expiry === null ? { case: 'never', value: {} } : { case: 'expiresAt', value: expiry },
				proof
			});
			notice.show(`${method} is granted.`);
		}
		asking = null;
		await permissions.refresh();
	}

	function granter(held: Permission): string {
		if (held.granter.case === 'grantedBy') return `by ${short(held.granter.value.by)}`;
		return held.granter.case === 'atCreation' ? 'when the admin was made' : 'on the mint’s host';
	}
</script>

<section class="card stack" aria-labelledby="permissions">
	<div class="between">
		<h2 id="permissions">Permissions of <span class="serial">{short(publicId)}</span></h2>
		{#if !own && session.can('GrantPermission') && grantable.length > 0 && permissions.data !== null}
			<button type="button" class="primary" onclick={askGrant}>Grant a permission</button>
		{/if}
	</div>
	{#if own}
		<p class="banner">These are yours. Only another admin can change them.</p>
	{/if}
	<Loadable
		of={permissions}
		what="permissions"
		empty={(all) => all.length === 0}
		nothing="This admin has no permissions yet."
	>
		{#if live.length === 0}
			<p class="soft">This admin has no permissions now.</p>
		{:else}
			<div class="scroll">
				<table>
					<thead>
						<tr>
							<th scope="col">Permission</th>
							<th scope="col">Granted</th>
							<th scope="col">Ends</th>
							{#if !own && session.can('RevokePermission')}
								<th scope="col" class="end">Actions</th>
							{/if}
						</tr>
					</thead>
					<tbody>
						{#each live as held (held.method)}
							{const name = $derived(methodName(held.method) as Method)}
							<tr>
								<td>
									<code>{name}</code>
									<p class="small soft">{meaningOf(name)}</p>
								</td>
								<td>
									{dateTime(held.grantedAt)}
									<p class="small soft">{granter(held)}</p>
								</td>
								<td>{dateTime(expiryOf(held))}</td>
								{#if !own && session.can('RevokePermission')}
									<td class="end">
										<button
											type="button"
											class="compact"
											aria-label="Revoke {name}"
											onclick={() => askRevoke(held)}
										>
											Revoke
										</button>
									</td>
								{/if}
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		{/if}
		{#if past.length > 0}
			<details>
				<summary>Past permissions ({past.length})</summary>
				<ul>
					{#each past as held, index (index)}
						<li class="row">
							<code>{methodName(held.method)}</code>
							{#if held.revocation}
								<Badge>Revoked</Badge>
								<span class="small soft">
									{dateTime(held.revocation.at)} by {short(held.revocation.by)}
								</span>
							{:else if held.retired}
								<Badge>Retired</Badge>
								<span class="small soft">
									It allows nothing now. Granted {dateTime(held.grantedAt)}
									{granter(held)}
								</span>
							{:else}
								<Badge>Expired</Badge>
								<span class="small soft">{dateTime(expiryOf(held))}</span>
							{/if}
						</li>
					{/each}
				</ul>
			</details>
		{/if}
	</Loadable>
</section>

{#if asking !== null}
	<ConfirmDialog
		title={asking === 'grant' ? 'Grant a permission?' : `Revoke ${method}?`}
		confirmLabel={asking === 'grant' ? 'Grant permission' : 'Revoke permission'}
		danger={asking === 'revoke'}
		stepUp="passkey"
		{validate}
		onconfirm={confirm}
		onclose={() => (asking = null)}
	>
		{#snippet effect()}
			{#if asking === 'grant'}
				<p>
					Admin <span class="serial">{short(publicId)}</span> can use this as soon as you confirm.
				</p>
			{:else if method !== ''}
				<p>
					Admin <span class="serial">{short(publicId)}</span> loses this at once: {meaningOf(
						method
					)}
				</p>
			{/if}
			{#if asking === 'grant' && method === 'GrantPermission'}
				<p class="banner warn">
					With this one, they can give any permission to any other admin. Be sure you trust them.
				</p>
			{/if}
		{/snippet}
		{#if asking === 'grant'}
			<Field
				label="Permission"
				error={methodError}
				hint={method === '' ? undefined : meaningOf(method)}
			>
				{#snippet children(control)}
					<select {...control} required bind:value={method} onchange={() => (methodError = null)}>
						<option value="" disabled>Pick one</option>
						{#each grantable as one (one)}<option value={one}>{one}</option>{/each}
					</select>
				{/snippet}
			</Field>
			<label class="choice">
				<input type="checkbox" bind:checked={ends} onchange={toggleEnds} />
				<span>End it at a set time</span>
			</label>
			{#if ends}
				<Field label="Ends at (UTC)" error={untilError} hint={EXPIRY_HINT}>
					{#snippet children(control)}
						<input
							{...control}
							type="datetime-local"
							required
							min={minUntil}
							max={maxUntil}
							bind:value={until}
							oninput={() => (untilError = null)}
						/>
					{/snippet}
				</Field>
				<div class="row" role="group" aria-label="Quick expiry presets">
					{#each PRESETS as preset (preset.label)}
						<button type="button" class="compact" onclick={() => applyPreset(preset.offsetMs)}>
							{preset.label}
						</button>
					{/each}
				</div>
			{/if}
		{/if}
	</ConfirmDialog>
{/if}

<style>
	summary {
		font-weight: 600;
		font-size: 14px;
		cursor: pointer;
	}
	li {
		padding: 8px 0;
	}
</style>
