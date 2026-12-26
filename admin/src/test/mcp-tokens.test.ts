import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { afterEach, expect, test, vi } from 'vitest';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import { at, passkey, sent, signedIn } from './backend.ts';
import { cancels } from './navigation.ts';
import { dialog, press, submit, type } from './page.ts';

const NOW = new Date('2026-12-26T08:45:00Z');
const MCP_TOKEN = `serialmint_mcp_${'9'.repeat(32)}`;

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
	expect(until.max).toBe('2027-01-25T08:44');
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
	expect(until.value).toBe('2027-01-25T08:44');
	expect(until.value <= until.max).toBe(true);
	expect(thirtyDays.getAttribute('aria-pressed')).toBe('true');

	await vi.advanceTimersByTimeAsync(60_000);
	expect(modal.textContent).toContain('Times are in UTC · Now: 2026-12-26 08:46 UTC');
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
