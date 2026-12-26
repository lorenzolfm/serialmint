import { cleanup } from '@testing-library/svelte';
import { afterEach, vi } from 'vitest';
import { setToken, setTransport } from '#lib/api/client.ts';
import { notice } from '#lib/state/notice.svelte.ts';
import { session } from '#lib/state/session.svelte.ts';
import { silentTransport } from './backend.ts';
import { beforeNavigate } from './navigation.ts';

vi.mock('$app/navigation', async (original) => ({
	...(await original<object>()),
	beforeNavigate,
	goto: vi.fn(() => Promise.resolve())
}));

afterEach(() => {
	cleanup();
	notice.clear();
	session.end(null);
	setToken(null);
	setTransport(silentTransport());
	sessionStorage.clear();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});
