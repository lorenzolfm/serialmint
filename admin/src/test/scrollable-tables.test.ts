import { create } from '@bufbuild/protobuf';
import { createRawSnippet } from 'svelte';
import type { ComponentProps } from 'svelte';
import { render, screen, within } from '@testing-library/svelte';
import { expect, test } from 'vitest';
import ActivityPanel from '#lib/components/ActivityPanel.svelte';
import ScrollRegion from '#lib/components/ScrollRegion.svelte';
import {
	CronRunOutcome,
	GetActivityResponseSchema
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Crons from '../routes/crons/+page.svelte';
import { at, signedIn } from './backend.ts';

test('ScrollRegion trims its accessible name and rejects blank labels', () => {
	const table = createRawSnippet(() => ({
		render: () => '<table><tbody><tr><td>Row</td></tr></tbody></table>'
	}));

	const rendered = render(ScrollRegion, { label: '  Audit table  ', children: table });
	const region = screen.getByRole('region', { name: 'Audit table' });
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	expect(within(region).getByRole('table')).toBeTruthy();
	rendered.unmount();

	expect(() => render(ScrollRegion, { label: '', children: table })).toThrow(
		'ScrollRegion requires a non-empty label.'
	);
	expect(() => render(ScrollRegion, { label: '   ', children: table })).toThrow(
		'ScrollRegion requires a non-empty label.'
	);
});

test('ScrollRegion supports labelledBy and preformatted blocks', () => {
	const heading = document.createElement('h2');
	heading.id = 'payload-heading';
	heading.textContent = 'Payload details';
	document.body.append(heading);

	const payload = createRawSnippet(() => ({
		render: () => '<span>{"ok":true}</span>'
	}));

	try {
		const rendered = render(ScrollRegion, {
			as: 'pre',
			labelledBy: '  payload-heading  ',
			children: payload
		});
		const region = screen.getByRole('region', { name: 'Payload details' });
		expect(region.tagName).toBe('PRE');
		expect(region.classList.contains('scroll')).toBe(true);
		expect(region.getAttribute('tabindex')).toBe('0');
		expect(region.getAttribute('aria-labelledby')).toBe('payload-heading');
		expect(region.hasAttribute('aria-label')).toBe(false);
		expect(region.textContent).toBe('{"ok":true}');
		rendered.unmount();

		expect(() => render(ScrollRegion, { labelledBy: '', children: payload })).toThrow(
			'ScrollRegion requires a non-empty labelledBy.'
		);
		expect(() => render(ScrollRegion, { labelledBy: '   ', children: payload })).toThrow(
			'ScrollRegion requires a non-empty labelledBy.'
		);
		expect(() =>
			render(ScrollRegion, {
				label: 'Payload',
				labelledBy: 'payload-heading',
				children: payload
			} as unknown as ComponentProps<typeof ScrollRegion>)
		).toThrow('ScrollRegion accepts either label or labelledBy, not both.');
		expect(() =>
			render(ScrollRegion, {
				children: payload
			} as unknown as ComponentProps<typeof ScrollRegion>)
		).toThrow('ScrollRegion requires a non-empty label or labelledBy.');
		expect(() =>
			render(ScrollRegion, {
				as: 'section',
				label: 'Payload',
				children: payload
			} as unknown as ComponentProps<typeof ScrollRegion>)
		).toThrow('ScrollRegion requires as to be "div" or "pre".');
	} finally {
		heading.remove();
	}
});

test('ActivityPanel daily volume table scroll wrapper is a focusable named region', async () => {
	await signedIn(['GetActivity']);
	render(ActivityPanel, {
		activity: create(GetActivityResponseSchema, {
			days: [
				{
					start: at('2026-12-23T00:00:00Z'),
					mints: 2n,
					mintedSatoshis: 800n,
					melts: 1n,
					meltedSatoshis: 300n,
					meltFeesSatoshis: 5n
				}
			]
		})
	});

	const region = screen.getByRole('region', { name: 'Daily volume table' });
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');

	const table = within(region).getByRole('table');
	const headers = within(table).getAllByRole('columnheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual([
		'Day (UTC)',
		'Mints',
		'Minted',
		'Melts',
		'Melted',
		'Routing fees'
	]);
});

test('ActivityPanel omits the daily volume scroll region when there is no volume', async () => {
	await signedIn(['GetActivity']);
	render(ActivityPanel, {
		activity: create(GetActivityResponseSchema, {
			days: [{ start: at('2026-12-23T00:00:00Z'), mintedSatoshis: 0n, meltedSatoshis: 0n }]
		})
	});

	expect(screen.getByText('Nobody minted or melted in this time.')).toBeTruthy();
	expect(screen.queryByRole('region', { name: 'Daily volume table' })).toBeNull();
});

test('crons table scroll wrapper is focusable without SetCronEnabled', async () => {
	await signedIn(['ListCrons'], {
		listCrons: () => ({
			enabledByDefault: true,
			crons: [
				{
					key: 'check-solvency',
					switch: { case: 'neverChanged', value: {} },
					latestRun: { outcome: CronRunOutcome.SUCCESS }
				}
			]
		})
	});

	render(Crons);
	await screen.findByText('check-solvency');

	const cardRegion = screen.getByRole('region', { name: 'All crons' });
	const tableRegion = screen.getByRole('region', { name: 'Crons table' });
	expect(cardRegion.contains(tableRegion)).toBe(true);
	expect(tableRegion.classList.contains('scroll')).toBe(true);
	expect(tableRegion.getAttribute('tabindex')).toBe('0');

	const table = within(tableRegion).getByRole('table');
	const headers = within(table).getAllByRole('columnheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual([
		'Cron',
		'Every',
		'Last run',
		'Switch'
	]);
	expect(within(tableRegion).queryAllByRole('button')).toHaveLength(0);
});

test('crons table scroll wrapper stays focusable with SetCronEnabled', async () => {
	await signedIn(['ListCrons', 'SetCronEnabled'], {
		listCrons: () => ({
			enabledByDefault: true,
			crons: [
				{
					key: 'check-solvency',
					switch: { case: 'neverChanged', value: {} },
					latestRun: { outcome: CronRunOutcome.SUCCESS }
				}
			]
		})
	});

	render(Crons);
	await screen.findByText('check-solvency');

	const tableRegion = screen.getByRole('region', { name: 'Crons table' });
	expect(tableRegion.classList.contains('scroll')).toBe(true);
	expect(tableRegion.getAttribute('tabindex')).toBe('0');
	expect(within(tableRegion).getByRole('button', { name: 'Turn off check-solvency' })).toBeTruthy();
});

test('crons page omits the crons table scroll region when there are no crons', async () => {
	await signedIn(['ListCrons'], {
		listCrons: () => ({ crons: [] })
	});

	render(Crons);
	await screen.findByText('The mint has no crons to run.');

	expect(screen.queryByRole('region', { name: 'Crons table' })).toBeNull();
});
