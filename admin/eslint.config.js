import js from '@eslint/js';
import prettier from 'eslint-config-prettier';
import svelte from 'eslint-plugin-svelte';
import { defineConfig } from 'eslint/config';
import globals from 'globals';
import ts from 'typescript-eslint';

const SCROLL_TOKEN = '/(?:^|\\s)scroll(?:\\s|$)/';
const CLASS_ATTR = 'SvelteAttribute[key.name="class"]';
const CLASS_EXPR = `${CLASS_ATTR} > SvelteMustacheTag`;
const RAW_SCROLL_CLASS_SELECTORS = [
	`${CLASS_ATTR} > SvelteLiteral[value=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} > Literal[value=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} TemplateElement[value.cooked=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} ArrayExpression > Literal[value=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} ConditionalExpression > Literal.consequent[value=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} ConditionalExpression > Literal.alternate[value=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} LogicalExpression > Literal.right[value=${SCROLL_TOKEN}]`,
	`${CLASS_EXPR} ObjectExpression > Property[computed=false][key.name="scroll"]`,
	`${CLASS_EXPR} ObjectExpression > Property[computed=false] > Literal.key[value=${SCROLL_TOKEN}]`
];

export default defineConfig(
	{ ignores: ['build/', '.svelte-kit/', 'src/lib/gen/'] },
	js.configs.recommended,
	...ts.configs.recommended,
	...svelte.configs.recommended,
	{ languageOptions: { globals: globals.browser } },
	{
		files: ['**/*.svelte', '**/*.svelte.ts'],
		languageOptions: {
			parserOptions: { extraFileExtensions: ['.svelte'], parser: ts.parser }
		}
	},
	{
		files: ['src/**/*.svelte'],
		ignores: ['src/lib/components/ScrollRegion.svelte'],
		rules: {
			'no-restricted-syntax': [
				'error',
				...RAW_SCROLL_CLASS_SELECTORS.map((selector) => ({
					selector,
					message: 'Use ScrollRegion instead of raw class="scroll".'
				})),
				{
					selector: 'SvelteDirective[kind="Class"][key.name.name="scroll"]',
					message: 'Use ScrollRegion instead of class:scroll.'
				}
			]
		}
	},
	prettier,
	...svelte.configs.prettier
);
