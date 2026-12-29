import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, test, vi } from 'vitest';
import UtcExpiryPicker from '#lib/components/UtcExpiryPicker.svelte';
import {
	DAY_MS,
	HOUR_MS,
	checkUtcExpiry,
	maxExpiryMinuteMs,
	nextWholeMinuteMs,
	presetExpiryLocal,
	utcClock,
	utcLocal,
	wholeMinuteFloorMs
} from '#lib/utc-expiry.ts';
import type { ExpiryMessages, ExpiryPreset } from '#lib/utc-expiry.ts';

const NOW = new Date('2026-12-27T14:25:30Z');
const MAX_MS = 30 * DAY_MS;
const PRESETS: readonly ExpiryPreset[] = [
	{ label: '1 hour', offsetMs: HOUR_MS },
	{ label: '24 hours', offsetMs: 24 * HOUR_MS },
	{ label: '7 days', offsetMs: 7 * DAY_MS }
];
const MESSAGES: ExpiryMessages = {
	empty: 'Enter when it ends in UTC.',
	past: 'Choose a UTC time in the future.',
	overMax: 'Choose a UTC time within 30 days from now.'
};

function descriptionOf(control: HTMLElement): string[] {
	const ids = control.getAttribute('aria-describedby')?.split(' ') ?? [];
	return ids.map((id) => document.getElementById(id)?.textContent ?? `nothing has the ID ${id}`);
}

afterEach(() => {
	vi.useRealTimers();
});

test('utc-expiry helpers floor minutes, compute bounds, format clocks, and check ranges', () => {
	const nowMs = NOW.getTime();
	expect(wholeMinuteFloorMs(nowMs)).toBe(Date.parse('2026-12-27T14:25:00Z'));
	expect(nextWholeMinuteMs(nowMs)).toBe(Date.parse('2026-12-27T14:26:00Z'));
	expect(nextWholeMinuteMs(Date.parse('2026-12-27T14:25:00Z'))).toBe(
		Date.parse('2026-12-27T14:26:00Z')
	);
	expect(maxExpiryMinuteMs(nowMs, MAX_MS)).toBe(Date.parse('2027-01-26T14:25:00Z'));
	expect(utcLocal(nowMs)).toBe('2026-12-27T14:25');
	expect(utcClock(nowMs)).toBe('2026-12-27 14:25 UTC');
	expect(presetExpiryLocal(24 * HOUR_MS, nowMs, MAX_MS)).toBe('2026-12-28T14:25');

	expect(checkUtcExpiry('', nowMs, MAX_MS, MESSAGES)).toEqual({
		kind: 'empty',
		message: MESSAGES.empty
	});
	expect(checkUtcExpiry('not-a-date', nowMs, MAX_MS, MESSAGES)).toEqual({
		kind: 'invalid',
		message: 'Enter a valid UTC date and time.'
	});
	expect(checkUtcExpiry('2026-12-27T14:25', nowMs, MAX_MS, MESSAGES)).toEqual({
		kind: 'invalid',
		message: MESSAGES.past
	});
	expect(checkUtcExpiry('2027-01-26T14:26', nowMs, MAX_MS, MESSAGES)).toEqual({
		kind: 'invalid',
		message: MESSAGES.overMax
	});
	expect(checkUtcExpiry('2026-12-28T14:25', nowMs, MAX_MS, MESSAGES).kind).toBe('valid');
});

test('keeps active preset across minute boundaries and clears it only on manual edit', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	render(UtcExpiryPicker, {
		value: '2026-12-28T14:25',
		activePreset: '24 hours',
		nowMs: NOW.getTime(),
		presets: PRESETS,
		maxMs: MAX_MS,
		maxHint: 'At most 30 days from now.',
		messages: MESSAGES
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
		activePreset: '24 hours',
		nowMs: NOW.getTime(),
		presets: PRESETS,
		maxMs: MAX_MS,
		messages: MESSAGES
	});

	expect(vi.getTimerCount()).toBe(1);
	const input = screen.getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(input.getAttribute('aria-invalid')).toBeNull();
	expect(screen.queryByRole('alert')).toBeNull();

	await fireEvent.input(input, { target: { value: '2026-12-27T14:25' } });
	const pastAlert = screen.getByRole('alert');
	expect(pastAlert.textContent).toBe(MESSAGES.past);
	expect(input.getAttribute('aria-invalid')).toBe('true');
	expect(descriptionOf(input)[0]).toBe(MESSAGES.past);
	expect(descriptionOf(input)[1]).toBe('Times are in UTC · Now: 2026-12-27 14:25 UTC');

	await fireEvent.input(input, { target: { value: '2027-01-26T14:26' } });
	expect(screen.getByRole('alert').textContent).toBe(MESSAGES.overMax);
	expect(input.getAttribute('aria-invalid')).toBe('true');

	unmount();
	expect(vi.getTimerCount()).toBe(0);
});
