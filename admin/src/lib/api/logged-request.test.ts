import { create, toBinary } from '@bufbuild/protobuf';
import { expect, test } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import { loggedRequest } from '#lib/api/logged-request.ts';
import { ListMcpCallsRequestSchema } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { at } from '../../test/backend.ts';

test('ListMcpCallsRequest formats repeated McpCallOutcome values as humanized names', () => {
	const body = toBinary(
		ListMcpCallsRequestSchema,
		create(ListMcpCallsRequestSchema, {
			tokenPublicId: 'tok_9f2a4c1e',
			tools: ['get_solvency', 'list_keysets'],
			outcomes: [
				{ kind: { case: 'answered', value: {} } },
				{ kind: { case: 'invalidArguments', value: {} } },
				{ kind: { case: 'refused', value: {} } },
				{ kind: { case: 'forbidden', value: {} } },
				{ kind: { case: 'failed', value: {} } }
			],
			from: at('2026-12-27T01:00:00Z'),
			to: at('2026-12-27T02:00:00Z'),
			order: { direction: { case: 'desc', value: {} } }
		})
	);

	expect(loggedRequest(methodPath('ListMcpCalls'), body)).toEqual([
		['Order · Direction', 'Desc'],
		['Token public ID', 'tok_9f2a4c1e'],
		['Tools', 'get_solvency, list_keysets'],
		['Outcomes', 'Answered, Invalid arguments, Refused, Forbidden, Failed'],
		['From', '2026-12-27T01:00:00Z'],
		['To', '2026-12-27T02:00:00Z']
	]);
});

test('ListMcpCallsRequest omits unset McpCallOutcome entries instead of showing raw JSON', () => {
	const body = toBinary(
		ListMcpCallsRequestSchema,
		create(ListMcpCallsRequestSchema, {
			outcomes: [{ kind: { case: undefined } }, { kind: { case: 'refused', value: {} } }]
		})
	);

	expect(loggedRequest(methodPath('ListMcpCalls'), body)).toEqual([['Outcomes', 'Refused']]);
});

test('ListMcpCallsRequest with only unset outcomes omits the Outcomes entry', () => {
	const body = toBinary(
		ListMcpCallsRequestSchema,
		create(ListMcpCallsRequestSchema, {
			outcomes: [{ kind: { case: undefined } }]
		})
	);

	expect(loggedRequest(methodPath('ListMcpCalls'), body)).toEqual([]);
});

test('ListMcpCallsRequest formats cursor, page size, and ascending order cleanly', () => {
	const body = toBinary(
		ListMcpCallsRequestSchema,
		create(ListMcpCallsRequestSchema, {
			after: 12n,
			pageSize: 25,
			order: { direction: { case: 'asc', value: {} } }
		})
	);

	expect(loggedRequest(methodPath('ListMcpCalls'), body)).toEqual([
		['After', '12'],
		['Page size', '25'],
		['Order · Direction', 'Asc']
	]);
});
