<script lang="ts">
	import { onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import Badge from '#lib/components/Badge.svelte';
	import Gate from '#lib/components/Gate.svelte';
	import Identifier from '#lib/components/Identifier.svelte';
	import Loadable from '#lib/components/Loadable.svelte';
	import MoreRows from '#lib/components/MoreRows.svelte';
	import PageHead from '#lib/components/PageHead.svelte';
	import PermissionsPanel from '#lib/components/PermissionsPanel.svelte';
	import RefreshButton from '#lib/components/RefreshButton.svelte';
	import ScrollRegion from '#lib/components/ScrollRegion.svelte';
	import { api } from '#lib/api/client.ts';
	import { dateTime, plural, short } from '#lib/format.ts';
	import type { Admin } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { DEFAULT_LOG_FILTERS, logFiltersHref } from '#lib/log-filters.ts';
	import { redactText } from '#lib/redact.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	function assert(condition: boolean, message: string): asserts condition {
		if (!condition) throw new RangeError(message);
	}

	function parseActiveOnly(params: Pick<URLSearchParams, 'get'>): boolean {
		const raw = params.get('activeOnly');
		return raw !== 'false' && raw !== '0';
	}

	function adminsHref(
		adminId: string | null,
		onlyActive: boolean
	): '/admins' | `/admins?${string}` {
		const parts: string[] = [];
		const trimmed = adminId?.trim() ?? '';
		if (trimmed !== '') parts.push(`admin=${encodeURIComponent(trimmed)}`);
		if (!onlyActive) parts.push('activeOnly=false');
		return parts.length === 0 ? '/admins' : `/admins?${parts.join('&')}`;
	}

	let activeOnly = $state(parseActiveOnly(page.url.searchParams));
	let syncedActiveOnly = parseActiveOnly(page.url.searchParams);
	const knownDeactivatedIds = new SvelteSet<string>();
	let picked = $derived(page.url.searchParams.get('admin'));
	const canPermissions = $derived(session.can('ListPermissions'));
	const canLogs = $derived(session.can('ListAdminLogs'));
	const hasActions = $derived(canPermissions || canLogs);

	const admins = new Paged<Admin, bigint>(async (after, signal) => {
		const answer = await api().listAdmins(
			{ after, activeOnly, redactPersonalData: true },
			{ signal }
		);
		return { rows: answer.admins, next: answer.nextAfter };
	});

	const pickedAdmin = $derived(
		picked === null ? null : (admins.rows?.find((admin) => admin.publicId === picked) ?? null)
	);
	const pickedDeactivated = $derived(
		picked !== null && (pickedAdmin?.deactivatedAt !== undefined || knownDeactivatedIds.has(picked))
	);

	$effect(() => {
		const next = parseActiveOnly(page.url.searchParams);
		if (next === syncedActiveOnly) return;
		syncedActiveOnly = next;
		activeOnly = next;
		if (session.can('ListAdmins')) void admins.refresh();
	});

	onMount(() => {
		if (session.can('ListAdmins')) void admins.refresh();
		return admins.stop;
	});

	function syncUrl(href: '/admins' | `/admins?${string}`) {
		void goto(resolve(href), { reset: false }).catch(() => {
			syncedActiveOnly = parseActiveOnly(page.url.searchParams);
		});
	}

	function closePermissions() {
		if (picked === null) return;
		syncUrl(adminsHref(null, activeOnly));
	}

	function handleDeactivated(publicId: string) {
		assert(publicId.trim() !== '', 'deactivated admin publicId must not be empty');
		knownDeactivatedIds.add(publicId);
		if (session.can('ListAdmins')) void admins.refreshSilently();
	}

	function pick(publicId: string) {
		assert(publicId.trim() !== '', 'picked admin publicId must not be empty');
		const next = picked === publicId ? null : publicId;
		const href = adminsHref(next, activeOnly);
		if (`${page.url.pathname}${page.url.search}` === href) return;
		syncUrl(href);
	}

	function toggleActiveOnly() {
		const previousActiveOnly = syncedActiveOnly;
		syncedActiveOnly = activeOnly;
		const nextPicked = activeOnly && pickedDeactivated ? null : picked;
		const href = adminsHref(nextPicked, activeOnly);
		const expectedSearch = href.includes('?') ? href.slice(href.indexOf('?')) : '';
		if (activeOnly !== previousActiveOnly || page.url.search !== expectedSearch) {
			syncUrl(href);
		}
		void admins.refresh();
	}
</script>

<PageHead title="Admins" about="Who can operate the mint, and what each of them may do.">
	{#if session.can('ListAdmins')}
		<label class="choice">
			<input type="checkbox" bind:checked={activeOnly} onchange={toggleActiveOnly} />
			<span>Only active</span>
		</label>
		<RefreshButton
			loading={admins.first.loading}
			loadedAtMilliseconds={admins.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={admins.refresh}
			announce={false}
		/>
	{/if}
</PageHead>

<Gate needs="ListAdmins">
	<section class="card" aria-label="All admins">
		<Loadable
			of={admins.first}
			what="admins"
			empty={(all) => all.rows.length === 0}
			nothing="No admin matches."
			status={(all) => `Showing ${plural(all.rows.length, 'admin')}.`}
			retry={admins.refresh}
		>
			{#snippet children(all)}
				<ScrollRegion label="Admins table">
					<table>
						<thead>
							<tr>
								<th scope="col">Admin</th>
								<th scope="col">Email</th>
								<th scope="col">Status</th>
								<th scope="col">Created</th>
								{#if hasActions}
									<th scope="col" class="end">Actions</th>
								{/if}
							</tr>
						</thead>
						<tbody>
							{#each all.rows as admin (admin.publicId)}
								<tr>
									<td>
										<Identifier value={admin.publicId} label="admin ID {short(admin.publicId)}" />
										{#if admin.publicId === session.who?.publicId}<Badge>You</Badge>{/if}
									</td>
									<td>{redactText(admin.email)}</td>
									<td>
										{#if admin.deactivatedAt}
											<Badge>Deactivated</Badge>
											<p class="small soft">{dateTime(admin.deactivatedAt)}</p>
										{:else}
											<Badge tone="good">Active</Badge>
										{/if}
									</td>
									<td class="when">{dateTime(admin.createdAt)}</td>
									{#if hasActions}
										<td class="end">
											<div class="row actions-cell">
												{#if canPermissions}
													<button
														type="button"
														class="compact"
														aria-label="Permissions for {short(admin.publicId)}"
														aria-pressed={picked === admin.publicId}
														onclick={() => pick(admin.publicId)}
													>
														Permissions
													</button>
												{/if}
												{#if canLogs}
													<a
														class="button compact"
														href={resolve(
															logFiltersHref({ ...DEFAULT_LOG_FILTERS, admin: admin.publicId })
														)}
														aria-label="View logs for {short(admin.publicId)}"
													>
														View logs
													</a>
												{/if}
											</div>
										</td>
									{/if}
								</tr>
							{/each}
						</tbody>
					</table>
				</ScrollRegion>
			{/snippet}
		</Loadable>
		<MoreRows of={admins} />
	</section>
	<p class="small soft">
		New admins are made on the mint's host with <code>serialmint admin create</code>.
	</p>
</Gate>

{#if picked !== null && canPermissions}
	{#key picked}
		<PermissionsPanel
			publicId={picked}
			deactivated={pickedDeactivated}
			onclose={closePermissions}
			ondeactivated={handleDeactivated}
		/>
	{/key}
{/if}

<style>
	.actions-cell {
		justify-content: flex-end;
	}
	button[aria-pressed='true'] {
		background: var(--track);
		border-color: var(--ink);
	}
</style>
