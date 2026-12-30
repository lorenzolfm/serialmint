import { failureOf } from '#lib/api/failure.ts';

export type SnapshotSource = 'refresh' | 'append' | 'silent';

export interface Snapshot<T> {
	readonly data: T;
	readonly loadedAtMilliseconds: number;
	readonly source: SnapshotSource;
}

export class Loaded<T> {
	snapshot = $state.raw<Snapshot<T> | null>(null);
	error = $state<string | null>(null);
	loading = $state(true);
	#load: (signal: AbortSignal) => Promise<T>;
	#controller: AbortController | null = null;

	constructor(load: (signal: AbortSignal) => Promise<T>) {
		this.#load = load;
	}

	get data(): T | null {
		return this.snapshot === null ? null : this.snapshot.data;
	}

	refresh = (): Promise<void> => this.#loadWith('refresh');

	refreshSilently = (): Promise<void> => this.#loadWith('silent');

	async #loadWith(source: 'refresh' | 'silent'): Promise<void> {
		this.#controller?.abort();
		const controller = new AbortController();
		this.#controller = controller;
		this.loading = true;
		this.error = null;
		try {
			const data = await this.#load(controller.signal);
			if (!controller.signal.aborted) {
				this.snapshot = { data, loadedAtMilliseconds: Date.now(), source };
			}
		} catch (error) {
			if (!controller.signal.aborted) this.error = failureOf(error).message;
		} finally {
			if (!controller.signal.aborted) this.loading = false;
		}
	}

	stop = (): void => {
		this.#controller?.abort();
	};
}

export interface Page<Row, Cursor> {
	readonly rows: readonly Row[];
	readonly next: Cursor | undefined;
}

export type MoreState =
	| { readonly kind: 'idle' }
	| { readonly kind: 'loading' }
	| { readonly kind: 'failed'; readonly message: string };

export type NextOutcome =
	| { readonly kind: 'loaded'; readonly added: number; readonly endOfList: boolean }
	| { readonly kind: 'failed' }
	| { readonly kind: 'ignored' };

type MoreInternal =
	| { readonly kind: 'idle' }
	| { readonly kind: 'loading'; readonly controller: AbortController }
	| { readonly kind: 'failed'; readonly message: string };

const MORE_IDLE = { kind: 'idle' } as const;
const MORE_LOADING = { kind: 'loading' } as const;
const NEXT_FAILED = { kind: 'failed' } as const;
const NEXT_IGNORED = { kind: 'ignored' } as const;

export class Paged<Row, Cursor> {
	#fetch: (after: Cursor | undefined, signal: AbortSignal) => Promise<Page<Row, Cursor>>;
	#more = $state.raw<MoreInternal>(MORE_IDLE);
	first: Loaded<Page<Row, Cursor>>;

	constructor(
		fetch: (after: Cursor | undefined, signal: AbortSignal) => Promise<Page<Row, Cursor>>
	) {
		this.#fetch = fetch;
		this.first = new Loaded((signal) => {
			this.#resetMore();
			return this.#fetch(undefined, signal);
		});
	}

	get rows(): readonly Row[] | null {
		return this.first.data?.rows ?? null;
	}

	get hasNext(): boolean {
		return this.first.data?.next !== undefined;
	}

	get more(): MoreState {
		return this.#more.kind === 'loading' ? MORE_LOADING : this.#more;
	}

	get canLoadMore(): boolean {
		return (
			!this.first.loading &&
			this.first.error === null &&
			this.#more.kind !== 'loading' &&
			this.first.snapshot !== null &&
			this.first.snapshot.data.next !== undefined
		);
	}

	refresh = (): Promise<void> => this.first.refresh();

	refreshSilently = (): Promise<void> => this.first.refreshSilently();

	next = async (): Promise<NextOutcome> => {
		if (this.first.loading || this.first.error !== null) return NEXT_IGNORED;
		if (this.#more.kind === 'loading') return NEXT_IGNORED;
		const baseSnapshot = this.first.snapshot;
		if (baseSnapshot === null) return NEXT_IGNORED;
		const after = baseSnapshot.data.next;
		if (after === undefined) return NEXT_IGNORED;

		const controller = new AbortController();
		this.#more = { kind: 'loading', controller };

		try {
			const page = await this.#fetch(after, controller.signal);
			if (this.#ownsMore(controller) && this.first.snapshot === baseSnapshot) {
				this.first.snapshot = {
					data: { rows: [...baseSnapshot.data.rows, ...page.rows], next: page.next },
					loadedAtMilliseconds: Date.now(),
					source: 'append'
				};
				this.#more = MORE_IDLE;
				return { kind: 'loaded', added: page.rows.length, endOfList: page.next === undefined };
			}
			return NEXT_IGNORED;
		} catch (error) {
			if (this.#ownsMore(controller) && this.first.snapshot === baseSnapshot) {
				this.#more = { kind: 'failed', message: failureOf(error).message };
				return NEXT_FAILED;
			}
			return NEXT_IGNORED;
		} finally {
			if (this.#more.kind === 'loading' && this.#more.controller === controller) {
				this.#more = MORE_IDLE;
			}
		}
	};

	stop = (): void => {
		this.first.stop();
		this.#resetMore();
	};

	#ownsMore(controller: AbortController): boolean {
		return (
			!controller.signal.aborted &&
			this.#more.kind === 'loading' &&
			this.#more.controller === controller
		);
	}

	#resetMore(): void {
		if (this.#more.kind === 'loading') {
			this.#more.controller.abort();
		}
		this.#more = MORE_IDLE;
	}
}
