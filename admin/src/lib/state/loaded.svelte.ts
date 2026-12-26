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
	#moreController: AbortController | null = null;
	first: Loaded<Page<Row, Cursor>>;
	more = $state(false);
	moreError = $state<string | null>(null);

	constructor(
		fetch: (after: Cursor | undefined, signal: AbortSignal) => Promise<Page<Row, Cursor>>
	) {
		this.#fetch = fetch;
		this.first = new Loaded((signal) => this.#fetch(undefined, signal));
	}

	get rows(): readonly Row[] | null {
		return this.first.data?.rows ?? null;
	}

	get hasNext(): boolean {
		return this.first.data?.next !== undefined;
	}

	refresh = async (): Promise<void> => {
		this.#moreController?.abort();
		this.#moreController = null;
		this.more = false;
		this.moreError = null;
		await this.first.refresh();
	};

	next = async (): Promise<void> => {
		if (this.first.loading || this.more) return;
		const after = this.first.data?.next;
		if (after === undefined) return;
		this.#moreController?.abort();
		const controller = new AbortController();
		this.#moreController = controller;
		this.more = true;
		this.moreError = null;
		try {
			const page = await this.#fetch(after, controller.signal);
			if (!controller.signal.aborted) {
				const existing = this.first.data?.rows ?? [];
				this.first.snapshot = {
					data: { rows: [...existing, ...page.rows], next: page.next },
					loadedAtMilliseconds: Date.now()
				};
			}
		} catch (error) {
			if (!controller.signal.aborted) this.moreError = failureOf(error).message;
		} finally {
			if (!controller.signal.aborted) this.more = false;
			if (this.#moreController === controller) this.#moreController = null;
		}
	};

	stop = (): void => {
		this.first.stop();
		this.#moreController?.abort();
		this.#moreController = null;
	};
}
