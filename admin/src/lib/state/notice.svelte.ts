export interface Told {
	readonly tone: 'good' | 'bad';
	readonly text: string;
}

class Notice {
	told = $state.raw<Told | null>(null);

	get text(): string | null {
		return this.told?.text ?? null;
	}

	show(text: string): void {
		this.told = { tone: 'good', text };
	}

	fail(text: string): void {
		this.told = { tone: 'bad', text };
	}

	clear(): void {
		this.told = null;
	}
}

export const notice = new Notice();
