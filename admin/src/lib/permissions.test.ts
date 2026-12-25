import { create } from '@bufbuild/protobuf';
import { expect, test } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import { PermissionSchema } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import {
	GRANTABLE,
	METHODS,
	MUTATION_METHODS,
	READ_METHODS,
	isLive,
	isReadOnly,
	meaningOf,
	missing
} from '#lib/permissions.ts';
import { at } from '../test/backend.ts';

const NOW = new Date('2026-12-23T12:00:00Z');

function until(iso: string) {
	return create(PermissionSchema, {
		method: methodPath('GetSolvency'),
		granter: {
			case: 'grantedBy',
			value: { by: 'x', expiry: { case: 'expiresAt', value: at(iso) } }
		}
	});
}

test('every permission says what it allows', () => {
	for (const method of GRANTABLE) expect(meaningOf(method), method).not.toBe('');
});

test('signing in and the own account are never offered as permissions', () => {
	expect(GRANTABLE).not.toContain('SignIn');
	expect(GRANTABLE).not.toContain('RemovePasskey');
	expect(GRANTABLE).toContain('GrantPermission');
});

test('a permission is live until it ends or is revoked', () => {
	expect(isLive(until('2026-12-23T12:00:01Z'), NOW)).toBe(true);
	expect(isLive(until('2026-12-23T12:00:00Z'), NOW)).toBe(false);
	const revoked = create(PermissionSchema, { revocation: { by: 'x' } });
	expect(isLive(revoked, NOW)).toBe(false);
});

test('a retired permission is never live and never offered', () => {
	const method = '/serialmint.admin.v1.AdminService/ResolvePendingMelt';
	const retired = create(PermissionSchema, { method, retired: true });
	expect(isLive(retired, NOW)).toBe(false);
	expect(isLive(create(PermissionSchema, { method }), NOW)).toBe(true);
	expect(missing([retired])).toEqual(GRANTABLE);
	expect(GRANTABLE).not.toContain('ResolvePendingMelt');
});

test('an expired permission can be granted again and a live one cannot', () => {
	const live = create(PermissionSchema, { method: methodPath('ListKeysets') });
	const offered = missing([live, until('2000-01-01T00:00:00Z')]);
	expect(offered).toContain('GetSolvency');
	expect(offered).not.toContain('ListKeysets');
});

test('read-only methods match the backend read RPCs and partition all methods', () => {
	const expectedReads = [
		'WhoAmI',
		'ListPasskeys',
		'ListPermissions',
		'ListCrons',
		'ListPendingMelts',
		'ListDeadMessages',
		'ListKeysets',
		'ListAdmins',
		'GetSolvency',
		'GetControls',
		'GetActivity',
		'ListAdminLogs'
	] as const;
	expect(READ_METHODS).toHaveLength(12);
	expect(new Set(READ_METHODS)).toEqual(new Set(expectedReads));
	for (const method of READ_METHODS) expect(isReadOnly(method), method).toBe(true);
	for (const method of MUTATION_METHODS) expect(isReadOnly(method), method).toBe(false);
	expect(READ_METHODS.length + MUTATION_METHODS.length).toBe(METHODS.length);
});
