import type { Handle } from '@sveltejs/kit/hooks';

const FALLBACK = '<title>serialmint admin</title>';

export const handle: Handle = ({ event, resolve }) =>
	resolve(event, {
		transformPageChunk: ({ html }) =>
			html.includes('<title>') ? html : html.replace('</head>', `\t${FALLBACK}\n\t</head>`)
	});
