import { Code, ConnectError } from '@connectrpc/connect';
import { BinaryReader, WireType } from '@bufbuild/protobuf/wire';

const ERROR_INFO = 'google.rpc.ErrorInfo';
const REASON_FIELD = 1;

export interface Failure {
	readonly message: string;
	readonly reason: string | null;
	readonly forbidden: boolean;
}

function reasonOf(bytes: Uint8Array): string | null {
	const reader = new BinaryReader(bytes);
	while (reader.pos < reader.len) {
		const [field, wireType] = reader.tag();
		if (field === REASON_FIELD && wireType === WireType.LengthDelimited) return reader.string();
		reader.skip(wireType, field);
	}
	return null;
}

function reasonIn(error: ConnectError): string | null {
	for (const detail of error.details) {
		if (!('type' in detail) || detail.type !== ERROR_INFO) continue;
		if (!(detail.value instanceof Uint8Array)) continue;
		try {
			return reasonOf(detail.value);
		} catch {
			return null;
		}
	}
	return null;
}

function sentence(text: string): string {
	const trimmed = text.trim();
	if (trimmed === '') return 'The request failed.';
	const start = trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
	return /[.!?]$/.test(start) ? start : `${start}.`;
}

function messageOf(error: ConnectError, reason: string | null): string {
	if (reason === 'NO_LIVE_PASSKEY') {
		return 'This action needs a passkey, and your account has none. Add one under Account first.';
	}
	if (reason === 'FORBIDDEN') return 'You do not have the permission for this.';
	switch (error.code) {
		case Code.Unavailable:
			return error.rawMessage
				? sentence(`The admin API is unavailable: ${error.rawMessage}`)
				: 'The admin API is unavailable. Try again in a moment.';
		case Code.DeadlineExceeded:
		case Code.Canceled:
			return 'No answer came in time. The change may still have been made: reload to check.';
		case Code.Unknown:
			return 'The admin API could not be reached. Check your connection to the tailnet.';
		default:
			return sentence(error.rawMessage);
	}
}

export function failureOf(error: unknown): Failure {
	if (error instanceof DOMException) {
		const dismissed = error.name === 'NotAllowedError' || error.name === 'AbortError';
		return {
			message: dismissed
				? 'The passkey prompt was dismissed or timed out. Nothing was changed.'
				: 'The browser could not use a passkey on this page. Nothing was changed.',
			reason: null,
			forbidden: false
		};
	}
	if (error instanceof UserError) {
		return { message: error.message, reason: null, forbidden: false };
	}
	const connect = ConnectError.from(error);
	const reason = reasonIn(connect);
	return {
		message: messageOf(connect, reason),
		reason,
		forbidden: reason === 'FORBIDDEN'
	};
}

export class UserError extends Error {}
