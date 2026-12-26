// nros view: the page. It renders `build/nros/view/<bringup>.json` and
// computes nothing of its own (RFC-0151 D10, R11).
import { render } from './vendor/preact.module.js';
import { html } from './html.js';
import { views, status, workspace, bringup, tab, view, selected, connect, refresh } from './store.js';
import { GraphView } from './graph.js';
import { LaunchTree, Timing, Diagnostics, Details } from './views.js';

const TABS = [
    ['graph', 'Graph'],
    ['tree', 'Launch tree'],
    ['timing', 'Tasks and timing'],
    ['diagnostics', 'Diagnostics'],
];

function Status() {
    const s = status.value;
    const label = s.state === 'ok' ? (s.stale ? 'stale' : 'current') : s.state;
    return html`<span class="status ${s.state} ${s.stale ? 'stale' : ''}" title=${s.message}>
        ${label}
        <button class="link" onClick=${refresh} title="run nros configure and nros dev view-data now">refresh</button>
    </span>`;
}

function Header() {
    const names = Object.keys(views.value);
    const cur = view.value;
    return html`<header>
        <b>nros view</b>
        <span class="muted">${workspace.value}</span>
        ${names.length > 1
            ? html`<select onChange=${(e) => { bringup.value = e.target.value; selected.value = null; }}>
                ${names.map((n) => html`<option selected=${cur && cur.bringup === n}>${n}</option>`)}</select>`
            : html`<span>${names[0] ?? ''}</span>`}
        <nav>${TABS.map(([k, l]) => html`<button class=${tab.value === k ? 'on' : ''} onClick=${() => { tab.value = k; }}>${l}</button>`)}</nav>
        <${Status} />
    </header>`;
}

function Body() {
    const v = view.value;
    const s = status.value;
    if (!v) {
        return html`<main class="empty"><p>${s.state === 'error'
            ? 'No view yet: the last refresh failed.'
            : 'No view yet. Waiting for `nros configure` and `nros dev view-data`…'}</p>
            ${s.message ? html`<pre class="error">${s.message}</pre>` : null}</main>`;
    }
    const Tab = { graph: GraphView, tree: LaunchTree, timing: Timing, diagnostics: Diagnostics }[tab.value];
    return html`<main>
        ${s.state === 'error' ? html`<pre class="error">${s.message}</pre>` : null}
        <div class="pane"><${Tab} view=${v} /></div>
        <${Details} />
    </main>`;
}

function App() {
    return html`<${Header} /><${Body} />`;
}

render(html`<${App} />`, document.getElementById('app'));
connect();
