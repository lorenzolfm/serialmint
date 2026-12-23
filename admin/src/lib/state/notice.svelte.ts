class Notice {
	text = $state<string | null>(null);

	show(text: string): void {
		this.text = text;
	}

	clear(): void {
		this.text = null;
	}
}

export const notice = new Notice();
