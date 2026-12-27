<script lang="ts">
	import { onMount } from 'svelte';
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
	import { api } from '#lib/api/client.ts';
	import { dateTime, short } from '#lib/format.ts';
	import type { Admin } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
	import { redactText } from '#lib/redact.ts';
	import { Paged } from '#lib/state/loaded.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';

	let activeOnly = $state(true);
	let picked = $derived(page.url.searchParams.get('admin'));

	const admins = new Paged<Admin, bigint>(async (after, signal) => {
		const answer = await api().listAdmins(
			{ after, activeOnly, redactPersonalData: true },
			{ signal }
		);
		return { rows: answer.admins, next: answer.nextAfter };
	});

	onMount(() => {
		if (session.can('ListAdmins')) void admins.refresh();
		return admins.stop;
	});

	function pick(publicId: string) {
		void goto(resolve(`/admins?admin=${encodeURIComponent(publicId)}`), { reset: false });
	}
</script>

<PageHead title="Admins" about="Who can operate the mint, and what each of them may do.">
	{#if session.can('ListAdmins')}
		<label class="choice">
			<input type="checkbox" bind:checked={activeOnly} onchange={() => void admins.refresh()} />
			<span>Only active</span>
		</label>
		<RefreshButton
			loading={admins.first.loading}
			loadedAtMilliseconds={admins.first.snapshot?.loadedAtMilliseconds ?? null}
			onrefresh={admins.refresh}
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
			retry={admins.refresh}
		>
			{#snippet children(all)}
				<div class="scroll">
					<table>
						<thead>
							<tr>
								<th scope="col">Admin</th>
								<th scope="col">Email</th>
								<th scope="col">Status</th>
								<th scope="col">Created</th>
								{#if session.can('ListPermissions')}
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
									{#if session.can('ListPermissions')}
										<td class="end">
											<button
												type="button"
												class="compact"
												aria-label="Permissions for {short(admin.publicId)}"
												aria-pressed={picked === admin.publicId}
												onclick={() => pick(admin.publicId)}
											>
												Permissions
											</button>
										</td>
									{/if}
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/snippet}
		</Loadable>
		<MoreRows of={admins} />
	</section>
	<p class="small soft">
		New admins are made on the mint's host with <code>serialmint admin create</code>.
	</p>
</Gate>

{#if picked !== null && session.can('ListPermissions')}
	{#key picked}<PermissionsPanel publicId={picked} />{/key}
{/if}
