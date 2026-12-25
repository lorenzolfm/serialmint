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

type RefusalReason =
	| 'FORBIDDEN'
	| 'NOT_AN_OUTBOX_ADDRESS'
	| 'NO_SESSION'
	| 'MUST_CHANGE_PASSWORD'
	| 'LOCKED_OUT'
	| 'CHANGED_MEANWHILE'
	| 'TOTP_ON'
	| 'TOTP_OFF'
	| 'NO_TOTP_ENROLMENT'
	| 'TOTP_ENROLMENT_EXPIRED'
	| 'NO_ADMIN'
	| 'NO_ACTIVE_ADMIN'
	| 'GRANT_TO_ONESELF'
	| 'REVOKE_OF_ONESELF'
	| 'ALREADY_GRANTED'
	| 'NO_LIVE_GRANT'
	| 'PASSKEYS_FULL'
	| 'NO_CHALLENGE'
	| 'CHALLENGE_EXPIRED'
	| 'PASSKEY_NAME_TAKEN'
	| 'CREDENTIAL_TAKEN'
	| 'NO_PASSKEY'
	| 'NO_LIVE_PASSKEY'
	| 'NO_STEP_UP_CHALLENGE'
	| 'STEP_UP_EXPIRED'
	| 'NOT_A_CRON_KEY'
	| 'NO_CRON'
	| 'NO_ACTIVE_KEYSET'
	| 'ACTIVE_KEYSET_CHANGED'
	| 'DERIVATION_INDEX_EXHAUSTED'
	| 'NO_DEAD_MESSAGE'
	| 'DEAD_MESSAGE_EXPIRED'
	| 'MESSAGE_NOT_DEAD'
	| 'MESSAGE_HAS_PENDING_MELT'
	| 'NO_MELT_QUOTE'
	| 'MELT_PAYMENT_HASH_MISMATCH'
	| 'MELT_ALREADY_PAID'
	| 'MELT_NOT_PENDING'
	| 'MELT_PREIMAGE_MISMATCH'
	| 'MELT_DISPATCH_IN_PROGRESS'
	| 'MELT_ATTEMPT_CHANGED'
	| 'NO_CONTROL_CHANGE';

const REFUSALS: Record<RefusalReason, string> = {
	FORBIDDEN:
		'You do not have permission for this action. Ask another admin to grant it under Admins.',
	NOT_AN_OUTBOX_ADDRESS:
		'That outbox address is not handled by this mint. Choose a listed address and try again.',
	NO_SESSION: 'Your admin session has ended. Sign in again to continue.',
	MUST_CHANGE_PASSWORD:
		'You must change your initial password before continuing. Update it now to proceed.',
	LOCKED_OUT:
		'This account is temporarily locked after too many failed sign-ins. ' +
		'Wait a few minutes and try again.',
	CHANGED_MEANWHILE:
		'Your password or second factor changed during this request. ' +
		'Retry the action with your current credentials.',
	TOTP_ON:
		'An authenticator app is already enabled on this account. ' +
		'Remove it under Account before enrolling a new one.',
	TOTP_OFF:
		'No authenticator app is enabled on this account. Reload Account to check its current status.',
	NO_TOTP_ENROLMENT:
		'No authenticator setup is in progress. Start a new setup under Account and try again.',
	TOTP_ENROLMENT_EXPIRED:
		'The authenticator setup expired before it was confirmed. Start a new setup under Account.',
	NO_ADMIN: 'No admin account matches that ID. Reload Admins to see the current list.',
	NO_ACTIVE_ADMIN: 'That admin account is not active. Reload Admins to check its status.',
	GRANT_TO_ONESELF:
		'You cannot grant permissions to your own account. ' +
		'Ask another admin to grant this permission.',
	REVOKE_OF_ONESELF:
		'You cannot revoke permissions from your own account. ' +
		'Ask another admin to revoke this permission.',
	ALREADY_GRANTED:
		'That admin already holds this permission. Reload Admins to see their current grants.',
	NO_LIVE_GRANT:
		'That admin does not currently hold this permission. Reload Admins to see their active grants.',
	PASSKEYS_FULL:
		'Your account has reached the maximum number of passkeys. ' +
		'Remove an unused passkey under Account first.',
	NO_CHALLENGE:
		'No passkey registration is in progress. Start adding the passkey again under Account.',
	CHALLENGE_EXPIRED:
		'The passkey registration timed out. Start adding the passkey again under Account.',
	PASSKEY_NAME_TAKEN:
		'You already have a passkey with that name. Choose a different name and try again.',
	CREDENTIAL_TAKEN:
		'This authenticator is already registered as a passkey on your account. ' +
		'Use a different authenticator.',
	NO_PASSKEY:
		'That passkey is no longer on your account. Reload Account to see your current passkeys.',
	NO_LIVE_PASSKEY:
		'This action needs a passkey, and your account has none. Add one under Account first.',
	NO_STEP_UP_CHALLENGE:
		'The passkey approval challenge was not found. ' +
		'Confirm the action again to request a new prompt.',
	STEP_UP_EXPIRED:
		'The passkey approval timed out. Confirm the action again to request a new prompt.',
	NOT_A_CRON_KEY:
		'That cron key is not valid. Use lowercase words joined by hyphens and try again.',
	NO_CRON:
		'The scheduler does not run a cron with that key. Reload Crons to see the available jobs.',
	NO_ACTIVE_KEYSET:
		'There is no active keyset to rotate for this unit. Reload Keysets to check the current state.',
	ACTIVE_KEYSET_CHANGED:
		'Another admin rotated the active keyset while this dialog was open. ' +
		'Reload Keysets to check the current active keyset before trying again.',
	DERIVATION_INDEX_EXHAUSTED:
		'No more keyset derivation indexes are available for this unit. ' +
		'Check the mint key configuration before retrying.',
	NO_DEAD_MESSAGE:
		'That dead message no longer exists. Reload Dead messages to see the current queue.',
	DEAD_MESSAGE_EXPIRED:
		'That dead message has expired and can no longer be replayed. ' +
		'Reload Dead messages to inspect the remaining items.',
	MESSAGE_NOT_DEAD:
		'That message is not in the dead-letter queue. Reload Dead messages to check its current state.',
	MESSAGE_HAS_PENDING_MELT:
		'That message is still tied to a pending melt quote. ' +
		'Resolve the quote under Melts before changing this message.',
	NO_MELT_QUOTE:
		'No matching melt quote was found. Reload Melts to check the current pending quotes.',
	MELT_PAYMENT_HASH_MISMATCH:
		'The quote payment hash changed before your action ran. ' +
		'Reload Melts and verify the quote before trying again.',
	MELT_ALREADY_PAID:
		'This melt quote is already marked as paid. Reload Melts to see its updated status.',
	MELT_NOT_PENDING:
		'This melt quote is no longer pending. Reload Melts to check its current status.',
	MELT_PREIMAGE_MISMATCH:
		'That preimage does not match the melt quote payment hash. ' +
		'Double-check the Lightning payment preimage and try again.',
	MELT_DISPATCH_IN_PROGRESS:
		'Outbox payment delivery is still in progress for this melt. ' +
		'Wait for delivery to finish or inspect it before failing the quote.',
	MELT_ATTEMPT_CHANGED:
		'The payment attempt changed while you were reviewing this melt. ' +
		'Reload Melts and verify the payment state before trying again.',
	NO_CONTROL_CHANGE:
		'No operational control changes were selected. Change at least one setting before saving.'
};

function stripFieldPrefix(text: string): string {
	return text.replace(/^[a-z][a-z0-9_.]*:\s*/, '');
}

function sentence(text: string): string {
	const trimmed = text.trim();
	if (trimmed === '') return 'The request failed.';
	const start = trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
	return /[.!?]$/.test(start) ? start : `${start}.`;
}

function messageOf(error: ConnectError, reason: string | null): string {
	if (reason === 'INVALID_FIELD') return sentence(stripFieldPrefix(error.rawMessage));
	if (reason !== null && Object.hasOwn(REFUSALS, reason)) {
		return REFUSALS[reason as RefusalReason];
	}
	switch (error.code) {
		case Code.Unavailable:
			return error.rawMessage
				? sentence(`The admin API is unavailable: ${error.rawMessage}`)
				: 'The admin API is unavailable. Try again in a moment.';
		case Code.DeadlineExceeded:
		case Code.Canceled:
			return 'No answer came in time. The change may still have been made: reload to check.';
		case Code.Unknown:
			return (
				'The admin API could not be reached. ' +
				'Check that the mint is running and reachable from this network.'
			);
		default:
			return sentence(stripFieldPrefix(error.rawMessage));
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
