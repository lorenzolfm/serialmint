import { AdminService } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import type { Permission } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { methodPath } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';

type SelfService =
	| 'SignIn'
	| 'SignOut'
	| 'ChangePassword'
	| 'WhoAmI'
	| 'EnrolTotp'
	| 'ConfirmTotp'
	| 'RemoveTotp'
	| 'BeginAddPasskey'
	| 'FinishAddPasskey'
	| 'ListPasskeys'
	| 'RemovePasskey'
	| 'BeginPasskeySignIn'
	| 'FinishPasskeySignIn'
	| 'BeginPasskeyStepUp';

type Grantable = Exclude<Method, SelfService>;

const MEANINGS: Readonly<Record<Grantable, string>> = {
	GrantPermission: 'Give any permission to other admins.',
	RevokePermission: 'Take permissions away from other admins.',
	ListPermissions: 'See what each admin may do.',
	SetCronEnabled: 'Turn the mint’s own jobs on and off.',
	ListCrons: 'See the mint’s own jobs and their last runs.',
	RotateKeyset: 'Replace the active keyset and set its input fee.',
	ListPendingMelts: 'See withdrawals that have not ended.',
	ReconcileStuckMelt: 'Settle or release a stuck withdrawal.',
	ListDeadMessages: 'See messages the mint gave up on.',
	ReviveMessage: 'Queue a dead message again.',
	DismissMessage: 'Delete a dead message.',
	ListKeysets: 'See every keyset and its fee.',
	ListAdminLogs: 'Read what every admin did.',
	ListAdmins: 'See who the admins are.',
	GetSolvency: 'See what the mint owes and holds.',
	GetControls: 'See the mint and melt switches, limits and message.',
	SetControls: 'Turn minting and melting on and off, and set the message.',
	GetActivity: 'See volume per day and error counts.',
	CreateMcpToken: 'Make tokens that let agents read what this admin may read.',
	ListMcpTokens: 'See the tokens agents read the mint with.',
	RevokeMcpToken: 'Stop any token agents read the mint with.',
	ListMcpCalls: 'Read what agents looked up over MCP.'
};

export const METHODS: readonly Method[] = AdminService.methods.map(({ name }) => name as Method);

const EFFECTS: Readonly<Record<Method, 'read' | 'change'>> = {
	SignIn: 'change',
	SignOut: 'change',
	ChangePassword: 'change',
	WhoAmI: 'read',
	EnrolTotp: 'change',
	ConfirmTotp: 'change',
	RemoveTotp: 'change',
	BeginAddPasskey: 'change',
	FinishAddPasskey: 'change',
	ListPasskeys: 'read',
	RemovePasskey: 'change',
	BeginPasskeySignIn: 'change',
	FinishPasskeySignIn: 'change',
	BeginPasskeyStepUp: 'change',
	GrantPermission: 'change',
	RevokePermission: 'change',
	ListPermissions: 'read',
	SetCronEnabled: 'change',
	ListCrons: 'read',
	RotateKeyset: 'change',
	ListPendingMelts: 'read',
	ReconcileStuckMelt: 'change',
	ListDeadMessages: 'read',
	ReviveMessage: 'change',
	DismissMessage: 'change',
	ListKeysets: 'read',
	ListAdminLogs: 'read',
	ListAdmins: 'read',
	GetSolvency: 'read',
	GetControls: 'read',
	SetControls: 'change',
	GetActivity: 'read',
	CreateMcpToken: 'change',
	ListMcpTokens: 'read',
	RevokeMcpToken: 'change',
	ListMcpCalls: 'read'
};

export function isReadOnly(method: Method): boolean {
	return EFFECTS[method] === 'read';
}

export const READ_METHODS: readonly Method[] = METHODS.filter(isReadOnly);

export const MUTATION_METHODS: readonly Method[] = METHODS.filter((method) => !isReadOnly(method));

function isGrantable(method: Method): method is Grantable {
	return Object.hasOwn(MEANINGS, method);
}

export const GRANTABLE: readonly Grantable[] = METHODS.filter(isGrantable);

export function meaningOf(method: Method): string {
	return isGrantable(method) ? MEANINGS[method] : '';
}

export function expiryOf(permission: Permission) {
	const { granter } = permission;
	if (granter.case !== 'grantedBy' || granter.value.expiry.case !== 'expiresAt') return undefined;
	return granter.value.expiry.value;
}

export function isLive(permission: Permission, now: Date = new Date()): boolean {
	if (permission.revocation !== undefined || permission.retired) return false;
	const expiry = expiryOf(permission);
	return expiry === undefined || Number(expiry.seconds) * 1000 > now.getTime();
}

export function missing(held: readonly Permission[]): readonly Method[] {
	const live = new Set(held.filter((one) => isLive(one)).map((one) => one.method));
	return GRANTABLE.filter((method) => !live.has(methodPath(method)));
}
