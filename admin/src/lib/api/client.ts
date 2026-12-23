import { Code, ConnectError, createClient } from '@connectrpc/connect';
import type { Client, Interceptor, Transport } from '@connectrpc/connect';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { AdminService } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';

export type AdminClient = Client<typeof AdminService>;

export type Method = Capitalize<keyof typeof AdminService.method & string>;

const TIMEOUT_MILLISECONDS = 35_000;

let token: string | null = null;
let onUnauthenticated: () => void = () => {};
let client: AdminClient | null = null;

export function methodPath(method: Method): string {
	return `/${AdminService.typeName}/${method}`;
}

export function methodName(path: string): string {
	return path.slice(path.lastIndexOf('/') + 1);
}

export const authenticate: Interceptor = (next) => async (request) => {
	const sent = token;
	if (sent === null) return next(request);
	request.header.set('authorization', `Bearer ${sent}`);
	try {
		return await next(request);
	} catch (error) {
		if (ConnectError.from(error).code === Code.Unauthenticated && token === sent) {
			onUnauthenticated();
		}
		throw error;
	}
};

export function setToken(next: string | null): void {
	token = next;
}

export function whenUnauthenticated(handler: () => void): void {
	onUnauthenticated = handler;
}

export function setTransport(transport: Transport): void {
	client = createClient(AdminService, transport);
}

export function api(): AdminClient {
	client ??= createClient(
		AdminService,
		createGrpcWebTransport({
			baseUrl: window.location.origin,
			defaultTimeoutMs: TIMEOUT_MILLISECONDS,
			interceptors: [authenticate]
		})
	);
	return client;
}
