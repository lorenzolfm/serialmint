<script lang="ts">
	import { timestampFromMs } from '@bufbuild/protobuf/wkt';
	import { dateTime } from '#lib/format.ts';
	import { notice } from '#lib/state/notice.svelte.ts';

	type RefreshFlow =
		| { readonly kind: 'idle' }
		| { readonly kind: 'requested'; readonly beforeMs: number | null }
		| { readonly kind: 'loading'; readonly beforeMs: number | null };

	const IDLE: RefreshFlow = { kind: 'idle' };

	interface Props {
		loading: boolean;
		loadedAtMilliseconds: number | null;
		onrefresh: () => void | Promise<void>;
		announce?: boolean;
	}

	let { loading, loadedAtMilliseconds, onrefresh, announce = true }: Props = $props();

	let flow = $state.raw<RefreshFlow>(IDLE);

	function updatedText(epochMs: number): string {
		if (!Number.isFinite(epochMs)) {
			throw new RangeError('loadedAtMilliseconds must be finite');
		}
		return `Updated ${dateTime(timestampFromMs(epochMs))}`;
	}

	let label = $derived(loadedAtMilliseconds === null ? null : updatedText(loadedAtMilliseconds));

	$effect(() => {
		if (!announce) {
			flow = IDLE;
			return;
		}
		const isLoading = loading;
		const loadedAt = loadedAtMilliseconds;
		const current = flow;

		if (current.kind === 'idle') return;

		if (current.kind === 'requested') {
			if (isLoading) {
				flow = { kind: 'loading', beforeMs: current.beforeMs };
				return;
			}
			if (loadedAt !== current.beforeMs) {
				if (loadedAt !== null) {
					notice.announce({ tone: 'good', text: `${updatedText(loadedAt)}.` });
				}
				flow = IDLE;
			}
			return;
		}

		if (!isLoading) {
			if (loadedAt !== null && loadedAt !== current.beforeMs) {
				notice.announce({ tone: 'good', text: `${updatedText(loadedAt)}.` });
			}
			flow = IDLE;
		}
	});

	function refresh() {
		if (loading) return;
		const beforeMs = loadedAtMilliseconds;
		const run = onrefresh();
		if (!announce) {
			if (run !== undefined) void Promise.resolve(run).catch(() => undefined);
			return;
		}
		if (loading) {
			flow = { kind: 'loading', beforeMs };
			if (run !== undefined) void Promise.resolve(run).catch(() => undefined);
			return;
		}
		if (loadedAtMilliseconds !== beforeMs) {
			if (loadedAtMilliseconds !== null) {
				notice.announce({ tone: 'good', text: `${updatedText(loadedAtMilliseconds)}.` });
			}
			flow = IDLE;
			if (run !== undefined) void Promise.resolve(run).catch(() => undefined);
			return;
		}
		const requested: RefreshFlow = { kind: 'requested', beforeMs };
		flow = requested;
		if (run !== undefined) {
			void Promise.resolve(run)
				.catch(() => undefined)
				.finally(() => {
					if (flow === requested && !loading) flow = IDLE;
				});
		}
	}
</script>

{#if label !== null}
	<span class="soft small when">{label}</span>
{/if}
<button
	type="button"
	aria-disabled={loading ? 'true' : undefined}
	aria-busy={loading}
	onclick={refresh}
>
	{loading ? 'Refreshing…' : 'Refresh'}
</button>
