import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, test, vi } from 'vitest';
import UtcExpiryPicker from '#lib/components/UtcExpiryPicker.svelte';
import { DAY_MS, HOUR_MS } from '#lib/expiry.ts';
import type { ExpiryOptions, ExpiryPreset } from '#lib/expiry.ts';

const NOW = new Date('2026-12-27T14:25:30Z');
const MAX_MS = 30 * DAY_MS;
const PRESETS: readonly ExpiryPreset[] = [
	{ label: '1 hour', offsetMs: HOUR_MS },
	{ label: '24 hours', offsetMs: 24 * HOUR_MS },
	{ label: '7 days', offsetMs: 7 * DAY_MS }
];
const OPTIONS: ExpiryOptions = {
	lifetimeMsMax: MAX_MS,
	messages: {
		empty: 'Enter when it ends in UTC.',
		invalid: 'Enter a valid UTC date and time.',
		past: 'Choose a UTC time in the future.',
		tooLate: 'Choose a UTC time within 30 days from now.'
	}
};

function descriptionOf(control: HTMLElement): string[] {
	const ids = control.getAttribute('aria-describedby')?.split(' ') ?? [];
	return ids.map((id) => document.getElementById(id)?.textContent ?? `nothing has the ID ${id}`);
}

afterEach(() => {
	vi.useRealTimers();
});

test('keeps active preset across minute boundaries and clears it only on manual edit', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	render(UtcExpiryPicker, {
		value: '2026-12-28T14:25',
		defaultPreset: '24 hours',
		nowMs: NOW.getTime(),
		presets: PRESETS,
		options: OPTIONS,
		maxHint: 'At most 30 days from now.'
	});

	const input = screen.getByLabelText<HTMLInputElement>('Ends at (UTC)');
	const oneHour = screen.getByRole('button', { name: '1 hour' });
	const twentyFourHours = screen.getByRole('button', { name: '24 hours' });
	const sevenDays = screen.getByRole('button', { name: '7 days' });

	expect(oneHour.compareDocumentPosition(input) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('true');
	expect(oneHour.getAttribute('aria-pressed')).toBe('false');
	expect(descriptionOf(input)).toEqual([
		'Times are in UTC · Now: 2026-12-27 14:25 UTC · At most 30 days from now.'
	]);

	await vi.advanceTimersByTimeAsync(60_000);
	expect(descriptionOf(input)).toEqual([
		'Times are in UTC · Now: 2026-12-27 14:26 UTC · At most 30 days from now.'
	]);
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('true');

	await fireEvent.input(input, { target: { value: '2026-12-29T10:00' } });
	expect(oneHour.getAttribute('aria-pressed')).toBe('false');
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('false');
	expect(sevenDays.getAttribute('aria-pressed')).toBe('false');

	await fireEvent.click(sevenDays);
	expect(sevenDays.getAttribute('aria-pressed')).toBe('true');
	expect(input.value).toBe('2027-01-03T14:26');
});

test('shows range alert, updates aria attributes, and clears interval on unmount', async () => {
	vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] });
	vi.setSystemTime(NOW);
	const { unmount } = render(UtcExpiryPicker, {
		value: '2026-12-28T14:25',
		defaultPreset: '24 hours',
		nowMs: NOW.getTime(),
		presets: PRESETS,
		options: OPTIONS
	});

	expect(vi.getTimerCount()).toBe(1);
	const input = screen.getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(input.getAttribute('aria-invalid')).toBeNull();
	expect(screen.queryByRole('alert')).toBeNull();

	await fireEvent.input(input, { target: { value: '2026-12-27T14:25' } });
	const pastAlert = screen.getByRole('alert');
	expect(pastAlert.textContent).toBe(OPTIONS.messages.past);
	expect(input.getAttribute('aria-invalid')).toBe('true');
	expect(descriptionOf(input)[0]).toBe(OPTIONS.messages.past);
	expect(descriptionOf(input)[1]).toBe('Times are in UTC · Now: 2026-12-27 14:25 UTC');

	await fireEvent.input(input, { target: { value: '2027-01-26T14:26' } });
	expect(screen.getByRole('alert').textContent).toBe(OPTIONS.messages.tooLate);
	expect(input.getAttribute('aria-invalid')).toBe('true');

	unmount();
	expect(vi.getTimerCount()).toBe(0);
});

test('clears active preset when the chosen timestamp expires into the past', async () => {
	vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] });
	vi.setSystemTime(NOW);
	render(UtcExpiryPicker, {
		value: '2026-12-27T15:25',
		defaultPreset: '1 hour',
		nowMs: NOW.getTime(),
		presets: PRESETS,
		options: OPTIONS
	});

	const oneHour = screen.getByRole('button', { name: '1 hour' });
	const input = screen.getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(oneHour.getAttribute('aria-pressed')).toBe('true');

	await vi.advanceTimersByTimeAsync(HOUR_MS);
	expect(screen.getByRole('alert').textContent).toBe(OPTIONS.messages.past);
	expect(input.getAttribute('aria-invalid')).toBe('true');
	expect(oneHour.getAttribute('aria-pressed')).toBe('false');

	await fireEvent.click(oneHour);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(input.value).toBe('2026-12-27T16:25');
	expect(oneHour.getAttribute('aria-pressed')).toBe('true');
});

test('rejects invalid preset configuration, unknown defaultPreset, and blank labels', () => {
	const base = {
		value: '2026-12-28T14:25',
		nowMs: NOW.getTime(),
		presets: PRESETS,
		options: OPTIONS
	};
	expect(() => render(UtcExpiryPicker, { ...base, defaultPreset: 'unknown' })).toThrow(RangeError);
	expect(() => render(UtcExpiryPicker, { ...base, presets: [] })).toThrow(RangeError);
	expect(() => render(UtcExpiryPicker, { ...base, label: '   ' })).toThrow(RangeError);
	expect(() => render(UtcExpiryPicker, { ...base, maxHint: '   ' })).toThrow(RangeError);
});
