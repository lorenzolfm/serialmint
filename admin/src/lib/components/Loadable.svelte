<script lang="ts" generics="T">
	import { untrack } from 'svelte';
	import type { Snippet } from 'svelte';
	import type { Loaded, Snapshot } from '#lib/state/loaded.svelte.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	type StatusAnnouncement<T> =
		| { status?: undefined; announceInitial?: never }
		| { status: (data: T) => string | null; announceInitial?: boolean };

	type Props = StatusAnnouncement<T> & {
		of: Loaded<T>;
		what: string;
		empty?: (data: T) => boolean;
		nothing?: string;
		retry?: () => Promise<void>;
		children: Snippet<[T]>;
	};

	type Tracker<T> =
		| { readonly kind: 'unset' }
		| {
				readonly kind: 'watching';
				readonly target: Loaded<T>;
				readonly initialSettled: boolean;
				readonly lastSnapshot: Snapshot<T> | null;
		  };

	let {
		of,
		what,
		empty,
		nothing,
		status,
		announceInitial = false,
		retry,
		children
	}: Props = $props();

	let subject = $derived.by(() => {
		const trimmed = what.trim();
		if (trimmed === '') throw new Error('Loadable requires a non-empty what.');
		return trimmed;
	});

	$effect.pre(() => {
		void subject;
	});

	function announcementFor(data: T): string | null {
		if (status === undefined) return null;
		const emptyText = nothing?.trim() ?? '';
		const raw = empty?.(data) && emptyText !== '' ? emptyText : status(data);
		const trimmed = raw?.trim() ?? '';
		return trimmed === '' ? null : trimmed;
	}

	let tracker: Tracker<T> = { kind: 'unset' };

	$effect(() => {
		const target = of;
		const loading = target.loading;
		const snapshot = target.snapshot;
		const error = target.error;

		untrack(() => {
			if (tracker.kind === 'unset' || tracker.target !== target) {
				tracker = {
					kind: 'watching',
					target,
					initialSettled: !loading,
					lastSnapshot: snapshot
				};
				if (
					!loading &&
					announceInitial &&
					error === null &&
					snapshot !== null &&
					snapshot.source === 'refresh'
				) {
					const text = announcementFor(snapshot.data);
					if (text !== null) notice.announce({ tone: 'good', text });
				}
				return;
			}

			if (loading) return;

			const isInitial = !tracker.initialSettled;
			const changed = snapshot !== tracker.lastSnapshot;
			tracker = {
				kind: 'watching',
				target,
				initialSettled: true,
				lastSnapshot: snapshot
			};

			if (error !== null || snapshot === null || !changed) return;
			if (snapshot.source !== 'refresh') return;
			if (isInitial && !announceInitial) return;

			const text = announcementFor(snapshot.data);
			if (text !== null) notice.announce({ tone: 'good', text });
		});
	});
</script>

{#if of.error !== null}
	<div class="banner bad between" role="alert">
		<p>Could not load {subject}. {of.error}</p>
		<button type="button" class="compact" onclick={() => void (retry ?? of.refresh)()}>
			Try again<span class="hush">{` to load ${subject}`}</span>
		</button>
	</div>
{/if}

{#if of.data !== null}
	<div class={['held', { stale: of.loading }]} aria-busy={of.loading}>
		{#if empty?.(of.data)}
			<p class="nothing">{nothing}</p>
		{:else}
			{@render children(of.data)}
		{/if}
	</div>
{:else if of.loading}
	<div class="waiting" role="status">
		<span class="hush">Loading {subject}…</span>
		<span class="bar"></span>
		<span class="bar"></span>
		<span class="bar"></span>
	</div>
{/if}

<style>
	button {
		position: relative;
	}
	.held {
		min-width: 0;
	}
	.stale {
		opacity: 0.6;
	}
	.nothing {
		padding: 28px 0;
		color: var(--soft);
		text-align: center;
	}
	.waiting {
		display: grid;
		gap: 12px;
		padding: 8px 0;
	}
	.bar {
		height: 16px;
		border-radius: 6px;
		background: var(--raised);
		animation: breathe 1.4s ease-in-out infinite;
	}
	.bar:nth-child(3) {
		width: 82%;
	}
	.bar:nth-child(4) {
		width: 64%;
	}
	@keyframes breathe {
		50% {
			opacity: 0.45;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.bar {
			animation: none;
		}
	}
</style>
