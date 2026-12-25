import { api, methodPath, setToken, whenUnauthenticated } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';
import { failureOf } from '#lib/api/failure.ts';
import { secondFactor } from '#lib/api/second-factor.ts';
import { signInAssertion } from '#lib/api/webauthn.ts';
import { notice } from '#lib/state/notice.svelte.ts';

const STORAGE_KEY = 'serialmint-admin-session';

export interface Who {
	readonly publicId: string;
	readonly totpOn: boolean;
	readonly permissions: ReadonlySet<string>;
}

export type SessionStatus =
	'restoring' | 'signed-out' | 'must-change-password' | 'signed-in' | 'unreachable';

class Session {
	status = $state<SessionStatus>('restoring');
	who = $state.raw<Who | null>(null);
	problem = $state<string | null>(null);

	constructor() {
		whenUnauthenticated(() => {
			this.end('Your session has ended. Sign in again.');
		});
	}

	can(method: Method): boolean {
		return this.who?.permissions.has(methodPath(method)) ?? false;
	}

	async restore(): Promise<void> {
		const stored = sessionStorage.getItem(STORAGE_KEY);
		if (stored === null) {
			this.status = 'signed-out';
			return;
		}
		this.status = 'restoring';
		setToken(stored);
		await this.identify();
	}

	async signIn(email: string, password: string, code: string): Promise<void> {
		const answer = await api().signIn({
			email: email.trim(),
			password,
			secondFactor: secondFactor(code)
		});
		await this.begin(answer.sessionToken);
	}

	async signInWithPasskey(): Promise<void> {
		const assertion = await signInAssertion();
		const answer = await api().finishPasskeySignIn({ assertion });
		await this.begin(answer.sessionToken);
	}

	async signOut(): Promise<void> {
		await api().signOut({});
		this.end(null);
	}

	setTotpOn(totpOn: boolean): void {
		if (this.who === null) return;
		this.who = { ...this.who, totpOn };
	}

	async identify(): Promise<void> {
		try {
			const who = await api().whoAmI({});
			this.who = {
				publicId: who.publicId,
				totpOn: who.totpOn,
				permissions: new Set(who.permissions)
			};
			this.problem = null;
			this.status = who.passwordMustChange ? 'must-change-password' : 'signed-in';
		} catch (error) {
			if (this.status === 'signed-out') return;
			if (this.who !== null) throw error;
			this.problem = failureOf(error).message;
			this.status = 'unreachable';
		}
	}

	end(problem: string | null): void {
		notice.clear();
		sessionStorage.removeItem(STORAGE_KEY);
		setToken(null);
		this.who = null;
		this.problem = problem;
		this.status = 'signed-out';
	}

	private async begin(token: string): Promise<void> {
		sessionStorage.setItem(STORAGE_KEY, token);
		setToken(token);
		this.who = null;
		this.status = 'restoring';
		await this.identify();
	}
}

export const session = new Session();
