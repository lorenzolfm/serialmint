export interface Told {
	readonly tone: 'good' | 'bad';
	readonly text: string;
}

class Notice {
	told = $state.raw<Told | null>(null);
	polite = $state('');
	alert = $state('');
	#politeTimer: ReturnType<typeof setTimeout> | null = null;
	#alertTimer: ReturnType<typeof setTimeout> | null = null;

	get text(): string | null {
		return this.told?.text ?? null;
	}

	show(text: string): void {
		this.told = { tone: 'good', text };
		this.#clearAlert();
		this.#sayPolite(text);
	}

	fail(text: string): void {
		this.told = { tone: 'bad', text };
		this.#clearPolite();
		this.#sayAlert(text);
	}

	announce(text: string): void {
		this.#sayPolite(text);
	}

	clear(): void {
		this.told = null;
		this.#clearPolite();
		this.#clearAlert();
	}

	#clearPolite(): void {
		if (this.#politeTimer !== null) {
			clearTimeout(this.#politeTimer);
			this.#politeTimer = null;
		}
		this.polite = '';
	}

	#clearAlert(): void {
		if (this.#alertTimer !== null) {
			clearTimeout(this.#alertTimer);
			this.#alertTimer = null;
		}
		this.alert = '';
	}

	#sayPolite(text: string): void {
		if (this.#politeTimer !== null) {
			clearTimeout(this.#politeTimer);
			this.#politeTimer = null;
		}
		if (text === '') {
			this.polite = '';
			return;
		}
		if (this.polite === text) {
			this.polite = '';
			this.#politeTimer = setTimeout(() => {
				this.#politeTimer = null;
				this.polite = text;
			}, 0);
			return;
		}
		this.polite = text;
	}

	#sayAlert(text: string): void {
		if (this.#alertTimer !== null) {
			clearTimeout(this.#alertTimer);
			this.#alertTimer = null;
		}
		if (text === '') {
			this.alert = '';
			return;
		}
		if (this.alert === text) {
			this.alert = '';
			this.#alertTimer = setTimeout(() => {
				this.#alertTimer = null;
				this.alert = text;
			}, 0);
			return;
		}
		this.alert = text;
	}
}

export const notice = new Notice();
