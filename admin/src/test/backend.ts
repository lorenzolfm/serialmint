import { create } from '@bufbuild/protobuf';
import { timestampFromDate } from '@bufbuild/protobuf/wkt';
import type { Timestamp } from '@bufbuild/protobuf/wkt';
import { Code, ConnectError, createRouterTransport } from '@connectrpc/connect';
import type { ServiceImpl, Transport } from '@connectrpc/connect';
import { vi } from 'vitest';
import { authenticate, methodPath, setTransport } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';
import {
	AdminService,
	BeginPasskeyStepUpResponseSchema
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { session } from '#lib/state/session.svelte.ts';

export type Backend = Partial<ServiceImpl<typeof AdminService>>;

export const ME = 'a'.repeat(32);
export const OTHER = 'b'.repeat(32);
export const TOKEN = 'session-token';
export const CHALLENGE = new Uint8Array([1, 2, 3]);
export const CREDENTIAL = new Uint8Array([9, 9]);

export function silentTransport(): Transport {
	return createRouterTransport(({ service }) => service(AdminService, {}));
}

export function serve(backend: Backend): void {
	setTransport(
		createRouterTransport(({ service }) => service(AdminService, backend), {
			transport: { interceptors: [authenticate] }
		})
	);
}

export async function signedIn(permissions: readonly Method[], backend: Backend = {}) {
	serve({
		whoAmI: () => ({ publicId: ME, permissions: permissions.map(methodPath), totpOn: false }),
		beginPasskeyStepUp: () =>
			create(BeginPasskeyStepUpResponseSchema, {
				challenge: CHALLENGE,
				relyingPartyId: 'localhost',
				allowedCredentialIds: [CREDENTIAL],
				timeoutMilliseconds: 60_000
			}),
		...backend
	});
	sessionStorage.setItem('serialmint-admin-session', TOKEN);
	await session.restore();
}

export function at(iso: string): Timestamp {
	return timestampFromDate(new Date(iso));
}

function bytes(...values: number[]): ArrayBuffer {
	return new Uint8Array(values).buffer;
}

export function passkey() {
	const get = vi.fn((options: CredentialRequestOptions) => {
		void options;
		return Promise.resolve({
			rawId: CREDENTIAL.buffer,
			response: {
				clientDataJSON: bytes(4),
				authenticatorData: bytes(5),
				signature: bytes(6),
				userHandle: null
			}
		});
	});
	const make = vi.fn((options: CredentialCreationOptions) => {
		void options;
		return Promise.resolve({
			response: { clientDataJSON: bytes(7), attestationObject: bytes(8) }
		});
	});
	vi.stubGlobal('PublicKeyCredential', class {});
	Object.defineProperty(navigator, 'credentials', {
		configurable: true,
		value: { get, create: make }
	});
	return { get, make };
}

export function pending<T>(): Promise<T> {
	return new Promise(() => {});
}

function varint(value: number): number[] {
	return value < 128 ? [value] : [(value & 127) | 128, ...varint(value >> 7)];
}

export function refusal(reason: string, message: string, code: Code): ConnectError {
	const error = new ConnectError(message, code);
	const text = new TextEncoder().encode(reason);
	error.details.push({
		type: 'google.rpc.ErrorInfo',
		value: new Uint8Array([10, ...varint(text.length), ...text])
	});
	return error;
}

export function unavailable(): never {
	throw new ConnectError('LND is down', Code.Unavailable);
}

export function sent(handler: { mock: { calls: readonly unknown[] } }, call = 0): unknown {
	return (handler.mock.calls[call] as readonly unknown[] | undefined)?.[0];
}
