import type { MessageInitShape } from '@bufbuild/protobuf';
import { api } from '#lib/api/client.ts';
import { UserError } from '#lib/api/failure.ts';
import type {
	BeginAddPasskeyResponse,
	PasskeyAssertionSchema,
	StepUpProofSchema
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';

export type Proof = MessageInitShape<typeof StepUpProofSchema>;
type Assertion = MessageInitShape<typeof PasskeyAssertionSchema>;

export interface NewPasskey {
	readonly challenge: Uint8Array;
	readonly clientDataJson: Uint8Array;
	readonly attestationObject: Uint8Array;
}

function source(bytes: Uint8Array): ArrayBuffer {
	return new Uint8Array(bytes).buffer;
}

function described(ids: readonly Uint8Array[]): PublicKeyCredentialDescriptor[] {
	return ids.map((id) => ({ type: 'public-key', id: source(id) }));
}

export function passkeysSupported(): boolean {
	return typeof PublicKeyCredential !== 'undefined' && 'credentials' in navigator;
}

function assertSupported(): void {
	if (!passkeysSupported()) throw new UserError('This browser does not support passkeys.');
}

async function assert(
	begun: { challenge: Uint8Array; relyingPartyId: string; timeoutMilliseconds: number },
	allowed: readonly Uint8Array[]
): Promise<Assertion> {
	const credential = await navigator.credentials.get({
		publicKey: {
			challenge: source(begun.challenge),
			rpId: begun.relyingPartyId,
			timeout: begun.timeoutMilliseconds,
			userVerification: 'required',
			allowCredentials: described(allowed)
		}
	});
	if (credential === null) throw new UserError('The browser returned no passkey.');
	const { rawId, response } = credential as PublicKeyCredential;
	const { clientDataJSON, authenticatorData, signature, userHandle } =
		response as AuthenticatorAssertionResponse;
	return {
		challenge: begun.challenge,
		credentialId: new Uint8Array(rawId),
		clientDataJson: new Uint8Array(clientDataJSON),
		authenticatorData: new Uint8Array(authenticatorData),
		signature: new Uint8Array(signature),
		...(userHandle ? { userHandle: new Uint8Array(userHandle) } : {})
	};
}

export async function signInAssertion(): Promise<Assertion> {
	assertSupported();
	return assert(await api().beginPasskeySignIn({}), []);
}

export async function passkeyProof(): Promise<Proof> {
	assertSupported();
	const begun = await api().beginPasskeyStepUp({});
	return { by: { case: 'passkey', value: await assert(begun, begun.allowedCredentialIds) } };
}

export async function createPasskey(begun: BeginAddPasskeyResponse): Promise<NewPasskey> {
	assertSupported();
	const credential = await navigator.credentials.create({
		publicKey: {
			challenge: source(begun.challenge),
			rp: { id: begun.relyingPartyId, name: 'serialmint admin' },
			user: {
				id: source(begun.userHandle),
				name: begun.userName,
				displayName: begun.userName
			},
			pubKeyCredParams: begun.algorithms.map((alg) => ({
				type: 'public-key',
				alg: Number(alg)
			})),
			timeout: begun.timeoutMilliseconds,
			attestation: 'none',
			excludeCredentials: described(begun.excludedCredentialIds),
			authenticatorSelection: {
				residentKey: begun.residentKeyRequired ? 'required' : 'preferred',
				requireResidentKey: begun.residentKeyRequired,
				userVerification: 'required'
			}
		}
	});
	if (credential === null) throw new UserError('The browser created no passkey.');
	const response = (credential as PublicKeyCredential).response as AuthenticatorAttestationResponse;
	return {
		challenge: begun.challenge,
		clientDataJson: new Uint8Array(response.clientDataJSON),
		attestationObject: new Uint8Array(response.attestationObject)
	};
}
