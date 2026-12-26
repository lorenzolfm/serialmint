import { create, toBinary } from '@bufbuild/protobuf';
import { Code, ConnectError } from '@connectrpc/connect';
import { expect, test } from 'vitest';
import { api, methodPath } from '#lib/api/client.ts';
import { UserError, failureOf } from '#lib/api/failure.ts';
import { loggedRequest } from '#lib/api/logged-request.ts';
import { secondFactor } from '#lib/api/second-factor.ts';
import { createPasskey, passkeyProof } from '#lib/api/webauthn.ts';
import {
	BeginAddPasskeyResponseSchema,
	GetSolvencyRequestSchema,
	GrantPermissionRequestSchema,
	ListAdminLogsRequestSchema,
	ReconcileStuckMeltRequestSchema,
	SetControlsRequestSchema,
	SignInRequestSchema
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { CHALLENGE, CREDENTIAL, passkey, refusal, signedIn } from '../../test/backend.ts';

test('a refusal is read from its reason, not from its text', () => {
	const failure = failureOf(refusal('NO_LIVE_PASSKEY', 'x', Code.FailedPrecondition));
	expect(failure.reason).toBe('NO_LIVE_PASSKEY');
	expect(failure.message).toContain('Add one under Account');
	expect(failureOf(refusal('FORBIDDEN', 'x', Code.PermissionDenied)).forbidden).toBe(true);
});

test('an unanswered change is never reported as undone', () => {
	const failure = failureOf(new ConnectError('late', Code.DeadlineExceeded));
	expect(failure.message).toContain('may still have been made');
});

test('server text becomes a sentence that names its field in words', () => {
	const failure = failureOf(new ConnectError('id: no dead message', Code.NotFound));
	expect(failure.message).toBe('Id: no dead message.');
	const same = failureOf(
		refusal('INVALID_FIELD', 'new_password: the current password', Code.InvalidArgument)
	);
	expect(same.message).toBe('New password: the current password.');
	const dotted = failureOf(
		refusal(
			'INVALID_FIELD',
			'resolution.settle.preimage: must be 64 hex chars',
			Code.InvalidArgument
		)
	);
	expect(dotted.message).toBe('Preimage: must be 64 hex chars.');
	const unknown = failureOf(
		refusal('FUTURE_REASON', 'expected_active_keyset_id: rotated already', Code.FailedPrecondition)
	);
	expect(unknown.message).toBe('Expected active keyset id: rotated already.');
});

test('ACTIVE_KEYSET_CHANGED returns plain operator copy without its raw field prefix', () => {
	const failure = failureOf(
		refusal(
			'ACTIVE_KEYSET_CHANGED',
			'expected_active_keyset_id: the active keyset has already changed',
			Code.FailedPrecondition
		)
	);
	expect(failure.reason).toBe('ACTIVE_KEYSET_CHANGED');
	expect(failure.message).toContain('Reload Keysets');
	expect(failure.message).not.toContain('expected_active_keyset_id');
	expect(failure.message).not.toContain('Expected_active_keyset_id');
});

test('Code.Unknown uses network-neutral connectivity guidance', () => {
	const failure = failureOf(new ConnectError('', Code.Unknown));
	expect(failure.message).toBe(
		'The admin API could not be reached. ' +
			'Check that the mint is running and reachable from this network.'
	);
	expect(failure.message.toLowerCase()).not.toContain('tailnet');
});

test('a dismissed passkey prompt says nothing changed', () => {
	expect(failureOf(new DOMException('', 'NotAllowedError')).message).toContain(
		'Nothing was changed'
	);
	expect(failureOf(new UserError('Pick one.')).message).toBe('Pick one.');
});

test('a code is told apart from a recovery code and from nothing', () => {
	expect(secondFactor(' 123 456 ')).toEqual({ case: 'totpCode', value: '123456' });
	expect(secondFactor('abcd-efgh')).toEqual({ case: 'recoveryCode', value: 'abcd-efgh' });
	expect(secondFactor('  ')).toEqual({ case: 'none', value: {} });
});

test('a step-up asks the passkeys the server allows for user verification', async () => {
	await signedIn([]);
	const { get } = passkey();
	const proof = await passkeyProof();
	const options = get.mock.calls[0]?.[0].publicKey;
	expect(options?.userVerification).toBe('required');
	expect(options?.rpId).toBe('localhost');
	expect(new Uint8Array(options?.challenge as ArrayBuffer)).toEqual(CHALLENGE);
	expect(new Uint8Array(options?.allowCredentials?.[0]?.id as ArrayBuffer)).toEqual(CREDENTIAL);
	expect(proof.by).toMatchObject({ case: 'passkey', value: { challenge: CHALLENGE } });
});

test('a new passkey is made with the options the server chose', async () => {
	const { make } = passkey();
	const made = await createPasskey(
		create(BeginAddPasskeyResponseSchema, {
			challenge: CHALLENGE,
			relyingPartyId: 'mint.example',
			algorithms: [-7n, -257n],
			excludedCredentialIds: [CREDENTIAL],
			residentKeyRequired: true
		})
	);
	const options = make.mock.calls[0]?.[0].publicKey;
	expect(options?.pubKeyCredParams.map(({ alg }) => alg)).toEqual([-7, -257]);
	expect(options?.authenticatorSelection).toMatchObject({
		residentKey: 'required',
		userVerification: 'required'
	});
	expect(options?.excludeCredentials).toHaveLength(1);
	expect(made.challenge).toEqual(CHALLENGE);
});

test('the bearer token goes with every call once signed in', async () => {
	let sent: string | null = null;
	await signedIn([], {
		listPasskeys: (_, { requestHeader }) => {
			sent = requestHeader.get('authorization');
			return {};
		}
	});
	await api().listPasskeys({});
	expect(sent).toBe('Bearer session-token');
});

test('a logged request shows readable fields, oneof empties, and drops its proof', () => {
	const body = toBinary(
		GrantPermissionRequestSchema,
		create(GrantPermissionRequestSchema, {
			publicId: 'abc',
			method: methodPath('GetSolvency'),
			expiry: { case: 'never', value: {} },
			proof: { by: { case: 'password', value: { password: 'hunter2' } } }
		})
	);
	const shown = loggedRequest(methodPath('GrantPermission'), body);
	expect(shown).toEqual([
		['Public ID', 'abc'],
		['Method', 'GetSolvency'],
		['Expiry', 'Never']
	]);
	expect(loggedRequest('/serialmint.admin.v1.AdminService/Gone', body)).toBeNull();
	expect(loggedRequest(methodPath('GrantPermission'), new Uint8Array([255]))).toBeNull();
});

test('a logged request flattens nested messages after redaction and formats empty oneofs', () => {
	const reconcile = toBinary(
		ReconcileStuckMeltRequestSchema,
		create(ReconcileStuckMeltRequestSchema, {
			id: 48n,
			resolution: {
				case: 'settle',
				value: { preimage: 'deadbeef', feePaidSatoshis: 42n }
			}
		})
	);
	expect(loggedRequest(methodPath('ReconcileStuckMelt'), reconcile)).toEqual([
		['ID', '48'],
		['Settle · Preimage', '[redacted]'],
		['Settle · Fee paid satoshis', '42']
	]);

	const blankedByServer = toBinary(
		ReconcileStuckMeltRequestSchema,
		create(ReconcileStuckMeltRequestSchema, { id: 48n, resolution: { case: 'settle', value: {} } })
	);
	expect(loggedRequest(methodPath('ReconcileStuckMelt'), blankedByServer)).toEqual([
		['ID', '48'],
		['Resolution', 'Settle']
	]);

	const signIn = toBinary(
		SignInRequestSchema,
		create(SignInRequestSchema, {
			email: 'a***@example.com',
			secondFactor: { case: 'totpCode', value: '' }
		})
	);
	expect(loggedRequest(methodPath('SignIn'), signIn)).toEqual([
		['Email', 'a***@example.com'],
		['Second factor', 'TOTP code']
	]);

	const controls = toBinary(
		SetControlsRequestSchema,
		create(SetControlsRequestSchema, {
			mintDisabled: false,
			motdUpdate: { case: 'keep', value: {} }
		})
	);
	expect(loggedRequest(methodPath('SetControls'), controls)).toEqual([
		['Mint disabled', 'false'],
		['MOTD update', 'Keep']
	]);

	const emptyRead = toBinary(GetSolvencyRequestSchema, create(GetSolvencyRequestSchema, {}));
	expect(loggedRequest(methodPath('GetSolvency'), emptyRead)).toEqual([]);

	const emptyNested = toBinary(
		ListAdminLogsRequestSchema,
		create(ListAdminLogsRequestSchema, { order: {} })
	);
	expect(loggedRequest(methodPath('ListAdminLogs'), emptyNested)).toEqual([]);
});
