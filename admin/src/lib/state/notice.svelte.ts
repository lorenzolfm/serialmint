export interface Told {
	readonly tone: 'good' | 'bad';
	readonly text: string;
}

class Notice {
	told = $state.raw<Told | null>(null);
	spoken = $state.raw<Told | null>(null);

	get text(): string | null {
		return this.told?.text ?? null;
	}

	show(text: string): void {
		this.told = { tone: 'good', text };
		this.spoken = this.told;
	}

	fail(text: string): void {
		this.told = { tone: 'bad', text };
		this.spoken = this.told;
	}

	announce(spoken: Told): void {
		this.spoken = spoken;
	}

	hush(): void {
		this.spoken = null;
	}

	clear(): void {
		this.told = null;
		this.spoken = null;
	}
}

export const notice = new Notice();
