import { readFileSync } from 'node:fs';
import { describe, expect, test } from 'vitest';

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
const appCss = read('../app.css');
const barChart = read('../lib/components/BarChart.svelte');
const frame = read('../lib/components/Frame.svelte');
const mcpTokensPage = read('../routes/mcp-tokens/+page.svelte');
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

const HEX_COLOR = /^#[0-9a-f]{6}$/i;

function composite(foreground: string, background: string, opacity: number): string {
	expect(foreground).toMatch(HEX_COLOR);
	expect(background).toMatch(HEX_COLOR);
	expect(Number.isFinite(opacity)).toBe(true);
	expect(opacity).toBeGreaterThanOrEqual(0);
	expect(opacity).toBeLessThanOrEqual(1);
	const channels = [0, 2, 4].map((offset) => {
		const foregroundChannel = Number.parseInt(foreground.slice(1 + offset, 3 + offset), 16);
		const backgroundChannel = Number.parseInt(background.slice(1 + offset, 3 + offset), 16);
		const blended = Math.round(foregroundChannel * opacity + backgroundChannel * (1 - opacity));
		expect(blended).toBeGreaterThanOrEqual(0);
		expect(blended).toBeLessThanOrEqual(255);
		return blended.toString(16).padStart(2, '0');
	});
	const result = `#${channels.join('')}`;
	expect(result).toMatch(HEX_COLOR);
	return result;
}

const tokens = parseTokens(appCss);

function color(name: string, scheme: Scheme): string {
	const value = tokens[name]?.[scheme];
	expect(value, `missing token ${name} (${scheme})`).toBeDefined();
	return value!;
}

const schemes: readonly Scheme[] = ['light', 'dark'];

describe('WCAG 2.2 SC 1.4.11 non-text contrast', () => {
	const surfaces = [
		'--surface',
		'--raised',
		'--page',
		'--warn-wash',
		'--good-wash',
		'--bad-wash'
	] as const;

	test.each(schemes)('--copper focus ring meets 3:1 on all %s surfaces', (scheme) => {
		const copper = color('--copper', scheme);
		for (const surface of surfaces) {
			expect(
				contrast(copper, color(surface, scheme)),
				`--copper vs ${surface} (${scheme})`
			).toBeGreaterThanOrEqual(3);
		}
	});

	test('the dark navigation rail scopes color-scheme: dark', () => {
		expect(frame).toMatch(/\taside\s*\{[^}]*color-scheme:\s*dark;/);
	});

	test.each(['aside', '.skip'])('%s draws its focus ring in --rail-copper', (selector) => {
		const rule = frame.split(`\n\t${selector} {`)[1]?.split('}')[0];
		expect(rule).toContain('--copper: var(--rail-copper);');
	});

	test.each(schemes)('--rail-copper focus ring meets 3:1 on the rail in %s mode', (scheme) => {
		const copper = color('--rail-copper', scheme);
		for (const surface of ['--rail', '--rail-raised']) {
			expect(
				contrast(copper, color(surface, scheme)),
				`--rail-copper vs ${surface} (${scheme})`
			).toBeGreaterThanOrEqual(3);
		}
	});

	test.each(schemes)('--control-line meets 3:1 on all %s surfaces', (scheme) => {
		const line = color('--control-line', scheme);
		for (const surface of surfaces) {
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

	test.each(schemes)('bar chart dimmed and active bars meet 3:1 in %s mode', (scheme) => {
		expect(barChart).toMatch(/\tpath\s*\{\s*fill:\s*var\(--mark\);\s*\}/);
		expect(barChart).toMatch(/\tpath\[data-state='active'\]\s*\{\s*fill:\s*var\(--accent\);\s*\}/);
		const dimOpacity = barChart.match(
			/\tpath\[data-state='dim'\]\s*\{\s*opacity:\s*([0-9]+(?:\.[0-9]+)?|\.[0-9]+);\s*\}/
		)?.[1];
		expect(dimOpacity).toBeDefined();
		const opacity = Number(dimOpacity);
		expect(opacity).toBeGreaterThan(0);
		expect(opacity).toBeLessThanOrEqual(1);
		const surface = color('--surface', scheme);
		const dimmed = composite(color('--mark', scheme), surface, opacity);
		expect(contrast(dimmed, surface)).toBeGreaterThanOrEqual(3);
		expect(contrast(color('--accent', scheme), surface)).toBeGreaterThanOrEqual(3);
	});

	test('an invalid checkbox or radio still shows the focus ring', () => {
		const rule = appCss.split('outline: 2px solid var(--bad)')[0]?.split('}').at(-1) ?? '';
		const selectors = rule.split('{')[0]?.split(',') ?? [];
		expect(selectors).toHaveLength(2);
		for (const selector of selectors) expect(selector).toMatch(/:not\(:focus-visible\)\s*$/);
	});

	test('focus-visible outlines use 3px solid var(--copper) with 2px offset', () => {
		const ring = 'outline:\\s*3px solid var\\(--copper\\);\\s*outline-offset:\\s*2px;';
		expect(appCss).toMatch(new RegExp(`:focus-visible\\s*\\{\\s*${ring}\\s*\\}`));
		expect(barChart).toMatch(new RegExp(`input:focus-visible \\+ svg\\s*\\{\\s*${ring}\\s*\\}`));
	});
});

describe('WCAG 2.2 SC 1.4.1 toggle button pressed styles', () => {
	test('app.css defines shared pressed styles with inset border and hover state', () => {
		const pressed = appCss.split("\nbutton[aria-pressed='true'] {")[1]?.split('}')[0];
		expect(pressed).toContain('border-color: var(--accent);');
		expect(pressed).toContain('background: var(--good-wash);');
		expect(pressed).toContain('color: var(--accent);');
		expect(pressed).toContain('box-shadow: inset 0 0 0 1px var(--accent);');

		const hover = appCss
			.split("\nbutton[aria-pressed='true']:hover:not(:disabled):not([aria-disabled='true']) {")[1]
			?.split('}')[0];
		expect(hover).toContain('background: var(--good-wash);');
	});

	test('app.css draws a geometric checkmark via ::before without spoken text', () => {
		const indicator = appCss.split("\nbutton[aria-pressed='true']::before {")[1]?.split('}')[0];
		expect(indicator).toContain("content: '';");
		expect(indicator).toContain('border-right: 2px solid currentColor;');
		expect(indicator).toContain('border-bottom: 2px solid currentColor;');
		expect(indicator).toContain('transform: rotate(45deg);');
	});

	test('app.css preserves pressed button visibility in forced-colors mode', () => {
		const forcedColors = appCss.split('\n@media (forced-colors: active) {')[1]?.split('\n}')[0];
		const enabled = forcedColors?.split("\n\tbutton[aria-pressed='true'] {")[1]?.split('}')[0];
		expect(enabled).toContain('border: 2px solid SelectedItem;');

		const disabledSelector =
			"\n\tbutton[aria-pressed='true']:disabled,\n\t" +
			"button[aria-pressed='true'][aria-disabled='true'] {";
		const disabled = forcedColors?.split(disabledSelector)[1]?.split('}')[0];
		expect(disabled).toContain('border-color: GrayText;');
	});

	test.each(schemes)('pressed button text and border meet WCAG contrast in %s mode', (scheme) => {
		const accent = color('--accent', scheme);
		expect(
			contrast(accent, color('--good-wash', scheme)),
			`--accent vs --good-wash (${scheme})`
		).toBeGreaterThanOrEqual(4.5);
		for (const surface of ['--surface', '--raised', '--page'] as const) {
			expect(
				contrast(accent, color(surface, scheme)),
				`--accent vs ${surface} (${scheme})`
			).toBeGreaterThanOrEqual(3);
		}
	});

	test('mcp-tokens page inherits shared pressed styles without a duplicate override', () => {
		expect(mcpTokensPage).not.toMatch(/\[aria-pressed=['"]true['"]\]/);
	});
});
