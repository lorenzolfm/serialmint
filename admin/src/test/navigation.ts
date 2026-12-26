import type { BeforeNavigate } from '$app/navigation';
import { onMount } from 'svelte';

type Guard = (navigation: BeforeNavigate) => void;

const guards = new Set<Guard>();

export function beforeNavigate(guard: Guard): void {
	onMount(() => {
		guards.add(guard);
		return () => guards.delete(guard);
	});
}

export function cancels(type: BeforeNavigate['type']): boolean {
	let cancelled = false;
	const navigation = { type, cancel: () => (cancelled = true) };
	for (const guard of guards) guard(navigation as unknown as BeforeNavigate);
	return cancelled;
}
