<script lang="ts">
	import type { Snippet } from 'svelte';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { failureOf } from '#lib/api/failure.ts';
	import PasswordForm from '#lib/components/PasswordForm.svelte';
	import SignIn from '#lib/components/SignIn.svelte';
	import { short } from '#lib/format.ts';
	import { PAGES } from '#lib/pages.ts';
	import { notice } from '#lib/state/notice.svelte.ts';
	import type { Told } from '#lib/state/notice.svelte.ts';
	import { session } from '#lib/state/session.svelte.ts';
	import type { SessionStatus } from '#lib/state/session.svelte.ts';

	const SPOKEN_FOR_MILLISECONDS = 7_000;

	const TITLES: Readonly<Record<SessionStatus, string | null>> = {
		restoring: 'Opening',
		'signed-out': null,
		'must-change-password': 'Choose a new password',
		'signed-in': null,
		unreachable: 'Admin unavailable'
	};

	let { children }: { children: Snippet } = $props();
	let leaving = $state(false);

	let pages = $derived(PAGES.filter(({ needs }) => needs.every((method) => session.can(method))));
	let title = $derived(TITLES[session.status]);

	$effect(() => {
		if (notice.spoken === null) return;
		const timer = setTimeout(() => notice.hush(), SPOKEN_FOR_MILLISECONDS);
		return () => clearTimeout(timer);
	});

	async function leave() {
		leaving = true;
		try {
			await session.signOut();
		} catch (error) {
			if (session.status !== 'signed-out') {
				notice.fail(`You are still signed in. ${failureOf(error).message}`);
			}
		} finally {
			leaving = false;
		}
	}
</script>

<svelte:head>
	{#if title !== null}
		<title>{title} · serialmint admin</title>
	{/if}
</svelte:head>

{#snippet told()}
	{#if notice.told !== null}
		<p class="banner {notice.told.tone} between">
			<span>{notice.told.text}</span>
			<button type="button" class="quiet compact" onclick={() => notice.clear()}> Dismiss </button>
		</p>
	{/if}
{/snippet}

{#snippet spoken(tone: Told['tone'])}
	{#key notice.spoken}
		{#if notice.spoken?.tone === tone}<p>{notice.spoken.text}</p>{/if}
	{/key}
{/snippet}

<div class="hush" role="status" aria-atomic="true">{@render spoken('good')}</div>
<div class="hush" role="alert" aria-atomic="true">{@render spoken('bad')}</div>

{#if session.status === 'signed-in'}
	<a class="skip" href="#main">Skip to content</a>
	<div class="frame">
		<aside>
			<p class="brand">serialmint <span>admin</span></p>
			<nav aria-label="Admin">
				<ul>
					{#each pages as { path, label } (path)}
						<li>
							<a
								href={resolve(path)}
								aria-current={page.url.pathname === resolve(path) ? 'page' : undefined}
							>
								{label}
							</a>
						</li>
					{/each}
				</ul>
			</nav>
			<div class="who">
				<span class="serial" title={session.who?.publicId}>
					{short(session.who?.publicId ?? '')}
				</span>
				<button type="button" class="compact" disabled={leaving} onclick={() => void leave()}>
					Sign out
				</button>
			</div>
		</aside>
		<main id="main" tabindex="-1">
			{@render told()}
			{@render children()}
		</main>
	</div>
{:else if session.status === 'must-change-password'}
	<main class="alone">
		<div class="card stack">
			<p class="brand">serialmint <span>admin</span></p>
			<h1>Choose a new password</h1>
			{@render told()}
			<p class="soft">Your password was set by someone else, so replace it before you go on.</p>
			<PasswordForm onchanged={() => session.identify()} />
			<button type="button" class="quiet" disabled={leaving} onclick={() => void leave()}>
				Sign out
			</button>
		</div>
	</main>
{:else if session.status === 'signed-out'}
	<SignIn />
{:else if session.status === 'unreachable'}
	<main class="alone">
		<div class="card stack">
			<p class="brand">serialmint <span>admin</span></p>
			<h1>Admin unavailable</h1>
			<p class="banner bad" role="alert">{session.problem}</p>
			<div class="row">
				<button type="button" class="primary" onclick={() => void session.restore()}>
					Try again
				</button>
				<button type="button" onclick={() => session.end(null)}>Sign in again</button>
			</div>
		</div>
	</main>
{:else}
	<main class="alone" aria-busy="true"><p role="status" class="soft">Opening the admin…</p></main>
{/if}

<style>
	.skip {
		--copper: var(--rail-copper);
		position: absolute;
		left: -999px;
		z-index: 1;
		padding: 12px;
		background: var(--surface);
	}
	.skip:focus {
		left: 8px;
		top: 8px;
	}
	.frame {
		display: grid;
		grid-template-columns: 220px minmax(0, 1fr);
		min-height: 100dvh;
	}
	aside {
		color-scheme: dark;
		--copper: var(--rail-copper);
		position: sticky;
		top: 0;
		display: flex;
		flex-direction: column;
		height: 100dvh;
		padding: 24px 12px 16px;
		background: var(--rail);
		color: var(--rail-ink);
		overflow-y: auto;
	}
	.brand {
		font: 400 20px / 1.1 var(--display);
		white-space: nowrap;
	}
	aside .brand {
		padding: 0 12px;
	}
	.brand span {
		color: var(--copper);
	}
	nav {
		flex: 1;
		margin-top: 28px;
	}
	nav a {
		display: flex;
		align-items: center;
		min-height: 40px;
		padding: 0 12px;
		border-radius: 8px;
		color: var(--rail-soft);
		font-weight: 600;
		font-size: 14px;
		text-decoration: none;
	}
	nav a:hover {
		color: var(--rail-ink);
	}
	nav a[aria-current='page'] {
		background: var(--rail-raised);
		color: #ffffff;
	}
	.who {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding: 12px 0 0 12px;
		color: var(--rail-soft);
		font-size: 13px;
	}
	.who .serial {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.who button {
		flex: none;
		border-color: #4d7a71;
		background: transparent;
		color: var(--rail-ink);
	}
	.who button:hover:not(:disabled) {
		background: var(--rail-raised);
	}
	.frame main {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 24px;
		align-content: start;
		width: 100%;
		max-width: 1240px;
		padding: 36px 32px 64px;
	}
	main:focus {
		outline: none;
	}
	.alone {
		display: grid;
		place-items: center;
		min-height: 100dvh;
		padding: 24px;
	}
	.alone .card {
		width: min(440px, 100%);
		padding: 28px;
	}
	@media (max-width: 800px) {
		.frame {
			display: block;
		}
		aside {
			position: static;
			height: auto;
			padding: 14px 16px 8px;
			display: grid;
			grid-template-columns: 1fr auto;
			align-items: center;
			gap: 10px;
		}
		aside .brand,
		.who {
			padding: 0;
		}
		.who .serial {
			display: none;
		}
		nav {
			grid-column: 1 / -1;
			grid-row: 2;
			margin: 0 -16px;
			overflow-x: auto;
		}
		nav ul {
			display: flex;
			padding: 0 8px;
		}
		nav a {
			white-space: nowrap;
		}
		.frame main {
			padding: 24px 16px 48px;
		}
	}
</style>
