import { Code } from '@connectrpc/connect';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';
import { CronRunOutcome, OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { notice } from '#lib/state/notice.svelte.ts';
import Dashboard from '../routes/+page.svelte';
import Account from '../routes/account/+page.svelte';
import Admins from '../routes/admins/+page.svelte';
import Controls from '../routes/controls/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import Messages from '../routes/messages/+page.svelte';
import { ME, OTHER, at, passkey, refusal, sent, signedIn, unavailable } from './backend.ts';
import { cancels } from './navigation.ts';
import { choose, dialog, press, submit, tick, type } from './page.ts';

const place = vi.hoisted(() => ({ url: new URL('http://localhost/admins') }));
vi.mock('$app/state', () => ({ page: place }));

const HASH = 'c'.repeat(64);
const DIGEST = 'd'.repeat(64);
const PREIMAGE = 'e'.repeat(64);

function melt(outboxState: OutboxState) {
	return {
		id: 7n,
		unit: 'sat',
		amount: 5000n,
		feeReserve: 50n,
		paymentHash: HASH,
		payMessageId: 70n,
		outboxState,
		deadRevivals: outboxState === OutboxState.DEAD ? 2 : undefined,
		quoteDigest: DIGEST,
		stateVersion: 3,
		pendingAt: at('2026-12-23T10:00:00Z')
	};
}

const PASSKEY_PROOF = { by: { case: 'passkey' } };

function descriptionOf(control: HTMLElement): string[] {
	const ids = control.getAttribute('aria-describedby')?.split(' ') ?? [];
	return ids.map((id) => document.getElementById(id)?.textContent ?? `nothing has the ID ${id}`);
}

test('releasing a melt needs the LND check, a reason and a passkey', async () => {
	const { get } = passkey();
	const reconcileStuckMelt = vi.fn(() => ({ outcome: { case: 'failed', value: {} } as const }));
	await signedIn(['ListPendingMelts', 'ReconcileStuckMelt'], {
		listPendingMelts: () => ({ melts: [melt(OutboxState.DEAD)] }),
		reconcileStuckMelt
	});
	render(Melts);
	await screen.findByText('Stuck: retries ran out');
	await press('Release melt 7');
	expect(dialog().textContent).toContain('the holder gets the money twice');
	const go = within(dialog()).getByRole('button', { name: /Release ecash/ });
	expect(go).toHaveProperty('disabled', false);
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(reconcileStuckMelt).not.toHaveBeenCalled();
	const reason = within(dialog()).getByLabelText(/^Reason/);
	const check = within(dialog()).getByLabelText(/this payment failed for good/);
	expect(reason.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(reason);
	expect(within(dialog()).getByText('Enter a reason for the admin log.')).toBeTruthy();
	expect(check.getAttribute('aria-invalid')).toBe('true');
	expect(within(dialog()).getByText('Confirm that you checked this payment in LND.')).toBeTruthy();
	await type(/^Reason/, 'failed in LND', dialog());
	expect(reason.getAttribute('aria-invalid')).toBeNull();
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(check);
	await tick(/this payment failed for good/, dialog());
	expect(check.getAttribute('aria-invalid')).toBeNull();
	await submit();
	await waitFor(() => expect(notice.text).toContain('released'));
	expect(sent(reconcileStuckMelt)).toMatchObject({
		id: 7n,
		expectedPaymentHash: HASH,
		expectedPayMessageId: 70n,
		reason: 'failed in LND',
		resolution: { case: 'failDeadRevivals', value: 2 },
		proof: PASSKEY_PROOF
	});
	expect(screen.queryByRole('dialog')).toBeNull();
});

test('settling a melt shows inline errors and skips passkey on invalid input', async () => {
	const { get } = passkey();
	const reconcileStuckMelt = vi.fn(() => ({}));
	await signedIn(['ListPendingMelts', 'ReconcileStuckMelt'], {
		listPendingMelts: () => ({ melts: [melt(OutboxState.FINISHED)] }),
		reconcileStuckMelt
	});
	render(Melts);
	await screen.findByText('Sent, no result yet');
	await press('Settle melt 7');
	const preimage = within(dialog()).getByLabelText('Payment preimage');
	const fee = within(dialog()).getByLabelText('Routing fee paid, in sat');
	const preimageHint = '64 hex characters, from the settled payment in LND.';
	expect(descriptionOf(preimage)).toEqual([preimageHint]);
	await type('Payment preimage', 'abcd', dialog());
	await type('Routing fee paid, in sat', 'nope', dialog());
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(reconcileStuckMelt).not.toHaveBeenCalled();
	expect(preimage.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(preimage);
	expect(descriptionOf(preimage)).toEqual(['Enter 64 hex characters.', preimageHint]);
	expect(fee.getAttribute('aria-invalid')).toBe('true');
	expect(descriptionOf(fee)[0]).toBe('Enter a whole number of satoshis.');
});

test('settling a melt sends the preimage and the fee and tells the change', async () => {
	passkey();
	const reconcileStuckMelt = vi.fn(() => ({
		outcome: { case: 'settled', value: { changeCount: 3 } } as const
	}));
	await signedIn(['ListPendingMelts', 'ReconcileStuckMelt'], {
		listPendingMelts: () => ({ melts: [melt(OutboxState.FINISHED)] }),
		reconcileStuckMelt
	});
	render(Melts);
	await screen.findByText('Sent, no result yet');
	await press('Settle melt 7');
	await type(/^Payment preimage/, PREIMAGE.toUpperCase(), dialog());
	await type(/^Routing fee paid/, '12', dialog());
	await type(/^Reason/, 'paid in LND', dialog());
	await tick(/this payment succeeded/, dialog());
	await submit();
	await waitFor(() => expect(notice.text).toContain('settled'));
	expect(notice.text).toContain('3 change signatures');
	expect(sent(reconcileStuckMelt)).toMatchObject({
		id: 7n,
		expectedPaymentHash: HASH,
		expectedPayMessageId: 70n,
		resolution: { case: 'settle', value: { preimage: PREIMAGE, feePaidSatoshis: 12n } },
		proof: PASSKEY_PROOF
	});
});

test('an answer without an outcome is not told as a release', async () => {
	passkey();
	await signedIn(['ListPendingMelts', 'ReconcileStuckMelt'], {
		listPendingMelts: () => ({ melts: [melt(OutboxState.DEAD)] }),
		reconcileStuckMelt: () => ({})
	});
	render(Melts);
	await screen.findByText('Stuck: retries ran out');
	await press('Release melt 7');
	await type(/^Reason/, 'failed in LND', dialog());
	await tick(/this payment failed for good/, dialog());
	await submit();
	await waitFor(() => expect(notice.text).toContain('didn’t say how melt 7 ended'));
	expect(notice.text).not.toContain('released');
});

test('a melt that is still being paid offers no release', async () => {
	await signedIn(['ListPendingMelts', 'ReconcileStuckMelt'], {
		listPendingMelts: () => ({ melts: [melt(OutboxState.LIVE)] })
	});
	render(Melts);
	await screen.findByText('Being paid');
	expect(screen.queryByRole('button', { name: /^Release/ })).toBeNull();
});

test('an admin who only lists melts gets no actions', async () => {
	await signedIn(['ListPendingMelts'], {
		listPendingMelts: () => ({ melts: [melt(OutboxState.DEAD)] })
	});
	render(Melts);
	await screen.findByText('Stuck: retries ran out');
	expect(screen.queryByRole('button', { name: /^Settle/ })).toBeNull();
	expect(screen.queryByRole('button', { name: /^Release/ })).toBeNull();
});

test('more melts load after the ones shown', async () => {
	const second = { ...melt(OutboxState.LIVE), id: 8n, paymentHash: 'f'.repeat(64) };
	await signedIn(['ListPendingMelts'], {
		listPendingMelts: ({ after }) =>
			after === undefined
				? { melts: [melt(OutboxState.DEAD)], nextAfter: { id: 7n } }
				: { melts: [second] }
	});
	render(Melts);
	await screen.findByText(/^Melt 7,/);
	await press('Load more');
	expect(await screen.findByText(/^Melt 8,/)).toBeTruthy();
	expect(screen.getByText(/^Melt 7,/)).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Load more' })).toBeNull();
});

test('rotating names the keyset it saw and the new fee', async () => {
	const { get } = passkey();
	const rotateKeyset = vi.fn(() => ({ keysetId: '00new' }));
	await signedIn(['ListKeysets', 'RotateKeyset'], {
		listKeysets: () => ({
			keysets: [
				{
					keysetId: '00old',
					unit: { case: 'sat', value: {} },
					inputFeePartsPerThousand: 100,
					status: { case: 'active', value: {} }
				}
			]
		}),
		rotateKeyset
	});
	render(Keysets);
	await screen.findByText('00old');
	await press('Rotate keyset');
	expect(dialog().textContent).toContain('Ecash already out stays spendable');
	await type(/^Input fee/, '100001', dialog());
	expect(within(dialog()).getByRole('button', { name: /^Rotate/ })).toHaveProperty(
		'disabled',
		false
	);
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(rotateKeyset).not.toHaveBeenCalled();
	const fee = within(dialog()).getByLabelText(/^Input fee/);
	expect(fee.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(fee);
	expect(within(dialog()).getByText('Enter a whole number from 0 to 100,000.')).toBeTruthy();
	await type(/^Input fee/, '0', dialog());
	expect(fee.getAttribute('aria-invalid')).toBeNull();
	await submit();
	await waitFor(() => expect(notice.text).toContain('00new'));
	expect(sent(rotateKeyset)).toMatchObject({
		expectedActiveKeysetId: '00old',
		inputFee: { case: 'zero' },
		unit: { case: 'sat' },
		proof: PASSKEY_PROOF
	});
});

test('turning minting off changes only minting, after a passkey', async () => {
	const { get } = passkey();
	const setControls = vi.fn(() => ({}));
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({ limits: { liabilitiesMaxSatoshis: 500_000n } }),
		setControls
	});
	render(Controls);
	expect(await screen.findByText('500,000 sat')).toBeTruthy();
	await press('Turn off minting');
	await screen.findByRole('dialog');
	expect(dialog().textContent).toContain('refuses every new mint quote');
	await submit();
	await waitFor(() => expect(notice.text).toBe('Minting is off.'));
	expect(get).toHaveBeenCalledOnce();
	expect(sent(setControls)).toMatchObject({
		mintDisabled: true,
		motdUpdate: { case: 'keep' },
		proof: PASSKEY_PROOF
	});
	expect(sent(setControls)).not.toHaveProperty('meltDisabled', expect.anything());
});

test('an in-flight controls refresh does not invert a pending toggle confirmation', async () => {
	passkey();
	const refreshed = Promise.withResolvers<{ mintDisabled: boolean; meltDisabled: boolean }>();
	const getControls = vi
		.fn()
		.mockResolvedValueOnce({ mintDisabled: false, meltDisabled: false })
		.mockReturnValueOnce(refreshed.promise)
		.mockResolvedValueOnce({ mintDisabled: true, meltDisabled: false });
	const setControls = vi.fn(() => ({}));
	await signedIn(['GetControls', 'SetControls'], { getControls, setControls });

	render(Controls);
	await screen.findByRole('button', { name: 'Turn off minting' });

	await press('Refresh');
	await waitFor(() => expect(getControls).toHaveBeenCalledTimes(2));

	await press('Turn off minting');
	await screen.findByRole('dialog');
	expect(within(dialog()).getByRole('heading', { name: 'Turn minting off?' })).toBeTruthy();

	refreshed.resolve({ mintDisabled: true, meltDisabled: false });
	await screen.findByText('Off');

	expect(within(dialog()).getByRole('heading', { name: 'Turn minting off?' })).toBeTruthy();
	expect(
		within(dialog()).getByRole('button', { name: 'Turn minting off with passkey' })
	).toBeTruthy();

	await submit();
	await waitFor(() => expect(notice.text).toBe('Minting is off.'));
	expect(sent(setControls)).toMatchObject({
		mintDisabled: true,
		motdUpdate: { case: 'keep' },
		proof: PASSKEY_PROOF
	});
	expect(sent(setControls)).not.toHaveProperty('meltDisabled', expect.anything());
});

test('an admin who cannot change controls sees no switches', async () => {
	await signedIn(['GetControls'], { getControls: () => ({ motd: 'Hello' }) });
	render(Controls);
	expect(await screen.findByText('Hello')).toBeTruthy();
	expect(screen.getByText('Override')).toBeTruthy();
	expect(screen.getAllByRole('button').map((button) => button.textContent?.trim())).toEqual([
		'Refresh'
	]);
});

test('setting a message counts UTF-8 bytes and reports invalid input inline', async () => {
	const { get } = passkey();
	const setControls = vi.fn(() => ({}));
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({}),
		setControls
	});
	render(Controls);
	await screen.findByText(/No message is set here/);
	await press('Set a message');
	expect(within(dialog()).getByText('0 / 1,024 bytes')).toBeTruthy();
	const field = within(dialog()).getByLabelText('Message');
	expect(field.getAttribute('maxlength')).toBeNull();
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(setControls).not.toHaveBeenCalled();
	expect(field.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(field);
	expect(within(dialog()).getByText('Enter a message to show wallets.')).toBeTruthy();
	await type('Message', '😀'.repeat(257), dialog());
	expect(within(dialog()).getByText('1,028 / 1,024 bytes')).toBeTruthy();
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(setControls).not.toHaveBeenCalled();
	expect(field.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(field);
	expect(within(dialog()).getByText('Keep the message within 1,024 bytes.')).toBeTruthy();
	const longest = '😀'.repeat(256);
	await type('Message', ` ${longest}\n`, dialog());
	expect(descriptionOf(field)).toEqual(['1,024 / 1,024 bytes']);
	await submit();
	await waitFor(() => expect(notice.text).toBe('The message is set.'));
	expect(sent(setControls)).toMatchObject({
		motdUpdate: { case: 'set', value: longest },
		proof: PASSKEY_PROOF
	});
});

test('controls shows the startup MINT_MOTD with its source and no clear button', async () => {
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({
			effectiveMotd: 'Scheduled maintenance',
			configuredMotd: { case: 'configuredMotdText', value: 'Scheduled maintenance' }
		})
	});
	render(Controls);
	expect(await screen.findByText('Scheduled maintenance')).toBeTruthy();
	expect(screen.getByText('From MINT_MOTD')).toBeTruthy();
	expect(screen.getByText(/overrides it without redeploying/)).toBeTruthy();
	expect(screen.getByRole('button', { name: 'Set a message' })).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Clear message' })).toBeNull();
});

test('controls shows the empty message state when no MOTD is active', async () => {
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({ configuredMotd: { case: 'configuredMotdUnset', value: {} } })
	});
	render(Controls);
	expect(await screen.findByText('No message is shown to wallets.')).toBeTruthy();
	expect(screen.queryByText('Override')).toBeNull();
	expect(screen.queryByText('From MINT_MOTD')).toBeNull();
	expect(screen.getByRole('button', { name: 'Set a message' })).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Clear message' })).toBeNull();
});

test('clearing an override previews configured MINT_MOTD and refreshes to it', async () => {
	passkey();
	let override: string | undefined = 'Paused now';
	const setControls = vi.fn(() => {
		override = undefined;
		return {};
	});
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({
			motd: override,
			effectiveMotd: override ?? 'Scheduled maintenance',
			configuredMotd: { case: 'configuredMotdText', value: 'Scheduled maintenance' }
		}),
		setControls
	});
	render(Controls);
	expect(await screen.findByText('Paused now')).toBeTruthy();
	expect(screen.getByText('Override')).toBeTruthy();
	await press('Clear message');
	expect(dialog().textContent).toContain('will see MINT_MOTD instead');
	expect(dialog().textContent).toContain('Scheduled maintenance');
	await submit();
	await waitFor(() => expect(notice.text).toBe('The message is cleared.'));
	expect(sent(setControls)).toMatchObject({
		motdUpdate: { case: 'clear' },
		proof: PASSKEY_PROOF
	});
	expect(await screen.findByText('From MINT_MOTD')).toBeTruthy();
	expect(screen.getByText('Scheduled maintenance')).toBeTruthy();
});

test('clearing an override without MINT_MOTD states wallets will see no message', async () => {
	passkey();
	let override: string | undefined = 'Paused now';
	const setControls = vi.fn(() => {
		override = undefined;
		return {};
	});
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({
			motd: override,
			effectiveMotd: override,
			configuredMotd: { case: 'configuredMotdUnset', value: {} }
		}),
		setControls
	});
	render(Controls);
	expect(await screen.findByText('Paused now')).toBeTruthy();
	await press('Clear message');
	expect(dialog().textContent?.replace(/\s+/g, ' ')).toContain(
		'No MINT_MOTD is set, so wallets will see no message.'
	);
	await submit();
	await waitFor(() => expect(notice.text).toBe('The message is cleared.'));
	expect(await screen.findByText('No message is shown to wallets.')).toBeTruthy();
});

test.each([
	['without the effective message', { motd: 'Legacy pause' }],
	['without the configured message', { motd: 'Legacy pause', effectiveMotd: 'Legacy pause' }]
])('clearing an override on an older server %s does not guess the fallback', async (_, answer) => {
	await signedIn(['GetControls', 'SetControls'], { getControls: () => answer });
	render(Controls);
	expect(await screen.findByText('Legacy pause')).toBeTruthy();
	expect(screen.getByText('Override')).toBeTruthy();
	await press('Clear message');
	const told = dialog().textContent?.replace(/\s+/g, ' ');
	expect(told).toContain('They see MINT_MOTD instead, if the mint has one.');
	expect(told).not.toContain('No MINT_MOTD is set');
});

test('an older server that reports no message is not told as showing none', async () => {
	await signedIn(['GetControls'], { getControls: () => ({}) });
	render(Controls);
	expect(await screen.findByText(/No message is set here\./)).toBeTruthy();
	expect(screen.queryByText('No message is shown to wallets.')).toBeNull();
});

test('a cron is switched off only after a confirmation', async () => {
	const setCronEnabled = vi.fn(() => ({}));
	await signedIn(['ListCrons', 'SetCronEnabled'], {
		listCrons: () => ({
			enabledByDefault: true,
			crons: [
				{
					key: 'check-solvency',
					switch: { case: 'neverChanged', value: {} },
					latestRun: { outcome: CronRunOutcome.FAILURE, error: 'for ada@example.com' }
				}
			]
		}),
		setCronEnabled
	});
	render(Crons);
	expect(await screen.findByText('for a***@example.com')).toBeTruthy();
	await press('Turn off check-solvency');
	expect(setCronEnabled).not.toHaveBeenCalled();
	await submit();
	await waitFor(() => expect(notice.text).toBe('check-solvency is off.'));
	expect(sent(setCronEnabled)).toMatchObject({ key: 'check-solvency', switch: { case: 'off' } });
});

const DEAD = {
	id: 4n,
	address: 'melt.pay',
	lastError: 'no route',
	attempts: 9,
	revivals: 1,
	payload: JSON.stringify({ quote_digest_hex: 'ab', preimage: 'topsecret' })
};

test('a dead message hides its secrets and is revived on confirmation', async () => {
	const reviveMessage = vi.fn(() => ({}));
	await signedIn(['ListDeadMessages', 'ReviveMessage'], {
		listDeadMessages: () => ({ messages: [DEAD] }),
		reviveMessage
	});
	const { container } = render(Messages);
	await screen.findByText('no route');
	expect(container.textContent).not.toContain('topsecret');
	expect(screen.queryByRole('button', { name: /^Dismiss/ })).toBeNull();
	await press('Revive message 4');
	expect(dialog().textContent).toContain('can send its Lightning payment again');
	await submit();
	await waitFor(() => expect(reviveMessage).toHaveBeenCalledOnce());
});

test('dismissing a message needs a reason', async () => {
	const dismissMessage = vi.fn(() => ({}));
	await signedIn(['ListDeadMessages', 'DismissMessage'], {
		listDeadMessages: () => ({ messages: [DEAD] }),
		dismissMessage
	});
	render(Messages);
	await screen.findByText('no route');
	await press('Dismiss message 4');
	await submit();
	expect(dismissMessage).not.toHaveBeenCalled();
	const reason = within(dialog()).getByLabelText(/^Reason/);
	expect(reason.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(reason);
	expect(within(dialog()).getByText('Enter a reason for the admin log.')).toBeTruthy();
	await type(/^Reason/, 'stale', dialog());
	expect(reason.getAttribute('aria-invalid')).toBeNull();
	await submit();
	await waitFor(() => expect(dismissMessage).toHaveBeenCalledOnce());
	expect(sent(dismissMessage)).toMatchObject({ id: 4n, reason: 'stale' });
});

test('the logs are searched by method, admin, result and time, with emails masked', async () => {
	const listAdminLogs = vi.fn((request: { before?: bigint }) =>
		request.before === undefined
			? { logs: [{ id: 5n, method: methodPath('SignOut'), responseCode: 0 }], nextBefore: 5n }
			: { logs: [{ id: 4n, method: methodPath('RotateKeyset'), responseCode: 9 }] }
	);
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await screen.findByText('OK');
	await choose('Method', 'RotateKeyset');
	await type('Admin ID', ` ${OTHER} `);
	await choose('Result', 'failed');
	await type('From (UTC)', '2026-12-01T00:00');
	await tick('Only changes, not reads');
	await press('Search');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
	expect(sent(listAdminLogs, 1)).toMatchObject({
		methods: [methodPath('RotateKeyset')],
		adminPublicId: OTHER,
		mutationsOnly: false,
		redactPersonalData: true,
		from: at('2026-12-01T00:00:00Z'),
		order: { direction: { case: 'desc' } }
	});
	expect(sent(listAdminLogs, 1)).toHaveProperty(
		'responseCodes',
		Array.from({ length: 16 }, (_, index) => index + 1)
	);
	await waitFor(() =>
		expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', false)
	);
	await press('Load more');
	expect(await screen.findByText('Failed Precondition')).toBeTruthy();
	expect(sent(listAdminLogs, 2)).toMatchObject({ before: 5n, adminPublicId: OTHER });
});

const ADMINS: readonly Method[] = [
	'ListAdmins',
	'ListPermissions',
	'GrantPermission',
	'RevokePermission'
];

test('a permission is granted with a passkey and an end', async () => {
	const { get } = passkey();
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	const grantPermission = vi.fn(() => ({}));
	await signedIn(ADMINS, {
		listAdmins: ({ redactPersonalData }) => ({
			admins: [{ publicId: OTHER, email: redactPersonalData ? 'b***@example.com' : 'bad' }]
		}),
		listPermissions: () => ({
			permissions: [{ method: methodPath('ListKeysets'), granter: { case: 'host', value: {} } }]
		}),
		grantPermission
	});
	render(Admins);
	expect(await screen.findByText('b***@example.com')).toBeTruthy();
	await press('Grant a permission');
	const offered = within(dialog()).getByLabelText('Permission') as HTMLSelectElement;
	expect([...offered.options].map(({ value }) => value)).not.toContain('ListKeysets');
	await tick('End it at a set time', dialog());
	await type('Ends at (UTC)', '', dialog());
	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(grantPermission).not.toHaveBeenCalled();
	expect(offered.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(offered);
	expect(within(dialog()).getByText('Pick a permission to grant.')).toBeTruthy();
	const until = within(dialog()).getByLabelText('Ends at (UTC)');
	expect(until.getAttribute('aria-invalid')).toBe('true');
	expect(within(dialog()).getByText('Enter when the permission ends in UTC.')).toBeTruthy();
	await choose('Permission', 'GetSolvency', dialog());
	const tomorrow = new Date(Date.now() + 24 * 60 * 60 * 1000).toISOString().slice(0, 16);
	await type('Ends at (UTC)', tomorrow, dialog());
	await submit();
	await waitFor(() => expect(notice.text).toBe('GetSolvency is granted.'));
	expect(sent(grantPermission)).toMatchObject({
		publicId: OTHER,
		method: methodPath('GetSolvency'),
		expiry: { case: 'expiresAt', value: at(`${tomorrow}:00Z`) },
		proof: PASSKEY_PROOF
	});
});

test('a permission is revoked with a passkey', async () => {
	passkey();
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	const listPermissions = vi.fn(({ status }) =>
		status?.kind.case === 'live'
			? { permissions: [{ method: methodPath('SetControls') }] }
			: { permissions: [] }
	);
	const revokePermission = vi.fn(() => ({}));
	await signedIn(ADMINS, {
		listAdmins: () => ({}),
		listPermissions,
		revokePermission
	});
	render(Admins);
	await screen.findByText('SetControls');
	expect(listPermissions).toHaveBeenCalledTimes(1);
	expect(sent(listPermissions, 0)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'live' } }
	});
	await press('Revoke SetControls');
	expect(dialog().textContent).toContain('loses this at once');
	await submit();
	await waitFor(() => expect(revokePermission).toHaveBeenCalledOnce());
	await waitFor(() => expect(listPermissions).toHaveBeenCalledTimes(2));
	expect(sent(listPermissions, 1)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'live' } }
	});
	expect(sent(revokePermission)).toMatchObject({
		publicId: OTHER,
		method: methodPath('SetControls'),
		proof: PASSKEY_PROOF
	});
});

test('a retired permission is a past one that nobody can revoke', async () => {
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	const listPermissions = vi.fn(({ status }) =>
		status?.kind.case === 'past'
			? {
					permissions: [
						{ method: '/serialmint.admin.v1.AdminService/ResolvePendingMelt', retired: true }
					]
				}
			: { permissions: [] }
	);
	await signedIn(ADMINS, {
		listAdmins: () => ({ admins: [{ publicId: OTHER }] }),
		listPermissions
	});
	render(Admins);
	const summary = await screen.findByText('Past permissions');
	expect(listPermissions).toHaveBeenCalledTimes(1);
	expect(sent(listPermissions, 0)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'live' } }
	});
	await fireEvent.click(summary);
	expect(await screen.findByText('ResolvePendingMelt')).toBeTruthy();
	expect(screen.getByText('Retired')).toBeTruthy();
	expect(screen.queryByRole('button', { name: /^Revoke/ })).toBeNull();
	expect(listPermissions).toHaveBeenCalledTimes(2);
	expect(sent(listPermissions, 1)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'past' } }
	});
});

test('past permissions lazy-load, page with Load more, and refresh when open', async () => {
	passkey();
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	let revoked = false;
	const listPermissions = vi.fn(({ after, status }) => {
		if (status?.kind.case === 'live') {
			return {
				permissions: revoked ? [] : [{ method: methodPath('SetControls') }]
			};
		}
		if (after === undefined) {
			return {
				permissions: [
					{
						method: methodPath('ListKeysets'),
						revocation: { at: at('2026-12-01T00:00:00Z'), by: ME }
					},
					...(revoked
						? [
								{
									method: methodPath('SetControls'),
									revocation: { at: at('2026-12-02T00:00:00Z'), by: ME }
								}
							]
						: [])
				],
				nextAfter: 10n
			};
		}
		return {
			permissions: [
				{
					method: methodPath('ListCrons'),
					granter: {
						case: 'grantedBy' as const,
						value: {
							by: ME,
							expiry: { case: 'expiresAt' as const, value: at('2026-11-01T00:00:00Z') }
						}
					}
				}
			]
		};
	});
	const revokePermission = vi.fn(() => {
		revoked = true;
		return {};
	});
	await signedIn(ADMINS, {
		listAdmins: () => ({ admins: [{ publicId: OTHER }] }),
		listPermissions,
		revokePermission
	});
	render(Admins);
	await screen.findByText('SetControls');
	expect(listPermissions).toHaveBeenCalledTimes(1);

	await fireEvent.click(screen.getByText('Past permissions'));
	expect(await screen.findByText('ListKeysets')).toBeTruthy();
	expect(listPermissions).toHaveBeenCalledTimes(2);
	expect(sent(listPermissions, 1)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'past' } }
	});
	expect((sent(listPermissions, 1) as { after?: bigint }).after).toBeUndefined();

	await press('Load more');
	expect(await screen.findByText('ListCrons')).toBeTruthy();
	expect(screen.getByText('Expired')).toBeTruthy();
	expect(listPermissions).toHaveBeenCalledTimes(3);
	expect(sent(listPermissions, 2)).toMatchObject({
		publicId: OTHER,
		after: 10n,
		status: { kind: { case: 'past' } }
	});

	await press('Revoke SetControls');
	await submit();
	await waitFor(() => expect(listPermissions).toHaveBeenCalledTimes(5));
	expect(sent(listPermissions, 3)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'live' } }
	});
	expect(sent(listPermissions, 4)).toMatchObject({
		publicId: OTHER,
		status: { kind: { case: 'past' } }
	});
	expect((sent(listPermissions, 4) as { after?: bigint }).after).toBeUndefined();
});

test('past permissions retry on reopen after a failed refresh of stale data', async () => {
	passkey();
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	let revoked = false;
	let failNextPast = false;
	const listPermissions = vi.fn(({ status }) => {
		if (status?.kind.case === 'live') {
			return {
				permissions: revoked ? [] : [{ method: methodPath('SetControls') }]
			};
		}
		if (failNextPast) {
			failNextPast = false;
			throw new Error('temporary failure');
		}
		return {
			permissions: [
				{
					method: methodPath('ListKeysets'),
					revocation: { at: at('2026-12-01T00:00:00Z'), by: ME }
				},
				...(revoked
					? [
							{
								method: methodPath('SetControls'),
								revocation: { at: at('2026-12-02T00:00:00Z'), by: ME }
							}
						]
					: [])
			]
		};
	});
	const revokePermission = vi.fn(() => {
		revoked = true;
		failNextPast = true;
		return {};
	});
	await signedIn(ADMINS, {
		listAdmins: () => ({ admins: [{ publicId: OTHER }] }),
		listPermissions,
		revokePermission
	});
	render(Admins);
	await screen.findByText('SetControls');

	const summary = screen.getByText('Past permissions');
	await fireEvent.click(summary);
	expect(await screen.findByText('ListKeysets')).toBeTruthy();

	await fireEvent.click(summary);
	await press('Revoke SetControls');
	await submit();
	await waitFor(() => expect(listPermissions).toHaveBeenCalledTimes(3));

	await fireEvent.click(summary);
	expect(await screen.findByText(/Could not load past permissions/)).toBeTruthy();

	await fireEvent.click(summary);
	await fireEvent.click(summary);
	expect(await screen.findByText('SetControls')).toBeTruthy();
	expect(listPermissions).toHaveBeenCalledTimes(5);
});

test('Admins background refresh after NO_ACTIVE_ADMIN preserves the error alert', async () => {
	passkey();
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	const listAdmins = vi
		.fn()
		.mockResolvedValueOnce({ admins: [{ publicId: OTHER }] })
		.mockResolvedValueOnce({
			admins: [{ publicId: OTHER, deactivatedAt: at('2026-12-03T00:00:00Z') }]
		});
	const announce = vi.spyOn(notice, 'announce');
	await signedIn(ADMINS, {
		listAdmins,
		listPermissions: () => ({ permissions: [{ method: methodPath('SetControls') }] }),
		revokePermission: () => {
			throw refusal('NO_ACTIVE_ADMIN', 'not active', Code.NotFound);
		}
	});
	render(Admins);
	await screen.findByText('SetControls');

	await press('Revoke SetControls');
	await submit();
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));

	expect(notice.spoken).toEqual({
		tone: 'bad',
		text: 'That admin account is not active. Reload Admins to check its status.'
	});
	expect(announce).not.toHaveBeenCalled();
});

test('live permissions page through nextAfter instead of silently truncating', async () => {
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	const listPermissions = vi.fn(({ after, status }) => {
		if (status?.kind.case !== 'live') return { permissions: [] };
		if (after === undefined) {
			return {
				permissions: [{ method: methodPath('SetControls') }],
				nextAfter: 42n
			};
		}
		return {
			permissions: [{ method: methodPath('ListKeysets') }]
		};
	});
	await signedIn(ADMINS, {
		listAdmins: () => ({ admins: [{ publicId: OTHER }] }),
		listPermissions
	});
	render(Admins);
	expect(await screen.findByText('SetControls')).toBeTruthy();
	expect(await screen.findByText('ListKeysets')).toBeTruthy();
	expect(listPermissions).toHaveBeenCalledTimes(2);
	expect(sent(listPermissions, 1)).toMatchObject({
		publicId: OTHER,
		after: 42n,
		status: { kind: { case: 'live' } }
	});
});

test('admins cannot change their own permissions', async () => {
	place.url = new URL(`http://localhost/admins?admin=${ME}`);
	await signedIn(ADMINS, {
		listAdmins: () => ({}),
		listPermissions: () => ({ permissions: [{ method: methodPath('SetControls') }] })
	});
	render(Admins);
	await screen.findByText('SetControls');
	expect(screen.getByText(/Only another admin can change them/)).toBeTruthy();
	expect(screen.queryByRole('button', { name: /Grant|Revoke/ })).toBeNull();
});

const MCP_TOKEN = 'serialmint_mcp_shown-once';

const ACTIVE = { case: 'active', value: {} } as const;
const EXPIRED = { case: 'expired', value: {} } as const;
const REVOKED = {
	case: 'revoked',
	value: { at: at('2026-12-02T03:04:05Z'), by: OTHER }
} as const;

function mcpToken(name: string, state: typeof ACTIVE | typeof EXPIRED | typeof REVOKED) {
	return {
		publicId: `id-of-${name}`,
		name,
		createdAt: at('2026-12-01T00:00:00Z'),
		createdBy: state === ACTIVE ? ME : OTHER,
		expiresAt: at('2026-12-20T00:00:00Z'),
		state
	};
}

test('an MCP token is created with a passkey and shown once', async () => {
	const { get } = passkey();
	const createMcpToken = vi.fn(() => ({ publicId: 'id-of-laptop', token: MCP_TOKEN }));
	const listMcpTokens = vi.fn(() => ({ tokens: [mcpToken('laptop', ACTIVE)] }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], { listMcpTokens, createMcpToken });
	const { container } = render(McpTokens);
	await screen.findByText('Active');
	await press('Create a token');
	const name = within(dialog()).getByLabelText('Name');
	const until = within(dialog()).getByLabelText('Ends at (UTC)');
	await type('Ends at (UTC)', '', dialog());
	await submit();
	expect(document.activeElement).toBe(name);
	expect(descriptionOf(name)[0]).toBe('Enter a name for this token.');
	expect(descriptionOf(until)[0]).toBe('Enter when the token ends in UTC.');
	expect(descriptionOf(until)[1]).toContain('At most 30 days from now.');
	const target = new Date(Date.now() + 2 * 24 * 60 * 60_000);
	target.setUTCSeconds(0, 0);
	const localTarget = target.toISOString().slice(0, 16);
	await type('Ends at (UTC)', localTarget, dialog());
	expect(until.getAttribute('aria-invalid')).toBeNull();
	for (const bad of [' laptop', '-laptop', 'lap/top', 'läptop', 'a'.repeat(65)]) {
		await type('Name', bad, dialog());
		await submit();
		expect(descriptionOf(name)[0], bad).toMatch(/^Start with a letter or digit/);
	}
	expect(get).not.toHaveBeenCalled();
	expect(createMcpToken).not.toHaveBeenCalled();
	await type('Name', 'laptop', dialog());
	await submit();
	expect(await screen.findByText(MCP_TOKEN)).toBeTruthy();
	expect(sent(createMcpToken)).toMatchObject({
		name: 'laptop',
		expiresAt: at(target.toISOString()),
		proof: PASSKEY_PROOF
	});
	await waitFor(() => expect(listMcpTokens).toHaveBeenCalledTimes(2));
	expect(notice.text ?? '').not.toContain(MCP_TOKEN);
	const another = screen.getByRole<HTMLButtonElement>('button', { name: 'Create a token' });
	expect(another.disabled).toBe(true);
	await press('I saved it');
	expect(another.disabled).toBe(false);
	expect(container.textContent).not.toContain(MCP_TOKEN);
	expect(JSON.stringify({ ...sessionStorage, ...localStorage })).not.toContain(MCP_TOKEN);
	expect(screen.queryByRole('button', { name: /^Revoke/ })).toBeNull();
});

test('an MCP token that is not revoked yet can be revoked', async () => {
	const revokeMcpToken = vi.fn(() => ({}));
	await signedIn(['ListMcpTokens', 'RevokeMcpToken'], {
		listMcpTokens: ({ after }) =>
			after === undefined
				? { tokens: [mcpToken('one', ACTIVE), mcpToken('two', EXPIRED)], nextAfter: 'two' }
				: { tokens: [mcpToken('three', REVOKED)] },
		revokeMcpToken
	});
	render(McpTokens);
	await screen.findByText('Expired');
	expect(screen.getAllByText('You')).toHaveLength(1);
	expect(screen.queryByRole('button', { name: 'Create a token' })).toBeNull();
	await press('Load more');
	expect((await screen.findByText(/^2026-12-02 03:04:05 UTC by/)).textContent).toContain('b…b');
	expect(screen.queryByRole('button', { name: 'Revoke three' })).toBeNull();
	expect(screen.getByRole('button', { name: 'Revoke one' })).toBeTruthy();
	await press('Revoke two');
	expect(dialog().textContent).toContain("can't be undone");
	expect(revokeMcpToken).not.toHaveBeenCalled();
	await submit();
	await waitFor(() => expect(notice.text).toBe('two is revoked.'));
	expect(sent(revokeMcpToken)).toMatchObject({ publicId: 'id-of-two' });
});

test('the first passkey is added with the password', async () => {
	const { get, make } = passkey();
	const finishAddPasskey = vi.fn(() => ({}));
	await signedIn([], {
		listPasskeys: () => ({}),
		beginAddPasskey: () => ({ relyingPartyId: 'localhost', userName: 'ada' }),
		finishAddPasskey
	});
	render(Account);
	await screen.findByText('You have no passkey yet.');
	await press('Add a passkey');
	await submit();
	expect(finishAddPasskey).not.toHaveBeenCalled();
	const name = within(dialog()).getByLabelText(/^Name/);
	const password = within(dialog()).getByLabelText('Current password');
	expect(name.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(name);
	expect(within(dialog()).getByText('Enter a name for this passkey.')).toBeTruthy();
	expect(password.getAttribute('aria-invalid')).toBe('true');
	expect(within(dialog()).getByText('Enter your current password.')).toBeTruthy();
	await type(/^Name/, ' laptop ', dialog());
	await type('Current password', 'secret', dialog());
	await submit();
	await waitFor(() => expect(finishAddPasskey).toHaveBeenCalledOnce());
	expect(get).not.toHaveBeenCalled();
	expect(make).toHaveBeenCalledOnce();
	expect(sent(finishAddPasskey)).toMatchObject({
		name: 'laptop',
		proof: {
			by: { case: 'password', value: { password: 'secret', secondFactor: { case: 'none' } } }
		}
	});
});

test('removing the last passkey warns about what it costs', async () => {
	passkey();
	const removePasskey = vi.fn(() => ({}));
	await signedIn([], {
		listPasskeys: () => ({ passkeys: [{ name: 'laptop', credentialId: new Uint8Array([1]) }] }),
		removePasskey
	});
	render(Account);
	await screen.findByText('laptop');
	await press('Remove passkey laptop');
	expect(dialog().textContent).toContain('It is your last one');
	await submit();
	await waitFor(() => expect(removePasskey).toHaveBeenCalledOnce());
});

const ENROLMENT = { otpauthUri: 'otpauth://totp/serialmint:ada?secret=JBSWY3DP' };
const RECOVERY = { recoveryCodes: ['aaaa-bbbb', 'cccc-dddd'] };

async function totpCard(): Promise<HTMLElement> {
	const heading = await screen.findByRole('heading', { name: 'Authenticator app' });
	const card = heading.closest('section');
	if (card === null) throw new Error('no authenticator card');
	return card;
}

async function turnOnTotp(card: HTMLElement) {
	await press('Set up an authenticator app', card);
	expect(await within(card).findByText('JBSWY3DP')).toBeTruthy();
	await type('Current password', 'secret', card);
	await type('Code from the app', '123 456', card);
	await submit(card);
	expect(await within(card).findByText('aaaa-bbbb')).toBeTruthy();
}

test('an authenticator app shows its key, then the recovery codes once', async () => {
	let totpOn = false;
	const confirmTotp = vi.fn(() => {
		totpOn = true;
		return RECOVERY;
	});
	await signedIn([], {
		listPasskeys: () => ({}),
		whoAmI: () => ({ publicId: ME, totpOn }),
		enrolTotp: () => ENROLMENT,
		confirmTotp
	});
	render(Account);
	const card = await totpCard();
	await turnOnTotp(card);
	expect(sent(confirmTotp)).toMatchObject({ password: 'secret', totpCode: '123456' });
	expect(card.textContent).not.toContain('JBSWY3DP');
	expect(cancels('leave')).toBe(true);
	await press('I saved them', card);
	expect(card.textContent).not.toContain('aaaa-bbbb');
	expect(cancels('leave')).toBe(false);
	expect(
		await within(card).findByRole('button', { name: 'Remove authenticator app' })
	).toBeTruthy();
});

test('the setup key can be copied', async () => {
	const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
	await signedIn([], { listPasskeys: () => ({}), enrolTotp: () => ENROLMENT });
	render(Account);
	const card = await totpCard();
	await press('Set up an authenticator app', card);
	await within(card).findByText('JBSWY3DP');
	await press('Copy setup key', card);
	expect(writeText).toHaveBeenCalledExactlyOnceWith('JBSWY3DP');
});

test('a refresh error after TOTP turns on keeps the recovery codes and the status', async () => {
	vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
	let down = false;
	await signedIn([], {
		listPasskeys: () => ({}),
		whoAmI: () => (down ? unavailable() : { publicId: ME, totpOn: false }),
		enrolTotp: () => ENROLMENT,
		confirmTotp: () => {
			down = true;
			return RECOVERY;
		}
	});
	render(Account);
	const card = await totpCard();
	await turnOnTotp(card);
	expect(within(card).getByText('On')).toBeTruthy();
	const alert = await within(card).findByRole('alert');
	expect(alert.textContent).toContain('Your authenticator app is on. Save your recovery codes');
	expect(alert.textContent).toContain('LND is down');
	await press('Copy all', card);
	await within(card).findByRole('button', { name: 'Copied' });
	expect(within(card).getByRole('alert')).toBe(alert);
	await press('I saved them', card);
	expect(within(card).queryByRole('alert')).toBeNull();
	expect(
		await within(card).findByRole('button', { name: 'Remove authenticator app' })
	).toBeTruthy();
});

test('a refresh error after the codes are saved does not ask to save them', async () => {
	let fail = () => {};
	let down = false;
	await signedIn([], {
		listPasskeys: () => ({}),
		whoAmI: async () => {
			if (!down) return { publicId: ME, totpOn: false };
			await new Promise<void>((resolve) => (fail = resolve));
			return unavailable();
		},
		enrolTotp: () => ENROLMENT,
		confirmTotp: () => {
			down = true;
			return RECOVERY;
		}
	});
	render(Account);
	const card = await totpCard();
	await turnOnTotp(card);
	await press('I saved them', card);
	fail();
	const alert = await within(card).findByRole('alert');
	expect(alert.textContent).toContain('Your authenticator app is on. The admin API');
});

test('a refresh error after TOTP is removed still shows it as off', async () => {
	passkey();
	let down = false;
	await signedIn([], {
		listPasskeys: () => ({}),
		whoAmI: () => (down ? unavailable() : { publicId: ME, totpOn: true }),
		removeTotp: () => {
			down = true;
			return {};
		}
	});
	render(Account);
	const card = await totpCard();
	await press('Remove authenticator app', card);
	await submit();
	await waitFor(() => expect(notice.text).toBe('The authenticator app is removed.'));
	expect(within(card).getByText('Off')).toBeTruthy();
	expect(within(card).queryByRole('button', { name: 'Remove authenticator app' })).toBeNull();
});

test('the dashboard puts what is owed next to what is held and the cap', async () => {
	await signedIn(['GetSolvency', 'GetActivity'], {
		getSolvency: () => ({
			totalOutstandingSatoshis: 90_000n,
			paidUnmintedSatoshis: 5_000n,
			totalLiabilitiesSatoshis: 95_000n,
			liabilitiesMaxSatoshis: 100_000n,
			payingAccount: { case: 'payingAccountSatoshis', value: 120_000n },
			evaluation: { totalReservesSatoshis: 150_000n, solvent: true }
		}),
		getActivity: () => ({
			days: [
				{ start: at('2026-12-22T00:00:00Z'), mints: 2n, mintedSatoshis: 800n },
				{ start: at('2026-12-23T00:00:00Z'), melts: 1n, meltedSatoshis: 300n }
			],
			errors: { failedCronRuns: 3n }
		})
	});
	render(Dashboard);
	expect(await screen.findByText('Solvent')).toBeTruthy();
	expect(screen.getByText('120,000 sat')).toBeTruthy();
	expect(screen.getByText('Nearly full')).toBeTruthy();
	expect(screen.getByRole('meter').getAttribute('aria-valuenow')).toBe('95');
	expect(await screen.findByText(/800 sat minted and/)).toBeTruthy();
	expect(screen.getByRole('img', { name: 'Minted, sat per UTC day' })).toBeTruthy();
});
