import { readFileSync } from 'node:fs';
import { describe, expect, test } from 'vitest';

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
const appCss = read('../app.css');
const barChart = read('../lib/components/BarChart.svelte');
const frame = read('../lib/components/Frame.svelte');
const solvencyPanel = read('../lib/components/SolvencyPanel.svelte');

type Scheme = 'light' | 'dark';
type TokenMap = Record<string, Record<Scheme, string>>;

function parseTokens(css: string): TokenMap {
	const root = css.match(/:root\s*\{([^}]*)\}/)?.[1] ?? '';
	const tokens: TokenMap = {};
	for (const match of root.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
		const name = match[1];
		const value = match[2]?.trim();
		if (!name || !value) continue;
		const pair = value.match(/^light-dark\(\s*(#[0-9a-fA-F]{6})\s*,\s*(#[0-9a-fA-F]{6})\s*\)$/);
		if (pair?.[1] && pair[2]) {
			tokens[name] = { light: pair[1].toLowerCase(), dark: pair[2].toLowerCase() };
			continue;
		}
		if (/^#[0-9a-fA-F]{6}$/.test(value)) {
			const hex = value.toLowerCase();
			tokens[name] = { light: hex, dark: hex };
		}
	}
	return tokens;
}

function luminance(hex: string): number {
	const channels = [0, 2, 4].map((offset) => {
		const srgb = Number.parseInt(hex.slice(1 + offset, 3 + offset), 16) / 255;
		return srgb <= 0.04045 ? srgb / 12.92 : ((srgb + 0.055) / 1.055) ** 2.4;
	});
	const [r = 0, g = 0, b = 0] = channels;
	return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(first: string, second: string): number {
	const lighter = Math.max(luminance(first), luminance(second));
	const darker = Math.min(luminance(first), luminance(second));
	return (lighter + 0.05) / (darker + 0.05);
}

const tokens = parseTokens(appCss);

function color(name: string, scheme: Scheme): string {
	const value = tokens[name]?.[scheme];
	expect(value, `missing token ${name} (${scheme})`).toBeDefined();
	return value!;
}

describe('WCAG 2.2 SC 1.4.11 non-text contrast', () => {
	const schemes: readonly Scheme[] = ['light', 'dark'];
	const focusSurfaces = [
		'--surface',
		'--raised',
		'--page',
		'--warn-wash',
		'--good-wash',
		'--bad-wash'
	] as const;
	const controlSurfaces = ['--page', '--raised', '--surface'] as const;

	test.each(schemes)('--copper focus ring meets 3:1 on all %s surfaces', (scheme) => {
		const copper = color('--copper', scheme);
		for (const surface of focusSurfaces) {
			expect(
				contrast(copper, color(surface, scheme)),
				`--copper vs ${surface} (${scheme})`
			).toBeGreaterThanOrEqual(3);
		}
	});

	test('dark navigation rail scopes color-scheme: dark and keeps >= 3:1 focus contrast', () => {
		expect(frame).toMatch(/aside\s*\{[^}]*color-scheme:\s*dark;/);
		const darkCopper = color('--copper', 'dark');
		expect(frame).toMatch(new RegExp(`aside\\s*\\{[^}]*--copper:\\s*${darkCopper};`));
		expect(contrast(darkCopper, color('--rail', 'dark'))).toBeGreaterThanOrEqual(3);
		expect(contrast(darkCopper, '#1d4a42')).toBeGreaterThanOrEqual(3);
	});

	test.each(schemes)('--control-line meets 3:1 on all %s surfaces', (scheme) => {
		const line = color('--control-line', scheme);
		for (const surface of controlSurfaces) {
			expect(
				contrast(line, color(surface, scheme)),
				`--control-line vs ${surface} (${scheme})`
			).toBeGreaterThanOrEqual(3);
		}
	});

	test.each(schemes)('liability cap meter border and fill meet 3:1 in %s mode', (scheme) => {
		expect(solvencyPanel).toMatch(/\.meter\s*\{[^}]*border:\s*1px solid var\(--control-line\);/);
		expect(
			contrast(color('--control-line', scheme), color('--surface', scheme))
		).toBeGreaterThanOrEqual(3);
		expect(contrast(color('--mark', scheme), color('--track', scheme))).toBeGreaterThanOrEqual(3);
	});

	test('focus-visible outlines use 3px solid var(--copper) with 2px offset', () => {
		const ring = 'outline:\\s*3px solid var\\(--copper\\);\\s*outline-offset:\\s*2px;';
		expect(appCss).toMatch(new RegExp(`:focus-visible\\s*\\{\\s*${ring}\\s*\\}`));
		expect(barChart).toMatch(new RegExp(`input:focus-visible \\+ svg\\s*\\{\\s*${ring}\\s*\\}`));
	});
});
