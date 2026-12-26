// The launch tree, the real-time views, the diagnostics and the details of
// what is selected. Each draws a part of the view file as it is.
import { html } from './html.js';
import { selected } from './store.js';
import { Fact, Origin, text, isFact } from './facts.js';

function pick(kind, record) {
    selected.value = { kind, record };
}

// --- launch tree ---------------------------------------------------------

export function LaunchTree({ view }) {
    const scopes = view.launch_tree || [];
    const nodes = Object.fromEntries((view.graph?.nodes || []).map((n) => [n.id, n]));
    const kids = {};
    for (const s of scopes) (kids[s.parent ?? ''] ||= []).push(s);
    const Scope = ({ s }) => html`<li>
        <button class="link scope" onClick=${() => pick('scope', s)}>${s.id}</button>
        ${s.ns ? html`<span class="muted"> ns ${s.ns}</span>` : null}
        <ul>
            ${s.nodes.map((id) => html`<li><button class="link" onClick=${() => pick('node', nodes[id])}>${id}</button>
                <span class="muted"> ${nodes[id]?.pkg ?? ''} ${nodes[id]?.exec ?? nodes[id]?.plugin ?? ''}</span></li>`)}
            ${(kids[s.id] || []).map((c) => html`<${Scope} s=${c} />`)}
        </ul>
    </li>`;
    const roots = scopes.filter((s) => !s.parent || !scopes.some((x) => x.id === s.parent));
    return html`<ul class="tree">${roots.map((s) => html`<${Scope} s=${s} />`)}</ul>`;
}

// --- timing --------------------------------------------------------------

function Cell({ v }) {
    if (isFact(v)) return html`<${Fact} f=${v} />`;
    return html`<span>${text(v)}</span>`;
}

function Rows({ rows, cols }) {
    if (!rows?.length) return html`<p class="muted">none</p>`;
    return html`<table class="grid">
        <thead><tr>${cols.map((c) => html`<th>${c}</th>`)}</tr></thead>
        <tbody>${rows.map((r) => html`<tr class=${r.verdict ? `v-${r.verdict}` : ''}>
            ${cols.map((c) => html`<td><${Cell} v=${r[c]} /></td>`)}</tr>`)}</tbody>
    </table>`;
}

function Image({ img }) {
    const head = html`<h3>${img.image} <span class="badge ${img.status}">${img.status}</span>
        <span class="muted"> ${img.dir}</span></h3>`;
    if (img.status !== 'current') return html`<section>${head}<p class="reason">${img.reason}</p></section>`;
    const cores = img.levels?.cores || [];
    return html`<section>
        ${head}
        ${img.earlier_run ? html`<p class="reason">the last run for this image stopped before the real-time compiler ran: these levels are from an earlier run</p>` : null}
        <h4>Response times</h4>
        <${Rows} rows=${img.table?.rows} cols=${['callback', 'node', 'c', 't', 'j', 'd', 'b', 'r', 'slack', 'rule', 'verdict']} />
        <h4>Levels</h4>
        ${img.levels?.refused ? html`<p class="reason">${img.levels.refused}</p>` : null}
        ${cores.map((c) => html`<div><b>core ${text(c.core)}</b> <span class="muted">${text(c.method)}</span>
            <${Rows} rows=${c.levels} cols=${['index', 'priority', 'classes', 'nodes', 'callbacks']} /></div>`)}
        <h4>Utilisation</h4>
        <details><summary>as the view states it</summary><pre>${JSON.stringify(img.util, null, 2)}</pre></details>
        <h4>Event chains</h4>
        <details><summary>as the view states it</summary><pre>${JSON.stringify(img.chains, null, 2)}</pre></details>
        <h4>Findings</h4>
        ${(img.findings || []).length
            ? html`<ul>${img.findings.map((f) => html`<li>
                <b>${f.level ?? ''} ${f.code ?? ''}</b> ${f.subject ? `${f.subject}: ` : ''}${f.message}
                ${f.help ? html`<div class="muted">${f.help}</div>` : null}</li>`)}</ul>`
            : html`<p class="muted">none</p>`}
    </section>`;
}

export function Timing({ view }) {
    const t = view.timing;
    if (!t) return null;
    if (t.kind !== 'stated') return html`<p class="reason">${t.reason}</p>`;
    return html`<div>${t.value.map((img) => html`<${Image} img=${img} />`)}</div>`;
}

// --- diagnostics ---------------------------------------------------------

// `nodes.<name>.…` names a node; select it when the graph has one.
function nodeOf(view, at) {
    const m = /^nodes\.([^.]+)/.exec(at || '');
    if (!m) return null;
    return (view.graph?.nodes || []).find((n) => n.id === `/${m[1]}` || n.id.endsWith(`/${m[1]}`)) || null;
}

export function Diagnostics({ view }) {
    const ds = view.diagnostics || [];
    if (!ds.length) return html`<p class="muted">no diagnostics</p>`;
    return html`<ul class="diags">${ds.map((d) => {
        const n = nodeOf(view, d.at);
        return html`<li>
            <span class="muted">${d.source}</span> ${d.text}
            ${d.at ? html` <span class="muted">at</span> ${n
                ? html`<button class="link" onClick=${() => pick('node', n)}>${d.at}</button>`
                : html`<code>${d.at}</code>`}` : null}
        </li>`;
    })}</ul>`;
}

// --- details -------------------------------------------------------------

export function Details() {
    const s = selected.value;
    if (!s) return html`<aside class="details"><p class="muted">Select a node, a channel or a wire.</p></aside>`;
    const r = s.record || {};
    const rows = Object.entries(r).filter(([k]) => !['origin', 'from', 'to'].includes(k));
    const ends = (label, list) => list?.length
        ? html`<h4>${label}</h4><ul>${list.map((e) => html`<li><code>${e.ref}</code><${Origin} o=${e.origin} /></li>`)}</ul>`
        : null;
    return html`<aside class="details">
        <h3>${s.kind}</h3>
        <table class="kv">${rows.map(([k, v]) => html`<tr><th>${k}</th><td><${Cell} v=${v} /></td></tr>`)}</table>
        ${r.origin ? html`<h4>Source</h4><${Origin} o=${r.origin} />` : null}
        ${ends(s.kind === 'topic' ? 'Publishers' : 'Servers', r.from)}
        ${ends(s.kind === 'topic' ? 'Subscribers' : 'Clients', r.to)}
    </aside>`;
}
