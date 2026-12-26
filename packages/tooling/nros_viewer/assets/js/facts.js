// How a fact that may be missing is drawn. The view file states each one as
// {kind: "stated", value} or {kind: "unstated", reason}; the page shows a
// missing one as missing, with its reason, never as a blank.
import { html } from './html.js';
import { editor, openSource } from './store.js';

// Two spellings reach the page, both {kind, value | reason}: the view
// file's `stated` / `unstated`, and nros-rt-views' cells, whose kind is the
// unit (`us`, `ppm`) when there is a value, or `unstated` / `refused`.
export function isFact(v) {
    return !!v && typeof v === 'object' && !Array.isArray(v) && typeof v.kind === 'string'
        && Object.keys(v).every((k) => k === 'kind' || k === 'value' || k === 'reason');
}

function hasValue(f) {
    return 'value' in f;
}

function valueText(f) {
    const unit = f.kind === 'stated' ? '' : ` ${f.kind}`;
    return `${text(f.value)}${unit}`;
}

const MISSING = {
    unstated: 'nobody stated this fact',
    refused: 'the analysis cannot give this value',
};

export function Fact({ f }) {
    if (!isFact(f)) return html`<span>${text(f)}</span>`;
    if (hasValue(f)) return html`<span>${valueText(f)}</span>`;
    return html`<span class="unstated" title=${f.reason || MISSING[f.kind] || ''}>${f.kind}</span>`;
}

export function text(v) {
    if (v === null || v === undefined) return '—';
    if (isFact(v)) return hasValue(v) ? valueText(v) : `(${v.kind})`;
    if (Array.isArray(v)) return v.map(text).join(', ');
    if (typeof v === 'object') return JSON.stringify(v);
    return String(v);
}

// An origin: a link that opens the line when both halves are stated, else
// each missing half with the reason it is missing.
export function Origin({ o }) {
    if (!o) return null;
    const file = o.file, line = o.line;
    if (file?.kind === 'stated') {
        const ln = line?.kind === 'stated' ? line.value : null;
        const label = ln ? `${file.value}:${ln}` : file.value;
        return html`<div class="origin">
            ${editor.value
                ? html`<button class="link" onClick=${() => openSource(file.value, ln || 1)}>${label}</button>`
                : html`<code>${label}</code>`}
            ${ln ? null : html`<div class="reason">line: ${line?.reason}</div>`}
        </div>`;
    }
    const reasons = [...new Set([file?.reason, line?.reason].filter(Boolean))];
    return html`<div class="origin"><span class="unstated">source unstated</span>
        ${reasons.map((r) => html`<div class="reason">${r}</div>`)}</div>`;
}
