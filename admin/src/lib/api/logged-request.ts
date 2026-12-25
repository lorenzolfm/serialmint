import { fromBinary, toJson } from '@bufbuild/protobuf';
import type { DescMessage } from '@bufbuild/protobuf';
import { methodName } from '#lib/api/client.ts';
import { AdminService } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { redactValue } from '#lib/redact.ts';

const DROPPED = new Set(['proof', 'assertion', 'challenge', 'clientDataJson', 'attestationObject']);
const ACRONYMS = new Set(['id', 'motd', 'totp', 'json', 'utc']);
const EMPTY_TYPE = 'google.protobuf.Empty';

export type LoggedRequest = readonly (readonly [string, string])[];

function isRecord(value: unknown): value is Record<string, unknown> {
	return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function humanize(name: string): string {
	const words = name
		.replace(/([a-z0-9])([A-Z])/g, '$1 $2')
		.replace(/_/g, ' ')
		.trim()
		.split(/\s+/)
		.filter((word) => word !== '');
	return words
		.map((word, index) => {
			const lower = word.toLowerCase();
			if (ACRONYMS.has(lower)) return lower.toUpperCase();
			return index === 0 ? lower.slice(0, 1).toUpperCase() + lower.slice(1) : lower;
		})
		.join(' ');
}

function joinLabel(prefix: readonly string[], part: string): string {
	return [...prefix, part].join(' · ');
}

function shownScalar(value: unknown): string {
	if (typeof value === 'string') return value.replace(`/${AdminService.typeName}/`, '');
	if (typeof value === 'number' || typeof value === 'boolean') return String(value);
	if (value === null || value === undefined) return '';
	const text = JSON.stringify(value);
	return text === '{}' || text === '[]' ? '' : text;
}

function collect(
	record: Record<string, unknown>,
	schema: DescMessage | undefined,
	prefix: readonly string[],
	entries: [string, string][]
): void {
	for (const [key, value] of Object.entries(record)) {
		if (DROPPED.has(key)) continue;
		const field = schema?.fields.find((candidate) => candidate.jsonName === key);
		if (isRecord(value)) {
			const isEmptyMessage =
				field?.fieldKind === 'message' && field.message.typeName === EMPTY_TYPE;
			if (isEmptyMessage && Object.keys(value).length === 0) {
				if (field.oneof !== undefined) {
					entries.push([joinLabel(prefix, humanize(field.oneof.name)), humanize(key)]);
				}
				continue;
			}
			const nextSchema = field?.fieldKind === 'message' ? field.message : undefined;
			collect(value, nextSchema, [...prefix, humanize(key)], entries);
			continue;
		}
		if (Array.isArray(value)) {
			const parts = value.map(shownScalar).filter((part) => part !== '');
			if (parts.length > 0) entries.push([joinLabel(prefix, humanize(key)), parts.join(', ')]);
			continue;
		}
		const text = shownScalar(value);
		if (text !== '') entries.push([joinLabel(prefix, humanize(key)), text]);
	}
}

export function loggedRequest(path: string, body: Uint8Array): LoggedRequest | null {
	const name = methodName(path);
	const method = AdminService.methods.find((candidate) => candidate.name === name);
	if (method === undefined) return null;
	try {
		const json = redactValue(toJson(method.input, fromBinary(method.input, body)));
		if (!isRecord(json)) return null;
		const entries: [string, string][] = [];
		collect(json, method.input, [], entries);
		return entries;
	} catch {
		return null;
	}
}
