import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { afterEach, expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';
import Frame from '#lib/components/Frame.svelte';
import { notice } from '#lib/state/notice.svelte.ts';
import { session } from '#lib/state/session.svelte.ts';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import { at, ME, passkey, sent, signedIn } from './backend.ts';
import { cancels } from './navigation.ts';
import { dialog, press, submit, type } from './page.ts';

const NOW = new Date('2026-12-26T08:45:00Z');
const MCP_TOKEN = `serialmint_mcp_${'9'.repeat(32)}`;
const children = createRawSnippet(() => ({ render: () => '<p>Inside</p>' }));

function descriptionOf(control: HTMLElement): string[] {
	const ids = control.getAttribute('aria-describedby')?.split(' ') ?? [];
	return ids.map((id) => document.getElementById(id)?.textContent ?? `nothing has the ID ${id}`);
}

afterEach(() => {
	vi.useRealTimers();
});

async function openCreateDialog(
	createMcpToken = vi.fn(() => ({ publicId: 'id-1', token: MCP_TOKEN }))
) {
	const { get } = passkey();
	const listMcpTokens = vi.fn(() => ({ tokens: [] }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], { listMcpTokens, createMcpToken });
	render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');
	await press('Create a token');
	return { get, createMcpToken, listMcpTokens };
}

test('create dialog prefills 7 days, shows live UTC clock, and supports presets', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	await openCreateDialog();

	const modal = dialog();
	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	expect(until.value).toBe('2027-01-02T08:45');
	expect(until.min).toBe('2026-12-26T08:46');
	expect(until.max).toBe('2027-01-25T08:45');
	expect(modal.textContent).toContain('Times are in UTC · Now: 2026-12-26 08:45 UTC');

	const oneDay = within(modal).getByRole('button', { name: '1 day' });
	const sevenDays = within(modal).getByRole('button', { name: '7 days' });
	const thirtyDays = within(modal).getByRole('button', { name: '30 days' });
	expect(sevenDays.getAttribute('aria-pressed')).toBe('true');

	await fireEvent.click(oneDay);
	expect(until.value).toBe('2026-12-27T08:45');
	expect(oneDay.getAttribute('aria-pressed')).toBe('true');
	expect(sevenDays.getAttribute('aria-pressed')).toBe('false');

	await fireEvent.click(thirtyDays);
	expect(until.value).toBe('2027-01-25T08:45');
	expect(until.value <= until.max).toBe(true);
	expect(thirtyDays.getAttribute('aria-pressed')).toBe('true');

	await vi.advanceTimersByTimeAsync(60_000);
	expect(modal.textContent).toContain('Times are in UTC · Now: 2026-12-26 08:46 UTC');
	expect(thirtyDays.getAttribute('aria-pressed')).toBe('true');

	await type('Ends at (UTC)', '2027-01-10T08:45', modal);
	expect(oneDay.getAttribute('aria-pressed')).toBe('false');
	expect(sevenDays.getAttribute('aria-pressed')).toBe('false');
	expect(thirtyDays.getAttribute('aria-pressed')).toBe('false');
});

test('out-of-range expiry shows alert and blocks passkeyProof before submission', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	const { get, createMcpToken } = await openCreateDialog();

	const modal = dialog();
	const until = within(modal).getByLabelText<HTMLInputElement>('Ends at (UTC)');
	await type('Name', 'laptop', modal);

	await type('Ends at (UTC)', '2026-12-26T08:45', modal);
	const pastAlert = within(modal).getByRole('alert');
	expect(pastAlert.className).toContain('banner bad small');
	expect(pastAlert.textContent).toContain('Pick a UTC time after now.');
	expect(until.getAttribute('aria-invalid')).toBe('true');
	expect(descriptionOf(until)[0]).toBe('Pick a UTC time after now.');
	expect(descriptionOf(until)[1]).toContain('Times are in UTC');

	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(createMcpToken).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(until);

	await type('Ends at (UTC)', '2027-01-25T08:46', modal);
	const maxAlert = within(modal).getByRole('alert');
	expect(maxAlert.className).toContain('banner bad small');
	expect(maxAlert.textContent).toContain('at most 30 days (720 hours)');

	await submit(modal);
	expect(get).not.toHaveBeenCalled();
	expect(createMcpToken).not.toHaveBeenCalled();

	await type('Ends at (UTC)', '2026-12-26T08:46', modal);
	expect(within(modal).queryByRole('alert')).toBeNull();
	await type('Ends at (UTC)', '2027-01-25T08:45', modal);
	expect(within(modal).queryByRole('alert')).toBeNull();

	await press('7 days', modal);
	expect(within(modal).queryByRole('alert')).toBeNull();
	await submit(modal);
	await waitFor(() => expect(createMcpToken).toHaveBeenCalledOnce());
	expect(get).toHaveBeenCalledOnce();
	expect(sent(createMcpToken)).toMatchObject({
		name: 'laptop',
		expiresAt: at('2027-01-02T08:45:00Z')
	});
});

test('reveal card shows setup config, copies placeholder, and guards navigation', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
	const confirm = vi.fn(() => false);
	vi.stubGlobal('confirm', confirm);

	await openCreateDialog();
	expect(cancels('link')).toBe(false);
	expect(cancels('leave')).toBe(false);

	await type('Name', 'laptop', dialog());
	await submit();
	await screen.findByText(MCP_TOKEN);

	expect(screen.getByText('Connect your MCP client')).toBeTruthy();
	expect(screen.getByText('POST /mcp')).toBeTruthy();
	expect(screen.getByText('Authorization: Bearer ${SERIALMINT_MCP_TOKEN}')).toBeTruthy();
	const pre = document.querySelector('pre.setup-code');
	expect(pre?.textContent).toContain('"mcpServers"');
	expect(pre?.textContent).toContain('${SERIALMINT_MCP_TOKEN}');
	expect(pre?.textContent).not.toContain(MCP_TOKEN);

	await press('Copy config');
	expect(writeText).toHaveBeenCalledOnce();
	const copied = writeText.mock.calls[0]?.[0] ?? '';
	expect(copied).toContain('"mcpServers"');
	expect(copied).toContain('${SERIALMINT_MCP_TOKEN}');
	expect(copied).not.toContain(MCP_TOKEN);
	expect(notice.spoken).toEqual({ tone: 'good', text: 'Copied MCP client config' });
	await fireEvent.blur(await screen.findByRole('button', { name: 'Copied' }));
	expect(screen.getByRole('button', { name: 'Copy config' })).toBeTruthy();

	expect(cancels('link')).toBe(true);
	expect(confirm).toHaveBeenCalledTimes(1);
	confirm.mockReturnValueOnce(true);
	expect(cancels('link')).toBe(false);
	expect(confirm).toHaveBeenCalledTimes(2);
	expect(cancels('leave')).toBe(true);
	expect(confirm).toHaveBeenCalledTimes(2);

	await press('I saved it');
	expect(cancels('link')).toBe(false);
	expect(cancels('leave')).toBe(false);
	expect(confirm).toHaveBeenCalledTimes(2);
});

test('failed config copy stays alerted on blur and clears after a retry succeeds', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	const writeText = vi.spyOn(navigator.clipboard, 'writeText');
	writeText.mockRejectedValueOnce(new Error('denied')).mockResolvedValueOnce();

	await openCreateDialog();
	await type('Name', 'laptop', dialog());
	await submit();
	await screen.findByText(MCP_TOKEN);

	await press('Copy config');
	const alert = await screen.findByRole('alert');
	expect(alert.textContent).toContain('Could not copy the client config.');
	await fireEvent.blur(screen.getByRole('button', { name: 'Copy config' }));
	expect(screen.getByRole('alert')).toBeTruthy();

	await press('Copy config');
	await screen.findByRole('button', { name: 'Copied' });
	expect(screen.queryByRole('alert')).toBeNull();
});

test('late clipboard settlement after saving does not leak into a later reveal', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	let settleFirst: (() => void) | undefined;
	const firstCopy = new Promise<void>((resolve) => {
		settleFirst = resolve;
	});
	vi.spyOn(navigator.clipboard, 'writeText').mockReturnValueOnce(firstCopy);

	const { createMcpToken } = await openCreateDialog();
	await type('Name', 'first', dialog());
	await submit();
	await screen.findByText(MCP_TOKEN);

	await press('Copy config');
	await press('I saved it');

	await press('Create a token');
	await type('Name', 'second', dialog());
	await submit();
	await waitFor(() => expect(createMcpToken).toHaveBeenCalledTimes(2));
	await screen.findByText('The token second');

	settleFirst?.();
	await Promise.resolve();
	expect(screen.getByRole('button', { name: 'Copy config' })).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull();
});

test('edits during passkey approval do not alter the validated token request', async () => {
	vi.useFakeTimers({ toFake: ['Date'] });
	vi.setSystemTime(NOW);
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
	const createMcpToken = vi.fn(() => ({ publicId: 'id-1', token: MCP_TOKEN }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], {
		listMcpTokens: () => ({ tokens: [] }),
		createMcpToken
	});
	render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');
	await press('Create a token');

	const modal = dialog();
	await type('Name', 'laptop', modal);
	await submit(modal);
	await started;
	expect(get).toHaveBeenCalledOnce();

	await type('Name', 'changed-mid-ceremony', modal);
	await type('Ends at (UTC)', '2026-12-26T08:45', modal);
	finishPasskey?.();

	await waitFor(() => expect(createMcpToken).toHaveBeenCalledOnce());
	expect(sent(createMcpToken)).toMatchObject({
		name: 'laptop',
		expiresAt: at('2027-01-02T08:45:00Z')
	});
	expect(await screen.findByText('The token laptop')).toBeTruthy();
});

test('UTC clock interval runs only while the create dialog is open', async () => {
	vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] });
	vi.setSystemTime(NOW);

	await signedIn(['ListMcpTokens', 'CreateMcpToken'], {
		listMcpTokens: () => ({ tokens: [] })
	});
	render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');
	expect(vi.getTimerCount()).toBe(0);

	await press('Create a token');
	expect(vi.getTimerCount()).toBe(1);

	await press('Cancel', dialog());
	expect(vi.getTimerCount()).toBe(0);
});

test('creating an MCP token announces status safely and moves focus to #made', async () => {
	passkey();
	const createMcpToken = vi.fn(() => ({ publicId: 'id-of-laptop', token: MCP_TOKEN }));
	const listMcpTokens = vi.fn(() => ({ tokens: [] }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], { listMcpTokens, createMcpToken });
	render(Frame, { children });
	render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');

	const opener = screen.getByRole<HTMLButtonElement>('button', { name: 'Create a token' });
	opener.focus();
	await press('Create a token');
	await type('Name', 'laptop', dialog());
	await submit();

	await waitFor(() => expect(listMcpTokens).toHaveBeenCalledTimes(2));
	const heading = screen.getByRole('heading', { name: 'The token laptop' });
	expect(heading.id).toBe('made');
	expect(heading.getAttribute('tabindex')).toBe('-1');
	await waitFor(() => expect(document.activeElement).toBe(heading));

	const statusRegions = screen.getAllByRole('status');
	expect(statusRegions).toHaveLength(1);
	const status = statusRegions[0];
	expect(status?.textContent).toContain('laptop');
	expect(status?.textContent).toContain('Save it now');
	expect(status?.textContent).not.toContain(MCP_TOKEN);
	expect(notice.text).toContain('laptop');
	expect(notice.text).toContain('Save it now');
	expect(notice.text).not.toContain(MCP_TOKEN);
	expect(JSON.stringify({ ...sessionStorage, ...localStorage })).not.toContain(MCP_TOKEN);
	expect(opener.disabled).toBe(true);

	await press('I saved it');
	await waitFor(() => expect(document.activeElement).toBe(opener));
	expect(opener.disabled).toBe(false);
	expect(notice.told).toBeNull();
	expect(screen.queryByRole('heading', { name: 'The token laptop' })).toBeNull();
});

test('slow list refresh after token creation does not steal focus to #main', async () => {
	passkey();
	let finishRefresh: ((answer: { tokens: [] }) => void) | undefined;
	const listMcpTokens = vi
		.fn()
		.mockImplementationOnce(() => ({ tokens: [] }))
		.mockImplementationOnce(
			() =>
				new Promise<{ tokens: [] }>((resolve) => {
					finishRefresh = resolve;
				})
		);
	const createMcpToken = vi.fn(() => ({ publicId: 'id-of-laptop', token: MCP_TOKEN }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], { listMcpTokens, createMcpToken });
	render(Frame, { children });
	render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');

	const opener = screen.getByRole<HTMLButtonElement>('button', { name: 'Create a token' });
	opener.focus();
	await press('Create a token');
	await type('Name', 'laptop', dialog());
	await submit();

	const heading = await screen.findByRole('heading', { name: 'The token laptop' });
	await waitFor(() => expect(document.activeElement).toBe(heading));
	await waitFor(() => expect(listMcpTokens).toHaveBeenCalledTimes(2));

	heading.blur();
	document.body.focus();
	expect(document.activeElement).toBe(document.body);

	finishRefresh?.({ tokens: [] });
	await new Promise((resolve) => setTimeout(resolve));
	expect(document.activeElement).toBe(document.body);
});

test('unmounting while creating an MCP token skips stale reveal notice and refresh', async () => {
	passkey();
	let resolveCreate: ((answer: { publicId: string; token: string }) => void) | undefined;
	const createMcpToken = vi.fn(
		() =>
			new Promise<{ publicId: string; token: string }>((resolve) => {
				resolveCreate = resolve;
			})
	);
	const listMcpTokens = vi.fn(() => ({ tokens: [] }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], { listMcpTokens, createMcpToken });
	render(Frame, { children });
	const { unmount } = render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');

	await press('Create a token');
	await type('Name', 'laptop', dialog());
	await submit();
	await waitFor(() => expect(createMcpToken).toHaveBeenCalledOnce());

	unmount();
	resolveCreate?.({ publicId: 'id-of-laptop', token: MCP_TOKEN });
	await new Promise((resolve) => setTimeout(resolve));

	expect(notice.told).toBeNull();
	expect(notice.spoken).toBeNull();
	expect(listMcpTokens).toHaveBeenCalledTimes(1);
});

test('dismissing a revealed token preserves an unrelated notice', async () => {
	passkey();
	const createMcpToken = vi.fn(() => ({ publicId: 'id-of-laptop', token: MCP_TOKEN }));
	const revokeMcpToken = vi.fn(() => ({}));
	const listMcpTokens = vi.fn(() => ({
		tokens: [
			{
				publicId: 'id-of-older',
				name: 'older',
				createdAt: at('2026-12-01T00:00:00Z'),
				createdBy: ME,
				expiresAt: at('2026-12-30T00:00:00Z'),
				state: { case: 'active', value: {} } as const
			}
		]
	}));
	await signedIn(['ListMcpTokens', 'CreateMcpToken', 'RevokeMcpToken'], {
		listMcpTokens,
		createMcpToken,
		revokeMcpToken
	});
	render(Frame, { children });
	render(McpTokens);
	await screen.findByText('older');

	await press('Create a token');
	await type('Name', 'laptop', dialog());
	await submit();
	await screen.findByRole('heading', { name: 'The token laptop' });
	expect(notice.text).toContain('Token laptop is created.');

	await press('Revoke older');
	await submit();
	await waitFor(() => expect(notice.text).toBe('older is revoked.'));

	await press('I saved it');
	expect(notice.text).toBe('older is revoked.');
	expect(screen.queryByRole('heading', { name: 'The token laptop' })).toBeNull();
});

test('dismissing a revealed token falls back to #main when Create a token is absent', async () => {
	passkey();
	let canCreate = true;
	const createMcpToken = vi.fn(() => ({ publicId: 'id-of-laptop', token: MCP_TOKEN }));
	const listMcpTokens = vi.fn(() => ({ tokens: [] }));
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], {
		whoAmI: () => {
			const methods: readonly Method[] = canCreate
				? ['ListMcpTokens', 'CreateMcpToken']
				: ['ListMcpTokens'];
			return { publicId: ME, permissions: methods.map(methodPath), totpOn: false };
		},
		listMcpTokens,
		createMcpToken
	});
	render(Frame, { children });
	render(McpTokens);
	await screen.findByText('Nobody has made an MCP token yet.');

	const opener = screen.getByRole('button', { name: 'Create a token' });
	opener.focus();
	await press('Create a token');
	await type('Name', 'laptop', dialog());
	await submit();

	const heading = await screen.findByRole('heading', { name: 'The token laptop' });
	await waitFor(() => expect(document.activeElement).toBe(heading));

	canCreate = false;
	await session.identify();
	await waitFor(() => expect(screen.queryByRole('button', { name: 'Create a token' })).toBeNull());

	await press('I saved it');
	const main = screen.getByRole('main');
	await waitFor(() => expect(document.activeElement).toBe(main));
});

test('invalid MCP token inputs show inline errors without running passkey step-up', async () => {
	vi.useFakeTimers({ toFake: ['Date'] });
	vi.setSystemTime(NOW);
	const { get, createMcpToken } = await openCreateDialog();

	const confirmButton = within(dialog()).getByRole<HTMLButtonElement>('button', {
		name: 'Create token with passkey'
	});
	expect(confirmButton.disabled).toBe(false);

	const nameInput = within(dialog()).getByLabelText('Name');
	const untilInput = within(dialog()).getByLabelText('Ends at (UTC)');
	await type('Ends at (UTC)', '', dialog());
	await submit();

	expect(get).not.toHaveBeenCalled();
	expect(createMcpToken).not.toHaveBeenCalled();
	expect(nameInput.getAttribute('aria-invalid')).toBe('true');
	expect(untilInput.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(nameInput);
	expect(descriptionOf(nameInput)[0]).toBe('Enter a name for this token.');
	expect(descriptionOf(untilInput)[0]).toBe('Enter when the token ends in UTC.');

	await type('Name', '-bad', dialog());
	expect(nameInput.getAttribute('aria-invalid')).toBeNull();
	await type('Ends at (UTC)', '2027-01-02T08:45', dialog());
	expect(untilInput.getAttribute('aria-invalid')).toBeNull();

	await submit();
	expect(get).not.toHaveBeenCalled();
	expect(createMcpToken).not.toHaveBeenCalled();
	expect(nameInput.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(nameInput);
	expect(descriptionOf(nameInput)[0]).toMatch(/^Start with a letter or digit/);
});

test('token rows link to View calls for all states when ListMcpCalls is granted', async () => {
	const cases = [
		{ publicId: 'tok_active', name: 'ops-active' },
		{ publicId: 'tok_expired', name: 'ops-expired' },
		{ publicId: 'tok_revoked', name: 'ops-revoked' }
	] as const;

	await signedIn(['ListMcpTokens', 'ListMcpCalls', 'RevokeMcpToken'], {
		listMcpTokens: () => ({
			tokens: [
				{
					publicId: 'tok_active',
					name: 'ops-active',
					createdAt: at('2026-12-01T00:00:00Z'),
					createdBy: ME,
					expiresAt: at('2026-12-30T00:00:00Z'),
					state: { case: 'active' as const, value: {} as Record<string, never> }
				},
				{
					publicId: 'tok_expired',
					name: 'ops-expired',
					createdAt: at('2026-11-01T00:00:00Z'),
					createdBy: ME,
					expiresAt: at('2026-11-30T00:00:00Z'),
					state: { case: 'expired' as const, value: {} as Record<string, never> }
				},
				{
					publicId: 'tok_revoked',
					name: 'ops-revoked',
					createdAt: at('2026-11-01T00:00:00Z'),
					createdBy: ME,
					expiresAt: at('2026-12-30T00:00:00Z'),
					state: {
						case: 'revoked',
						value: { at: at('2026-12-05T00:00:00Z'), by: ME }
					}
				}
			]
		})
	});
	render(McpTokens);
	await screen.findByText('ops-active');

	for (const token of cases) {
		const link = screen.getByRole('link', { name: `View calls for ${token.name}` });
		expect(link.getAttribute('href')).toBe(`/mcp-calls?token=${token.publicId}`);
	}
	expect(screen.getByRole('button', { name: 'Revoke ops-active' })).toBeTruthy();
	expect(screen.getByRole('button', { name: 'Revoke ops-expired' })).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Revoke ops-revoked' })).toBeNull();
});

test('Actions column shows with ListMcpCalls only and hides without actions', async () => {
	const token = {
		publicId: 'tok_only_calls',
		name: 'readonly-agent',
		createdAt: at('2026-12-01T00:00:00Z'),
		createdBy: ME,
		expiresAt: at('2026-12-30T00:00:00Z'),
		state: { case: 'active' as const, value: {} }
	};

	await signedIn(['ListMcpTokens', 'ListMcpCalls'], {
		listMcpTokens: () => ({ tokens: [token] })
	});
	const withCalls = render(McpTokens);
	await screen.findByText('readonly-agent');

	expect(screen.getByRole('columnheader', { name: 'Actions' })).toBeTruthy();
	const link = screen.getByRole('link', { name: 'View calls for readonly-agent' });
	expect(link.getAttribute('href')).toBe('/mcp-calls?token=tok_only_calls');
	expect(screen.queryByRole('button', { name: /Revoke/ })).toBeNull();
	withCalls.unmount();

	await signedIn(['ListMcpTokens'], {
		listMcpTokens: () => ({ tokens: [token] })
	});
	render(McpTokens);
	await screen.findByText('readonly-agent');
	expect(screen.queryByRole('columnheader', { name: 'Actions' })).toBeNull();
	expect(screen.queryByRole('link', { name: /View calls/ })).toBeNull();
	expect(screen.queryByRole('button', { name: /Revoke/ })).toBeNull();
});

test('omits View calls link when a token has a blank public ID', async () => {
	await signedIn(['ListMcpTokens', 'ListMcpCalls'], {
		listMcpTokens: () => ({
			tokens: [
				{
					publicId: '   ',
					name: 'blank-id-token',
					createdAt: at('2026-12-01T00:00:00Z'),
					createdBy: ME,
					expiresAt: at('2026-12-30T00:00:00Z'),
					state: { case: 'active' as const, value: {} }
				}
			]
		})
	});
	render(McpTokens);
	await screen.findByText('blank-id-token');
	expect(screen.queryByRole('link', { name: /View calls/ })).toBeNull();
});
