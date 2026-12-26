// The page's state: what the server last served, and what the user picked.
// Everything drawn comes from the view file; nothing here computes a fact.
import { signal, computed } from './vendor/signals.module.js';

export const views = signal({});
export const status = signal({ state: 'starting', message: '', stale: false });
export const editor = signal(false);
export const workspace = signal('');
export const bringup = signal(null);
export const tab = signal('graph');
export const selected = signal(null);

export const view = computed(() => {
    const all = views.value;
    const names = Object.keys(all);
    const name = bringup.value && all[bringup.value] ? bringup.value : names[0];
    return name ? all[name] : null;
});

export async function load() {
    const r = await fetch('/api/state');
    if (!r.ok) return;
    const s = await r.json();
    views.value = s.views || {};
    status.value = s.status;
    editor.value = s.editor;
    workspace.value = s.workspace;
}

// The server says what changed; the page reads the state again.
export function connect() {
    load();
    const es = new EventSource('/api/events');
    es.addEventListener('update', () => load());
    es.onerror = () => { status.value = { ...status.value, state: 'disconnected' }; };
    es.onopen = () => load();
}

export async function openSource(file, line) {
    const r = await fetch('/api/open', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ file, line }),
    });
    if (!r.ok) {
        const e = await r.json().catch(() => ({ error: r.statusText }));
        alert(e.error);
    }
}

export async function refresh() {
    await fetch('/api/refresh', { method: 'POST' });
}
