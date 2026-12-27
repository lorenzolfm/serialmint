<script lang="ts">
	import { timestampDate } from '@bufbuild/protobuf/wkt';
	import type { Timestamp } from '@bufbuild/protobuf/wkt';
	import { onMount } from 'svelte';
	import Badge from '#lib/components/Badge.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import Field from '#lib/components/Field.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api, methodName, methodPath } from '#lib/api/client.ts';
	import type { Method } from '#lib/api/client.ts';
	import { UserError } from '#lib/api/failure.ts';
	import type { Proof } from '#lib/api/webauthn.ts';
	import { dateTime, short, utcTimestamp } from '#lib/format.ts';
	import type { Permission } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { expiryOf, meaningOf, missing } from '#lib/permissions.ts';
	import { Loaded, Paged } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	const LIVE_PAGES_MAX = 10;
	const MINUTE_MS = 60_000;
	const HOUR_MS = 60 * MINUTE_MS;
	const EXPIRY_HOURS_MAX = 8760;
	const EXPIRY_MS_MAX = EXPIRY_HOURS_MAX * HOUR_MS;
	const EXPIRY_HINT = 'Must be in the future and at most 365 days (8,760 hours) from now, in UTC.';
	const UTC_LOCAL_PATTERN = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/;
	const PRESETS = [
		{ label: '+1h', offsetMs: HOUR_MS },
		{ label: '+24h', offsetMs: 24 * HOUR_MS },
		{ label: '+7d', offsetMs: 7 * 24 * HOUR_MS },
		{ label: '+30d', offsetMs: 30 * 24 * HOUR_MS }
	] as const;

	type PresetOffsetMs = (typeof PRESETS)[number]['offsetMs'];

	type ExpiryCheck =
		| { readonly kind: 'empty'; readonly message: string }
		| { readonly kind: 'invalid'; readonly message: string }
		| { readonly kind: 'valid'; readonly timestamp: Timestamp };

	type GrantExpiry =
		| { readonly case: 'never'; readonly value: Record<string, never> }
		| { readonly case: 'expiresAt'; readonly value: Timestamp };

	interface ValidGrant {
		readonly method: Method;
		readonly expiry: GrantExpiry;
	}

	type ExpiryDraft =
		{ readonly kind: 'never' } | { readonly kind: 'until'; raw: string; error: string | null };

	type DialogState =
		| { readonly kind: 'idle' }
		| {
				readonly kind: 'granting';
				method: Method | '';
				methodError: string | null;
				expiry: ExpiryDraft;
				nowMs: number;
				submitted: ValidGrant | null;
		  }
		| {
				readonly kind: 'revoking';
				readonly method: Method;
		  };

	function assert(condition: boolean, message: string): asserts condition {
		if (!condition) throw new RangeError(message);
	}

	assert(EXPIRY_MS_MAX > MINUTE_MS, 'EXPIRY_MS_MAX must exceed one minute');
	for (const preset of PRESETS) {
		assert(preset.offsetMs >= MINUTE_MS, 'preset offset must be at least one minute');
		assert(preset.offsetMs <= EXPIRY_MS_MAX, 'preset offset must not exceed EXPIRY_MS_MAX');
	}

	function wholeMinuteFloorMs(epochMs: number): number {
		assert(Number.isFinite(epochMs), 'epochMs must be finite');
		const flooredMs = Math.floor(epochMs / MINUTE_MS) * MINUTE_MS;
		assert(flooredMs <= epochMs, 'floored minute must not exceed epochMs');
		assert(epochMs - flooredMs < MINUTE_MS, 'floored minute must be within one minute of epochMs');
		return flooredMs;
	}

	function nextWholeMinuteMs(nowMs: number): number {
		assert(Number.isFinite(nowMs), 'nowMs must be finite');
		const nextMs = wholeMinuteFloorMs(nowMs) + MINUTE_MS;
		assert(nextMs > nowMs, 'next whole minute must be strictly after nowMs');
		assert(nextMs - nowMs <= MINUTE_MS, 'next whole minute must be within one minute of nowMs');
		return nextMs;
	}

	function maxExpiryMinuteMs(nowMs: number): number {
		assert(Number.isFinite(nowMs), 'nowMs must be finite');
		const maxMs = wholeMinuteFloorMs(nowMs + EXPIRY_MS_MAX);
		assert(maxMs <= nowMs + EXPIRY_MS_MAX, 'max expiry minute must not exceed EXPIRY_MS_MAX');
		assert(maxMs >= nextWholeMinuteMs(nowMs), 'max expiry minute must not precede min expiry');
		return maxMs;
	}

	function utcLocal(epochMs: number): string {
		assert(Number.isFinite(epochMs), 'epochMs must be finite');
		const formatted = new Date(epochMs).toISOString().slice(0, 16);
		assert(UTC_LOCAL_PATTERN.test(formatted), 'UTC local timestamp must match YYYY-MM-DDTHH:mm');
		return formatted;
	}

	function checkExpiry(raw: string, nowMs: number): ExpiryCheck {
		assert(Number.isFinite(nowMs), 'nowMs must be finite');
		if (raw === '') return { kind: 'empty', message: 'Enter when the permission ends in UTC.' };
		const timestamp = utcTimestamp(raw);
		if (timestamp === null) {
			return { kind: 'invalid', message: 'Enter a valid UTC date and time.' };
		}
		const targetMs = timestampDate(timestamp).getTime();
		assert(Number.isFinite(targetMs), 'targetMs must be finite');
		if (targetMs <= nowMs) return { kind: 'invalid', message: 'Choose a UTC time in the future.' };
		if (targetMs > nowMs + EXPIRY_MS_MAX) {
			return {
				kind: 'invalid',
				message: 'Choose a UTC time within 365 days (8,760 hours) from now.'
			};
		}
		assert(targetMs > nowMs, 'valid expiry must be after nowMs');
		assert(targetMs <= nowMs + EXPIRY_MS_MAX, 'valid expiry must not exceed EXPIRY_MS_MAX');
		return { kind: 'valid', timestamp };
	}

	let { publicId }: { publicId: string } = $props();

	let pastOpen = $state(false);
	let pastVersion = 1;
	let pastLoadedVersion = 0;

	const permissions = new Loaded(async (signal) => {
		const all: Permission[] = [];
		let after: bigint | undefined;
		for (let page = 0; page < LIVE_PAGES_MAX; page += 1) {
			const answer = await api().listPermissions(
				{ publicId, after, status: { kind: { case: 'live', value: {} } } },
				{ signal }
			);
			all.push(...answer.permissions);
			after = answer.nextAfter;
			if (after === undefined) return all;
		}
		throw new UserError('This admin has too many live permissions to list. Use the CLI instead.');
	});

	const past = new Paged<Permission, bigint>(async (after, signal) => {
		const startedVersion = pastVersion;
		const answer = await api().listPermissions(
			{ publicId, after, status: { kind: { case: 'past', value: {} } } },
			{ signal }
		);
		if (after === undefined && !signal.aborted) {
			pastLoadedVersion = startedVersion;
		}
		return { rows: answer.permissions, next: answer.nextAfter };
	});

	let dialog = $state<DialogState>({ kind: 'idle' });

	let live = $derived(permissions.data ?? []);
	let grantable = $derived(missing(live));
	let own = $derived(publicId === session.who?.publicId);

	onMount(() => {
		void permissions.refresh();
		return () => {
			permissions.stop();
			past.stop();
		};
	});

	function onPastToggle(event: Event) {
		pastOpen = (event.currentTarget as HTMLDetailsElement).open;
		if (!pastOpen) {
			past.stop();
			return;
		}
		if (pastLoadedVersion !== pastVersion) {
			void past.refresh();
		}
	}

	function askGrant() {
		const nowMs = Date.now();
		assert(Number.isFinite(nowMs), 'nowMs must be finite');
		dialog = {
			kind: 'granting',
			method: '',
			methodError: null,
			expiry: { kind: 'never' },
			nowMs,
			submitted: null
		};
	}

	function setEnds(checked: boolean) {
		if (dialog.kind !== 'granting') return;
		const nowMs = Date.now();
		assert(Number.isFinite(nowMs), 'nowMs must be finite');
		dialog.nowMs = nowMs;
		dialog.expiry = checked ? { kind: 'until', raw: '', error: null } : { kind: 'never' };
	}

	function applyPreset(offsetMs: PresetOffsetMs) {
		assert(offsetMs >= MINUTE_MS, 'preset offset must be at least one minute');
		assert(offsetMs <= EXPIRY_MS_MAX, 'preset offset must not exceed EXPIRY_MS_MAX');
		if (dialog.kind !== 'granting' || dialog.expiry.kind !== 'until') return;
		const nowMs = Date.now();
		const presetMs = wholeMinuteFloorMs(nowMs + offsetMs);
		assert(presetMs >= nextWholeMinuteMs(nowMs), 'preset must not precede min expiry minute');
		assert(presetMs <= maxExpiryMinuteMs(nowMs), 'preset must not exceed max expiry minute');
		dialog.nowMs = nowMs;
		dialog.expiry.raw = utcLocal(presetMs);
		dialog.expiry.error = null;
	}

	function askRevoke(held: Permission) {
		dialog = {
			kind: 'revoking',
			method: methodName(held.method) as Method
		};
	}

	function validate(): boolean {
		if (dialog.kind === 'revoking') return true;
		if (dialog.kind !== 'granting') return false;
		const nowMs = Date.now();
		dialog.nowMs = nowMs;
		dialog.methodError = dialog.method === '' ? 'Pick a permission to grant.' : null;
		let grantExpiry: GrantExpiry | null;
		if (dialog.expiry.kind === 'never') {
			grantExpiry = { case: 'never', value: {} };
		} else {
			const checked = checkExpiry(dialog.expiry.raw, nowMs);
			if (checked.kind === 'valid') {
				dialog.expiry.error = null;
				grantExpiry = { case: 'expiresAt', value: checked.timestamp };
			} else {
				dialog.expiry.error = checked.message;
				grantExpiry = null;
			}
		}
		if (dialog.method !== '' && grantExpiry !== null) {
			dialog.submitted = { method: dialog.method, expiry: grantExpiry };
			return true;
		}
		dialog.submitted = null;
		return false;
	}

	async function confirm(proof: Proof) {
		if (dialog.kind === 'revoking') {
			const revoked = dialog.method;
			await api().revokePermission({ publicId, method: methodPath(revoked), proof });
			notice.show(`${revoked} is revoked.`);
		} else if (dialog.kind === 'granting') {
			if (dialog.submitted === null) throw new UserError('Pick a permission.');
			const { method, expiry } = dialog.submitted;
			await api().grantPermission({
				publicId,
				method: methodPath(method),
				expiry,
				proof
			});
			notice.show(`${method} is granted.`);
		} else {
			return;
		}
		dialog = { kind: 'idle' };
		pastVersion += 1;
		await permissions.refresh();
		if (pastOpen) {
			await past.refresh();
		}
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
	<Loadable of={permissions} what="permissions">
		{#if live.length === 0}
			<p class="soft">This admin has no permissions now.</p>
		{:else}
			<ScrollRegion label="Live permissions">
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
			</ScrollRegion>
		{/if}
		<details open={pastOpen} ontoggle={onPastToggle}>
			<summary>Past permissions</summary>
			{#if pastOpen}
				<Loadable
					of={past.first}
					what="past permissions"
					empty={(page) => page.rows.length === 0}
					nothing="This admin has no past permissions."
					retry={past.refresh}
				>
					{#snippet children(page)}
						<ul>
							{#each page.rows as held, index (index)}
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
					{/snippet}
				</Loadable>
				<MoreRows of={past} />
			{/if}
		</details>
	</Loadable>
</section>

{#if dialog.kind !== 'idle'}
	<ConfirmDialog
		title={dialog.kind === 'granting' ? 'Grant a permission?' : `Revoke ${dialog.method}?`}
		confirmLabel={dialog.kind === 'granting' ? 'Grant permission' : 'Revoke permission'}
		danger={dialog.kind === 'revoking'}
		stepUp="passkey"
		{validate}
		onconfirm={confirm}
		onclose={() => (dialog = { kind: 'idle' })}
	>
		{#snippet effect()}
			{#if dialog.kind === 'granting'}
				<p>
					Admin <span class="serial">{short(publicId)}</span> can use this as soon as you confirm.
				</p>
				{#if dialog.method === 'GrantPermission'}
					<p class="banner warn">
						With this one, they can give any permission to any other admin. Be sure you trust them.
					</p>
				{/if}
			{:else if dialog.kind === 'revoking'}
				<p>
					Admin <span class="serial">{short(publicId)}</span> loses this at once: {meaningOf(
						dialog.method
					)}
				</p>
			{/if}
		{/snippet}
		{#if dialog.kind === 'granting'}
			{const grant = $derived(dialog)}
			<Field
				label="Permission"
				error={grant.methodError}
				hint={grant.method === '' ? undefined : meaningOf(grant.method)}
			>
				{#snippet children(control)}
					<select
						{...control}
						required
						bind:value={grant.method}
						onchange={() => (grant.methodError = null)}
					>
						<option value="" disabled>Pick one</option>
						{#each grantable as one (one)}<option value={one}>{one}</option>{/each}
					</select>
				{/snippet}
			</Field>
			<label class="choice">
				<input
					type="checkbox"
					checked={grant.expiry.kind === 'until'}
					onchange={(event) => setEnds(event.currentTarget.checked)}
				/>
				<span>End it at a set time</span>
			</label>
			{#if grant.expiry.kind === 'until'}
				{const until = $derived(grant.expiry)}
				<Field label="Ends at (UTC)" error={until.error} hint={EXPIRY_HINT}>
					{#snippet children(control)}
						<input
							{...control}
							type="datetime-local"
							required
							min={utcLocal(nextWholeMinuteMs(grant.nowMs))}
							max={utcLocal(maxExpiryMinuteMs(grant.nowMs))}
							bind:value={until.raw}
							oninput={() => (until.error = null)}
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
