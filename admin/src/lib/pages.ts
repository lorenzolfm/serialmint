import type { Method } from '#lib/api/client.ts';

export interface Page {
	readonly path:
		| '/'
		| '/melts'
		| '/keysets'
		| '/controls'
		| '/crons'
		| '/messages'
		| '/logs'
		| '/admins'
		| '/mcp-tokens'
		| '/mcp-calls'
		| '/account';
	readonly label: string;
	readonly needs: readonly Method[];
}

export const PAGES: readonly Page[] = [
	{ path: '/', label: 'Dashboard', needs: [] },
	{ path: '/melts', label: 'Melts', needs: ['ListPendingMelts'] },
	{ path: '/keysets', label: 'Keysets', needs: ['ListKeysets'] },
	{ path: '/controls', label: 'Controls', needs: ['GetControls'] },
	{ path: '/crons', label: 'Crons', needs: ['ListCrons'] },
	{ path: '/messages', label: 'Dead messages', needs: ['ListDeadMessages'] },
	{ path: '/logs', label: 'Admin logs', needs: ['ListAdminLogs'] },
	{ path: '/admins', label: 'Admins', needs: ['ListAdmins'] },
	{ path: '/mcp-tokens', label: 'MCP tokens', needs: ['ListMcpTokens'] },
	{ path: '/mcp-calls', label: 'MCP calls', needs: ['ListMcpCalls'] },
	{ path: '/account', label: 'Account', needs: [] }
];
