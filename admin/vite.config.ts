import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vitest/config';

const service = '/serialmint.admin.v1.AdminService/';
const upstream = process.env.SERIALMINT_ADMIN_GRPC ?? 'http://127.0.0.1:50052';

export default defineConfig({
	resolve: { conditions: process.env.VITEST ? ['browser'] : undefined },
	server: { proxy: { [service]: upstream } },
	test: {
		environment: 'happy-dom',
		setupFiles: ['src/test/setup.ts']
	},
	plugins: [
		sveltekit({
			compilerOptions: {
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			adapter: adapter({ fallback: '404.html', precompress: true }),
			csp: {
				mode: 'hash',
				directives: {
					'default-src': ['none'],
					'script-src': ['self'],
					'style-src': ['self'],
					'style-src-attr': ['unsafe-inline'],
					'img-src': ['self', 'data:'],
					'font-src': ['self'],
					'connect-src': ['self'],
					'base-uri': ['none'],
					'form-action': ['none']
				}
			}
		})
	]
});
