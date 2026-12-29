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
	await screen.findByText('This admin has no permissions now.');
	await press('Grant a permission');
	return { get, grantPermission };
}

afterEach(() => {
	vi.useRealTimers();
});

test('expiry field prefills 24 hours, shows live UTC clock, and keeps active preset', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	await openGrantDialog();

	const modal = dialog();
	await tick('End it at a set time', modal);

	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(until.value).toBe('2026-12-28T14:25');
	expect(until.min).toBe('2026-12-27T14:26');
	expect(until.max).toBe('2027-12-27T14:25');
	expect(descriptionOf(until)).toEqual([
		'Times are in UTC · Now: 2026-12-27 14:25 UTC · At most 365 days from now.'
	]);

	const oneHour = within(modal).getByRole('button', { name: '1 hour' });
	const twentyFourHours = within(modal).getByRole('button', { name: '24 hours' });
	const sevenDays = within(modal).getByRole('button', { name: '7 days' });
	const thirtyDays = within(modal).getByRole('button', { name: '30 days' });
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('true');

	await vi.advanceTimersByTimeAsync(60_000);
	expect(modal.textContent).toContain('Times are in UTC · Now: 2026-12-27 14:26 UTC');
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('true');

	await press('1 hour', modal);
	expect(until.value).toBe('2026-12-27T15:26');
	expect(oneHour.getAttribute('aria-pressed')).toBe('true');
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('false');

	await press('7 days', modal);
	expect(until.value).toBe('2027-01-03T14:26');
	expect(sevenDays.getAttribute('aria-pressed')).toBe('true');

	await press('30 days', modal);
	expect(until.value).toBe('2027-01-26T14:26');
	expect(thirtyDays.getAttribute('aria-pressed')).toBe('true');

	await type('Ends at (UTC)', '2027-01-10T10:00', modal);
	expect(oneHour.getAttribute('aria-pressed')).toBe('false');
	expect(twentyFourHours.getAttribute('aria-pressed')).toBe('false');
	expect(sevenDays.getAttribute('aria-pressed')).toBe('false');
	expect(thirtyDays.getAttribute('aria-pressed')).toBe('false');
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
	const pastAlert = within(modal).getByRole('alert');
	expect(pastAlert.textContent).toBe('Choose a UTC time in the future.');
	expect(until.getAttribute('aria-invalid')).toBe('true');
	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(grantPermission).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(until);

	await type('Ends at (UTC)', '2027-12-27T14:26', modal);
	const maxAlert = within(modal).getByRole('alert');
	expect(maxAlert.textContent).toBe('Choose a UTC time within 365 days (8,760 hours) from now.');
	expect(until.getAttribute('aria-invalid')).toBe('true');
	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(grantPermission).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(until);

	await press('24 hours', modal);
	expect(within(modal).queryByRole('alert')).toBeNull();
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

test('validate re-evaluates Date.now() and refreshes bounds across a minute', async () => {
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
	expect(until.min).toBe('2026-12-27T14:27');
	expect(until.max).toBe('2027-12-27T14:26');
	expect(until.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(until);
	expect(within(modal).getByText('Choose a UTC time in the future.')).toBeTruthy();
});

test('edits during passkey approval do not alter the validated grant request', async () => {
	vi.useFakeTimers({ toFake: ['Date'] });
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	let markStarted: (() => void) | undefined;
	const started = new Promise<void>((resolve) => {
		markStarted = resolve;
	});
	let finishPasskey: (() => void) | undefined;
	const { get } = passkey();
	const original = get.getMockImplementation();
	if (original === undefined) throw new Error('missing passkey mock');
	get.mockImplementation((...args) => {
		markStarted?.();
		return new Promise((resolve, reject) => {
			finishPasskey = () => {
				Promise.resolve(original(...args)).then(resolve, reject);
			};
		});
	});
	const grantPermission = vi.fn(() => ({}));
	await signedIn(ADMINS, {
		listPermissions: () => ({ permissions: [] }),
		grantPermission
	});
	render(PermissionsPanel, { publicId: OTHER });
	await screen.findByText('This admin has no permissions now.');
	await press('Grant a permission');

	const modal = dialog();
	await choose('Permission', 'GetSolvency', modal);
	await tick('End it at a set time', modal);
	await press('24 hours', modal);
	await submit(modal);
	await started;
	expect(get).toHaveBeenCalledOnce();

	await choose('Permission', 'GrantPermission', modal);
	await press('30 days', modal);
	await tick('End it at a set time', modal);
	finishPasskey?.();

	await waitFor(() => expect(notice.text).toBe('GetSolvency is granted.'));
	expect(sent(grantPermission)).toMatchObject({
		publicId: OTHER,
		method: methodPath('GetSolvency'),
		expiry: { case: 'expiresAt', value: at('2026-12-28T14:25:00Z') },
		proof: PASSKEY_PROOF
	});
});

test('toggling timed expiry off and back on resets the expiry input and error', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(new Date('2026-12-27T14:25:30Z'));
	await openGrantDialog();

	const modal = dialog();
	await tick('End it at a set time', modal);
	await type('Ends at (UTC)', '', modal);
	await submit(modal);
	expect(within(modal).getByText('Enter when the permission ends in UTC.')).toBeTruthy();

	await press('1 hour', modal);
	expect(within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)').value).toBe(
		'2026-12-27T15:25'
	);

	await tick('End it at a set time', modal);
	expect(within(modal).queryByLabelText('Ends at (UTC)')).toBeNull();

	await tick('End it at a set time', modal);
	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(until.value).toBe('2026-12-28T14:25');
	expect(until.getAttribute('aria-invalid')).toBeNull();
	expect(within(modal).getByRole('button', { name: '24 hours' }).getAttribute('aria-pressed')).toBe(
		'true'
	);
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
