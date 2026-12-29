import js from '@eslint/js';
import prettier from 'eslint-config-prettier';
import svelte from 'eslint-plugin-svelte';
import { defineConfig } from 'eslint/config';
import globals from 'globals';
import ts from 'typescript-eslint';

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
				{
					selector:
						'SvelteAttribute[key.name="class"] > SvelteLiteral[value=/(?:^|\\s)scroll(?:\\s|$)/]',
					message: 'Use ScrollRegion instead of raw class="scroll".'
				},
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
