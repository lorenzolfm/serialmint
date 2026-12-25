import type { Handle } from '@sveltejs/kit/hooks';

export const handle: Handle = ({ event, resolve }) =>
	resolve(event, {
		transformPageChunk: ({ html }) =>
			html.indexOf('<title>') !== html.lastIndexOf('<title>')
				? html.replace('\t\t<title>serialmint admin</title>\n', '')
				: html
	});
