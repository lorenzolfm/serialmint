import { fromBinary, toJson } from '@bufbuild/protobuf';
import type { DescField, DescMessage } from '@bufbuild/protobuf';
import { methodName } from '#lib/api/client.ts';
import { AdminService } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { redactValue } from '#lib/redact.ts';

const DROPPED = new Set(['proof', 'assertion', 'challenge', 'clientDataJson', 'attestationObject']);
const ACRONYMS = new Set(['id', 'motd', 'totp']);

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

function assert(condition: boolean, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

function emptyOneofVariant(value: unknown, schema: DescMessage | undefined): string | null {
	if (!isRecord(value) || schema === undefined) return null;
	const entries = Object.entries(value);
	if (entries.length !== 1) return null;
	const [first] = entries;
	assert(first !== undefined, 'single-entry record must contain its first entry');
	const [key, inner] = first;
	if (!isRecord(inner) || Object.keys(inner).length > 0) return null;
	const field = schema.fields.find((candidate) => candidate.jsonName === key);
	if (
		field?.oneof === undefined ||
		field.fieldKind !== 'message' ||
		field.message.typeName !== 'google.protobuf.Empty'
	) {
		return null;
	}
	return humanize(key);
}

function shownScalar(value: unknown): string {
	if (typeof value === 'string') return value.replace(`/${AdminService.typeName}/`, '');
	if (typeof value === 'number' || typeof value === 'boolean') return String(value);
	if (value === null || value === undefined) return '';
	const text = JSON.stringify(value);
	return text === '{}' || text === '[]' ? '' : text;
}

function shownList(value: unknown, field: DescField | undefined): string {
	if (!Array.isArray(value)) return shownScalar(value);
	const itemSchema =
		field?.fieldKind === 'list' && field.listKind === 'message' ? field.message : undefined;
	return value
		.map((item) => emptyOneofVariant(item, itemSchema) ?? shownScalar(item))
		.filter((part) => part !== '')
		.join(', ');
}

function entriesOf(
	record: Record<string, unknown>,
	schema: DescMessage | undefined,
	prefix: readonly string[]
): LoggedRequest {
	return Object.entries(record).flatMap(([key, value]): LoggedRequest => {
		if (DROPPED.has(key)) return [];
		const field = schema?.fields.find((candidate) => candidate.jsonName === key);
		const label = humanize(key);
		if (isRecord(value)) {
			const inner = field?.fieldKind === 'message' ? field.message : undefined;
			const entries = entriesOf(value, inner, [...prefix, label]);
			if (entries.length > 0) return entries;
		} else {
			const text = shownList(value, field);
			if (text !== '') return [[joinLabel(prefix, label), text]];
		}
		if (field?.oneof === undefined) return [];
		return [[joinLabel(prefix, humanize(field.oneof.name)), label]];
	});
}

export function loggedRequest(path: string, body: Uint8Array): LoggedRequest | null {
	const name = methodName(path);
	const method = AdminService.methods.find((candidate) => candidate.name === name);
	if (method === undefined) return null;
	try {
		const json = redactValue(toJson(method.input, fromBinary(method.input, body)));
		return isRecord(json) ? entriesOf(json, method.input, []) : null;
	} catch {
		return null;
	}
}
