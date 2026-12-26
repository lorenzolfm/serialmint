import { failureOf } from '#lib/api/failure.ts';

interface Snapshot<T> {
	readonly data: T;
	readonly loadedAtMilliseconds: number;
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

	refresh = async (): Promise<void> => {
		this.#controller?.abort();
		const controller = new AbortController();
		this.#controller = controller;
		this.loading = true;
		this.error = null;
		try {
			const data = await this.#load(controller.signal);
			if (!controller.signal.aborted) {
				this.snapshot = { data, loadedAtMilliseconds: Date.now() };
			}
		} catch (error) {
			if (!controller.signal.aborted) this.error = failureOf(error).message;
		} finally {
			if (!controller.signal.aborted) this.loading = false;
		}
	};

	stop = (): void => {
		this.#controller?.abort();
	};
}

export interface Page<Row, Cursor> {
	readonly rows: readonly Row[];
	readonly next: Cursor | undefined;
}

export class Paged<Row, Cursor> {
	#fetch: (after: Cursor | undefined, signal: AbortSignal) => Promise<Page<Row, Cursor>>;
	#after: Cursor | undefined;
	first: Loaded<Page<Row, Cursor>>;
	more = $state(false);

	constructor(
		fetch: (after: Cursor | undefined, signal: AbortSignal) => Promise<Page<Row, Cursor>>
	) {
		this.#fetch = fetch;
		this.first = new Loaded(async (signal) => {
			const page = await this.#fetch(this.#after, signal);
			const kept = this.#after === undefined ? [] : (this.first.data?.rows ?? []);
			return { rows: [...kept, ...page.rows], next: page.next };
		});
	}

	get rows(): readonly Row[] | null {
		return this.first.data?.rows ?? null;
	}

	get hasNext(): boolean {
		return this.first.data?.next !== undefined;
	}

	refresh = async (): Promise<void> => {
		this.#after = undefined;
		this.more = false;
		await this.first.refresh();
	};

	next = async (): Promise<void> => {
		this.#after = this.first.data?.next;
		if (this.#after === undefined) return;
		this.more = true;
		await this.first.refresh();
		this.more = false;
	};

	stop = (): void => {
		this.first.stop();
	};
}
