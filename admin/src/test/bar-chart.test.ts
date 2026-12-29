import { fireEvent, render, screen } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import BarChart, { type Bar } from '#lib/components/BarChart.svelte';

const bars: readonly Bar[] = [
	{ label: 'Dec 21', value: 200n, detail: '1 mint' },
	{ label: 'Dec 22', value: 800n, detail: '2 mints' },
	{ label: 'Dec 23', value: 500n, detail: '1 mint' }
];

function states(container: HTMLElement): (string | null)[] {
	return [...container.querySelectorAll('svg path')].map((bar) => bar.getAttribute('data-state'));
}

test('keyboard focus, range changes, and blur toggle exclusive active and dim states', async () => {
	const { container } = render(BarChart, { title: 'Minted', unit: 'sat', bars, top: 1000n });
	const slider = screen.getByRole('slider', { name: 'Minted: day' });

	expect(states(container)).toEqual([null, null, null]);

	await fireEvent.focus(slider);
	expect(states(container)).toEqual(['dim', 'dim', 'active']);

	await fireEvent.input(slider, { target: { value: '0' } });
	expect(states(container)).toEqual(['active', 'dim', 'dim']);

	await fireEvent.blur(slider);
	expect(states(container)).toEqual([null, null, null]);
});

test('pointer hover highlights the hovered bar and pointer leave clears states', async () => {
	vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(600);
	const { container } = render(BarChart, { title: 'Minted', unit: 'sat', bars, top: 1000n });
	const chart = screen.getByRole('img', { name: 'Minted, sat per UTC day' });
	vi.spyOn(chart, 'getBoundingClientRect').mockReturnValue({
		left: 0,
		top: 0,
		right: 600,
		bottom: 168,
		width: 600,
		height: 168,
		x: 0,
		y: 0,
		toJSON: () => ({})
	});

	await fireEvent.pointerMove(chart, { clientX: 300 });
	expect(states(container)).toEqual(['dim', 'active', 'dim']);

	await fireEvent.pointerLeave(chart);
	expect(states(container)).toEqual([null, null, null]);
});

test('shrinking bars below the active index clears dimmed states', async () => {
	const { container, rerender } = render(BarChart, {
		title: 'Minted',
		unit: 'sat',
		bars,
		top: 1000n
	});
	const slider = screen.getByRole('slider', { name: 'Minted: day' });

	await fireEvent.focus(slider);
	expect(states(container)).toEqual(['dim', 'dim', 'active']);

	await rerender({ title: 'Minted', unit: 'sat', bars: bars.slice(0, 2), top: 1000n });
	expect(states(container)).toEqual([null, null]);
});
