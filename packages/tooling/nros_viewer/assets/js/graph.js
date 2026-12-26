// The graph: nodes, and the topics, services and actions between them, laid
// out with ELK and drawn with cytoscape as a preset layout, the way
// play_launch's graph view does it. A wire a contract declares is solid; a
// name only a remap gives is dashed, with no direction.
import { useEffect, useRef, useState } from './vendor/hooks.module.js';
import cytoscape from './vendor/cytoscape.esm.min.js';
import ELK from './vendor/elk.bundled.esm.js';
import { html } from './html.js';
import { selected } from './store.js';

const elk = new ELK();

// The view's graph as cytoscape elements. Each carries the view's own
// record, so a click shows exactly what the file says.
// One size per element, the one ELK lays out and cytoscape draws.
function sized(n) {
    const lines = n.data.label.split('\n');
    n.data.w = 24 + 6.5 * Math.max(...lines.map((l) => l.length));
    n.data.h = 16 + 13 * lines.length;
    return n;
}

export function elements(g) {
    const nodes = [], edges = [];
    const nodeIds = new Set();
    for (const n of g.nodes || []) {
        const label = n.name?.kind === 'stated' ? n.name.value : n.id;
        nodes.push({ data: { id: `n:${n.id}`, label, kind: 'node', record: n } });
        nodeIds.add(n.id);
    }
    const channels = (list, kind) => {
        for (const c of list || []) {
            const id = `${kind}:${c.name}`;
            nodes.push({ data: { id, label: `${c.name}\n${c.type}`, kind, record: { ...c, kind } } });
            for (const e of c.from || []) {
                if (e.node && nodeIds.has(e.node)) {
                    edges.push({ data: { id: `${id}<${e.ref}`, source: `n:${e.node}`, target: id, basis: c.basis, record: e } });
                }
            }
            for (const e of c.to || []) {
                if (e.node && nodeIds.has(e.node)) {
                    edges.push({ data: { id: `${id}>${e.ref}`, source: id, target: `n:${e.node}`, basis: c.basis, record: e } });
                }
            }
        }
    };
    channels(g.topics, 'topic');
    channels(g.services, 'service');
    channels(g.actions, 'action');
    const named = new Set(nodes.map((n) => n.data.id));
    for (const r of g.remaps || []) {
        const target = ['topic', 'service', 'action'].map((k) => `${k}:${r.to}`).find((id) => named.has(id))
            || `remap:${r.to}`;
        if (!named.has(target)) {
            nodes.push({ data: { id: target, label: r.to, kind: 'remap', record: { name: r.to, kind: 'remap name' } } });
            named.add(target);
        }
        edges.push({ data: { id: `remap:${r.node}:${r.from}`, source: `n:${r.node}`, target, basis: 'remap', record: { ...r, kind: 'remap' } } });
    }
    return { nodes: nodes.map(sized), edges };
}

const style = [
    { selector: 'node', style: { label: 'data(label)', 'text-wrap': 'wrap', 'font-size': 10, 'text-valign': 'center', 'text-halign': 'center', width: 'data(w)', height: 'data(h)', shape: 'round-rectangle', 'background-color': '#cfe8cf', color: '#111', 'border-width': 1, 'border-color': '#456' } },
    { selector: 'node[kind = "topic"]', style: { shape: 'ellipse', 'background-color': '#dfe9f7' } },
    { selector: 'node[kind = "service"]', style: { shape: 'diamond', 'background-color': '#f7ecd9' } },
    { selector: 'node[kind = "action"]', style: { shape: 'hexagon', 'background-color': '#eadff7' } },
    { selector: 'node[kind = "remap"]', style: { shape: 'ellipse', 'background-color': '#fff', 'border-style': 'dashed' } },
    { selector: 'node[kind = "node"]', style: { 'background-color': '#cfe8cf', 'font-weight': 'bold' } },
    { selector: 'edge', style: { width: 1.5, 'curve-style': 'bezier', 'target-arrow-shape': 'triangle', 'line-color': '#678', 'target-arrow-color': '#678' } },
    { selector: 'edge[basis = "remap"]', style: { 'line-style': 'dashed', 'target-arrow-shape': 'none' } },
    { selector: ':selected', style: { 'border-width': 3, 'border-color': '#d33', 'line-color': '#d33', 'target-arrow-color': '#d33' } },
];

async function layout(els) {
    const g = {
        id: 'root',
        layoutOptions: { 'elk.algorithm': 'layered', 'elk.direction': 'RIGHT', 'elk.spacing.nodeNode': '30', 'elk.layered.spacing.nodeNodeBetweenLayers': '60' },
        children: els.nodes.map((n) => ({ id: n.data.id, width: n.data.w, height: n.data.h })),
        edges: els.edges.map((e) => ({ id: e.data.id, sources: [e.data.source], targets: [e.data.target] })),
    };
    const out = await elk.layout(g);
    const pos = {};
    for (const c of out.children || []) pos[c.id] = { x: c.x + c.width / 2, y: c.y + c.height / 2 };
    return pos;
}

export function GraphView({ view }) {
    const box = useRef(null);
    const cyRef = useRef(null);
    const [err, setErr] = useState(null);
    useEffect(() => {
        let dead = false;
        setErr(null);
        const els = elements(view.graph || {});
        layout(els).then((pos) => {
            if (dead || !box.current) return;
            cyRef.current?.destroy();
            const cy = cytoscape({
                container: box.current,
                elements: [...els.nodes.map((n) => ({ ...n, position: pos[n.data.id] || { x: 0, y: 0 } })), ...els.edges],
                layout: { name: 'preset' },
                style,
            });
            cy.on('tap', 'node, edge', (ev) => {
                const d = ev.target.data();
                selected.value = { kind: d.kind || (d.basis === 'remap' ? 'remap' : 'endpoint'), record: d.record };
            });
            cy.on('tap', (ev) => { if (ev.target === cy) selected.value = null; });
            cyRef.current = cy;
            // Fit once the container has its final size.
            requestAnimationFrame(() => { cy.resize(); cy.fit(undefined, 30); });
        }).catch((e) => { if (!dead) setErr(`the graph could not be drawn: ${e?.message || e}`); });
        return () => { dead = true; };
    }, [view]);
    useEffect(() => () => cyRef.current?.destroy(), []);
    const g = view.graph || {};
    const counts = `${(g.nodes || []).length} nodes · ${(g.topics || []).length} topics · ${(g.services || []).length} services · ${(g.actions || []).length} actions · ${(g.remaps || []).length} remaps`;
    return html`<div class="graph-wrap">
        <div class="legend">${counts} — solid: declared by a contract · dashed: named only by a remap, direction unstated</div>
        ${err ? html`<pre class="error">${err}</pre>` : null}
        <div class="graph" ref=${box}></div>
    </div>`;
}
