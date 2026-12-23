import { fromBinary, toJson } from '@bufbuild/protobuf';
import { methodName } from '#lib/api/client.ts';
import { AdminService } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { redactValue } from '#lib/redact.ts';

const DROPPED = new Set(['proof', 'assertion', 'challenge', 'clientDataJson', 'attestationObject']);

export type LoggedRequest = readonly (readonly [string, string])[];

function shown(value: unknown): string {
	if (typeof value === 'string') return value.replace(`/${AdminService.typeName}/`, '');
	const text = JSON.stringify(value);
	return text === '{}' ? '' : text;
}

export function loggedRequest(path: string, body: Uint8Array): LoggedRequest | null {
	const name = methodName(path);
	const method = AdminService.methods.find((candidate) => candidate.name === name);
	if (method === undefined) return null;
	try {
		const json = redactValue(toJson(method.input, fromBinary(method.input, body)));
		if (json === null || typeof json !== 'object') return null;
		return Object.entries(json)
			.filter(([key]) => !DROPPED.has(key))
			.map(([key, value]) => [key, shown(value)] as const);
	} catch {
		return null;
	}
}
