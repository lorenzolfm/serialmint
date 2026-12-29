<script lang="ts">
	import { compact, number } from '#lib/format.ts';

	export interface Bar {
		readonly label: string;
		readonly value: bigint;
		readonly detail: string;
	}

	interface Props {
		title: string;
		unit: string;
		bars: readonly Bar[];
		top: bigint;
	}

	let { title, unit, bars, top }: Props = $props();

	const HEIGHT = 168;
	const BASE = 140;
	const LEFT = 52;
	const HEAD = 10;

	let width = $state(600);
	let active = $state<number | null>(null);

	let slot = $derived((width - LEFT) / Math.max(bars.length, 1));
	let thickness = $derived(Math.min(24, Math.max(slot - 2, 1)));
	let shown = $derived(active === null ? undefined : bars[active]);

	type BarState = 'active' | 'dim';

	function barState(index: number): BarState | undefined {
		if (shown === undefined) return undefined;
		return active === index ? 'active' : 'dim';
	}

	function height(value: bigint): number {
		if (value <= 0n || top <= 0n) return 0;
		return Math.max((Number(value) / Number(top)) * (BASE - HEAD), 2);
	}

	function column(value: bigint, index: number): string {
		const tall = height(value);
		if (tall === 0) return '';
		const x = LEFT + index * slot + (slot - thickness) / 2;
		const round = Math.min(4, tall, thickness / 2);
		const y = BASE - tall;
		return [
			`M${x} ${BASE}V${y + round}`,
			`Q${x} ${y} ${x + round} ${y}`,
			`H${x + thickness - round}`,
			`Q${x + thickness} ${y} ${x + thickness} ${y + round}`,
			`V${BASE}Z`
		].join('');
	}

	function find(event: PointerEvent & { currentTarget: SVGSVGElement }) {
		const box = event.currentTarget.getBoundingClientRect();
		const x = ((event.clientX - box.left) / box.width) * width - LEFT;
		const index = Math.floor(x / slot);
		active = index >= 0 && index < bars.length ? index : null;
	}
</script>

<figure bind:clientWidth={width}>
	<figcaption class="between">
		<h3>{title}</h3>
		<span class="small soft" aria-live="polite">
			{#if shown}
				<strong>{number(shown.value)} {unit}</strong> {shown.label}, {shown.detail}
			{:else}
				{unit} per UTC day
			{/if}
		</span>
	</figcaption>
	<input
		class="hush"
		type="range"
		min="0"
		max={bars.length - 1}
		aria-label="{title}: day"
		aria-valuetext={shown
			? `${shown.label}: ${number(shown.value)} ${unit}, ${shown.detail}`
			: 'No day picked'}
		bind:value={() => active ?? bars.length - 1, (day) => (active = day)}
		onfocus={() => (active ??= bars.length - 1)}
		onblur={() => (active = null)}
	/>
	<svg
		viewBox="0 0 {width} {HEIGHT}"
		role="img"
		aria-label="{title}, {unit} per UTC day"
		onpointermove={find}
		onpointerleave={() => (active = null)}
	>
		{#each [top, top / 2n] as tick (tick)}
			{#if tick > 0n}
				<line class="grid" x1={LEFT} x2={width} y1={BASE - height(tick)} y2={BASE - height(tick)} />
				<text x={LEFT - 8} y={BASE - height(tick) + 4} text-anchor="end">{compact(tick)}</text>
			{/if}
		{/each}
		<line class="axis" x1={LEFT} x2={width} y1={BASE} y2={BASE} />
		<text x={LEFT - 8} y={BASE + 4} text-anchor="end">0</text>
		{#each bars as bar, index (bar.label)}
			<path data-state={barState(index)} d={column(bar.value, index)} />
		{/each}
		<text x={LEFT} y={HEIGHT - 6}>{bars[0]?.label}</text>
		<text x={width} y={HEIGHT - 6} text-anchor="end">{bars.at(-1)?.label}</text>
	</svg>
</figure>

<style>
	figure {
		margin: 0;
		min-width: 0;
	}
	input:focus-visible + svg {
		outline: 3px solid var(--copper);
		outline-offset: 2px;
	}
	svg {
		display: block;
		width: 100%;
		height: auto;
		margin-top: 12px;
	}
	path {
		fill: var(--mark);
	}
	path[data-state='active'] {
		fill: var(--accent);
	}
	path[data-state='dim'] {
		opacity: 0.82;
	}
	.grid {
		stroke: var(--line);
	}
	.axis {
		stroke: var(--control-line);
	}
	text {
		fill: var(--soft);
		font: 400 12px var(--text);
	}
	strong {
		color: var(--ink);
	}
</style>
