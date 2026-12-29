import { fireEvent, screen, within } from '@testing-library/svelte';

export async function press(name: string | RegExp, inside: HTMLElement = document.body) {
	await fireEvent.click(within(inside).getByRole('button', { name }));
}

export async function type(label: string | RegExp, value: string, inside = document.body) {
	await fireEvent.input(within(inside).getByLabelText(label), { target: { value } });
}

export async function choose(label: string | RegExp, value: string, inside = document.body) {
	const select = within(inside).getByLabelText(label) as HTMLSelectElement;
	const option = [...select.options].find((one) => one.value === value);
	if (option === undefined) throw new Error(`no option ${value}`);
	const query = select.querySelector.bind(select);
	select.querySelector = (selector: string) => (selector === ':checked' ? option : query(selector));
	await fireEvent.change(select, { target: { value } });
}

export async function tick(label: string | RegExp, inside: HTMLElement = document.body) {
	await fireEvent.click(within(inside).getByLabelText(label));
}

export function dialog(): HTMLElement {
	return screen.getByRole('dialog');
}

export async function submit(inside: HTMLElement = dialog()) {
	const form = inside.querySelector('form');
	if (form === null) throw new Error('no form to submit');
	await fireEvent.submit(form);
}

export function visibleText(element: HTMLElement): string {
	const clone = element.cloneNode(true) as HTMLElement;
	for (const hidden of clone.querySelectorAll('.hush')) {
		hidden.remove();
	}
	return (clone.textContent ?? '').trim();
}
