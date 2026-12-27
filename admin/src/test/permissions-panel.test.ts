import { render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import PermissionsPanel from '#lib/components/PermissionsPanel.svelte';
import { notice } from '#lib/state/notice.svelte.ts';
import { OTHER, at, passkey, sent, signedIn } from './backend.ts';
import { choose, dialog, press, submit, tick, type } from './page.ts';

const ADMINS = ['ListPermissions', 'GrantPermission', 'RevokePermission'] as const;
const PASSKEY_PROOF = { by: { case: 'passkey' } };

function descriptionOf(control: HTMLElement): string[] {
	const ids = control.getAttribute('aria-describedby')?.split(' ') ?? [];
	return ids.map((id) => document.getElementById(id)?.textContent ?? `nothing has the ID ${id}`);
}

async function openGrantDialog(grantPermission = vi.fn(() => ({}))) {
	const { get } = passkey();
	await signedIn(ADMINS, {
		listPermissions: () => ({ permissions: [] }),
		grantPermission
	});
	render(PermissionsPanel, { publicId: OTHER });
	await screen.findByText('This admin has no permissions yet.');
	await press('Grant a permission');
	return { get, grantPermission };
}

afterEach(() => {
	vi.useRealTimers();
});

test('expiry field renders next-minute min, 8,760h max, hint, and quick UTC presets', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	await openGrantDialog();

	const modal = dialog();
	await tick('End it at a set time', modal);

	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(until.min).toBe('2026-12-27T14:26');
	expect(until.max).toBe('2027-12-27T14:25');
	expect(descriptionOf(until)).toEqual([
		'Must be in the future and at most 365 days (8,760 hours) from now, in UTC.'
	]);

	await press('+1h', modal);
	expect(until.value).toBe('2026-12-27T15:25');

	await press('+24h', modal);
	expect(until.value).toBe('2026-12-28T14:25');

	await press('+7d', modal);
	expect(until.value).toBe('2027-01-03T14:25');

	await press('+30d', modal);
	expect(until.value).toBe('2027-01-26T14:25');
});

test('min rounds up to the next whole minute even on an exact minute boundary', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:00Z'));
	await openGrantDialog();

	const modal = dialog();
	await tick('End it at a set time', modal);

	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(until.min).toBe('2026-12-27T14:26');
	expect(until.max).toBe('2027-12-27T14:25');
});

test('past and over-limit expiries block passkey step-up with inline errors', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	const { get, grantPermission } = await openGrantDialog();

	const modal = dialog();
	await choose('Permission', 'GetSolvency', modal);
	await tick('End it at a set time', modal);
	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');

	await type('Ends at (UTC)', '2026-12-27T14:25', modal);
	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(grantPermission).not.toHaveBeenCalled();
	expect(until.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(until);
	expect(within(modal).getByText('Choose a UTC time in the future.')).toBeTruthy();

	await type('Ends at (UTC)', '2027-12-27T14:26', modal);
	expect(until.getAttribute('aria-invalid')).toBeNull();
	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(grantPermission).not.toHaveBeenCalled();
	expect(until.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(until);
	expect(
		within(modal).getByText('Choose a UTC time within 365 days (8,760 hours) from now.')
	).toBeTruthy();

	await press('+24h', modal);
	expect(until.getAttribute('aria-invalid')).toBeNull();
	expect(until.value).toBe('2026-12-28T14:25');

	await submit(modal);
	await waitFor(() => expect(notice.text).toBe('GetSolvency is granted.'));
	expect(get).toHaveBeenCalledOnce();
	expect(sent(grantPermission)).toMatchObject({
		publicId: OTHER,
		method: methodPath('GetSolvency'),
		expiry: { case: 'expiresAt', value: at('2026-12-28T14:25:00Z') },
		proof: PASSKEY_PROOF
	});
});

test('validate re-evaluates Date.now() when the dialog stays open across a minute', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	const { get, grantPermission } = await openGrantDialog();

	const modal = dialog();
	await choose('Permission', 'GetSolvency', modal);
	await tick('End it at a set time', modal);
	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	await type('Ends at (UTC)', '2026-12-27T14:26', modal);

	vi.setSystemTime(new Date('2026-12-27T14:26:00Z'));
	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(grantPermission).not.toHaveBeenCalled();
	expect(until.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(until);
	expect(within(modal).getByText('Choose a UTC time in the future.')).toBeTruthy();
});

test('selecting the exact max bound submits the expected expiresAt timestamp', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	const { get, grantPermission } = await openGrantDialog();

	const modal = dialog();
	await choose('Permission', 'GetSolvency', modal);
	await tick('End it at a set time', modal);
	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	await type('Ends at (UTC)', until.max, modal);
	await submit(modal);

	await waitFor(() => expect(notice.text).toBe('GetSolvency is granted.'));
	expect(get).toHaveBeenCalledOnce();
	expect(sent(grantPermission)).toMatchObject({
		publicId: OTHER,
		method: methodPath('GetSolvency'),
		expiry: { case: 'expiresAt', value: at('2027-12-27T14:25:00Z') },
		proof: PASSKEY_PROOF
	});
});

test('permanent grants still submit never without requiring an expiry', async () => {
	const { get, grantPermission } = await openGrantDialog();

	const modal = dialog();
	await choose('Permission', 'GetSolvency', modal);
	await submit(modal);

	await waitFor(() => expect(notice.text).toBe('GetSolvency is granted.'));
	expect(get).toHaveBeenCalledOnce();
	expect(sent(grantPermission)).toMatchObject({
		publicId: OTHER,
		method: methodPath('GetSolvency'),
		expiry: { case: 'never', value: {} },
		proof: PASSKEY_PROOF
	});
});
