use anyhow::Result;
use lattice_core::{
    Edge, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot, Node, ServiceDescriptor,
    ServiceKind,
};
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_MAX_HTML_NODES: usize = 400;
const DATA_PLACEHOLDER: &str = "/*__LATTICE_DATA__*/null";

/// Exports a [`GraphSnapshot`] as a self-contained, zero-CDN Microfrontend HTML explorer (`graph.html`).
#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlExporter;

impl GraphExporter for HtmlExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.html".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 30,
            capabilities: vec![
                "html".to_string(),
                "mfe".to_string(),
                "interactive".to_string(),
            ],
        }
    }

    fn format_id(&self) -> &'static str {
        "html"
    }

    fn export(&self, snap: &GraphSnapshot, opts: &ExportOptions) -> Result<ExportBundle> {
        let max_nodes = opts.max_html_nodes.unwrap_or(DEFAULT_MAX_HTML_NODES);
        let (node_subset, link_subset) = select_top_degree_subgraph(snap, max_nodes);

        let payload = serde_json::json!({
            "stats": &snap.stats,
            "nodes": node_subset,
            "links": link_subset,
            "communities": &snap.communities,
            "god_nodes": &snap.god_nodes,
            "surprising_bridges": &snap.surprising_bridges,
            "import_cycles": &snap.import_cycles,
            "diagnostics": &snap.diagnostics,
            "diff": &opts.diff,
        });
        let json_data = serde_json::to_string(&payload)?.replace("</", "<\\/");
        let html = HTML_TEMPLATE.replacen(DATA_PLACEHOLDER, &json_data, 1);

        Ok(ExportBundle::Single {
            filename: "graph.html".to_string(),
            bytes: html.into_bytes(),
        })
    }
}

/// Select the top `max_nodes` nodes sorted descending by total degree `(in + out)`
/// with deterministic tie-breaking by ascending `node.id` (equivalent to descending `(degree, Reverse(&node.id))`),
/// then filter `snap.links` to edges whose both endpoints are kept.
pub(crate) fn select_top_degree_subgraph<'a>(
    snap: &'a GraphSnapshot,
    max_nodes: usize,
) -> (Vec<&'a Node>, Vec<&'a Edge>) {
    let mut degree_by_id: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &snap.links {
        *degree_by_id.entry(e.source.as_str()).or_insert(0) += 1;
        *degree_by_id.entry(e.target.as_str()).or_insert(0) += 1;
    }

    let mut indices: Vec<usize> = (0..snap.nodes.len()).collect();
    indices.sort_by(|&a, &b| {
        let deg_a = degree_by_id
            .get(snap.nodes[a].id.as_str())
            .copied()
            .unwrap_or(0);
        let deg_b = degree_by_id
            .get(snap.nodes[b].id.as_str())
            .copied()
            .unwrap_or(0);
        deg_b
            .cmp(&deg_a)
            .then_with(|| snap.nodes[a].id.cmp(&snap.nodes[b].id))
    });
    indices.truncate(max_nodes);

    let node_subset: Vec<&'a Node> = indices.into_iter().map(|idx| &snap.nodes[idx]).collect();
    let kept: BTreeSet<&str> = node_subset.iter().map(|n| n.id.as_str()).collect();
    let link_subset: Vec<&'a Edge> = snap
        .links
        .iter()
        .filter(|e| kept.contains(e.source.as_str()) && kept.contains(e.target.as_str()))
        .collect();

    (node_subset, link_subset)
}

const HTML_TEMPLATE: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Lattice Knowledge Graph</title>
<style>
  * { box-sizing: border-box; }
  :root {
    --bg: #0b1020;
    --panel: #0f172a;
    --border: #1e293b;
    --text: #e2e8f0;
    --muted: #94a3b8;
    --accent: #38bdf8;
    --danger: #fb7185;
    --ok: #34d399;
    --warn: #fbbf24;
  }
  body {
    margin: 0;
    background: var(--bg);
    color: var(--text);
    font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    display: flex;
    flex-direction: column;
    height: 100vh;
    overflow: hidden;
  }
  header.shell-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 10px 16px;
    background: var(--panel);
    border-bottom: 1px solid var(--border);
    flex-shrink: 0;
  }
  .brand { display: flex; align-items: center; gap: 12px; }
  header.shell-header h1 {
    font-size: 15px;
    margin: 0;
    letter-spacing: 0.06em;
    color: var(--accent);
  }
  nav.shell-tabs { display: flex; gap: 6px; }
  nav.shell-tabs button {
    background: transparent;
    color: var(--muted);
    border: 1px solid transparent;
    border-radius: 6px;
    padding: 6px 12px;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }
  nav.shell-tabs button:hover { color: var(--text); background: #1e293b; }
  nav.shell-tabs button.active {
    color: #020617;
    background: var(--accent);
    border-color: var(--accent);
  }
  .stats-badge {
    font-size: 12px;
    color: var(--muted);
    background: #020617;
    border: 1px solid var(--border);
    padding: 5px 10px;
    border-radius: 999px;
    white-space: nowrap;
  }
  .stats-badge b { color: var(--text); }
  main.shell-stage {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  .mfe-panel {
    display: none;
    width: 100%;
    height: 100%;
  }
  .mfe-panel.active { display: block; }
</style>
</head>
<body>
<header class="shell-header">
  <div class="brand">
    <h1>LATTICE GRAPH</h1>
    <nav class="shell-tabs" role="tablist">
      <button type="button" data-tab="canvas" class="active">Canvas</button>
      <button type="button" data-tab="communities">Communities</button>
      <button type="button" data-tab="impact">Impact</button>
      <button type="button" data-tab="diff">Diff &amp; Diagnostics</button>
    </nav>
  </div>
  <div class="stats-badge" id="stats-badge"></div>
</header>
<main class="shell-stage">
  <lattice-canvas class="mfe-panel active" data-panel="canvas"></lattice-canvas>
  <lattice-communities class="mfe-panel" data-panel="communities"></lattice-communities>
  <lattice-impact class="mfe-panel" data-panel="impact"></lattice-impact>
  <lattice-diff class="mfe-panel" data-panel="diff"></lattice-diff>
</main>

<script>
const DATA = /*__LATTICE_DATA__*/null;
const PALETTE = ['#38bdf8','#34d399','#f472b6','#fbbf24','#a78bfa','#fb7185','#2dd4bf','#f97316'];

function escapeHtml(val) {
  return String(val ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

class LatticeBus extends EventTarget {
  emit(type, detail) {
    this.dispatchEvent(new CustomEvent(type, { detail }));
  }
  on(type, handler) {
    this.addEventListener(type, handler);
    return () => this.removeEventListener(type, handler);
  }
}
window.LatticeBus = new LatticeBus();

const SHARED_MFE_STYLES = `
  * { box-sizing: border-box; }
  :host { display: block; width: 100%; height: 100%; color: #e2e8f0; font-family: system-ui, -apple-system, sans-serif; }
  .fault-boundary {
    margin: 24px;
    padding: 16px 20px;
    border: 1px solid #fb7185;
    border-radius: 8px;
    background: rgba(251, 113, 133, 0.1);
    color: #fecdd3;
    font-size: 13px;
  }
  .fault-boundary strong { color: #fb7185; display: block; margin-bottom: 6px; }
  .pane { height: 100%; overflow-y: auto; padding: 20px; background: #0b1020; }
  h2 { font-size: 15px; margin: 0 0 12px; color: #38bdf8; letter-spacing: 0.03em; }
  h3 { font-size: 13px; margin: 18px 0 8px; color: #cbd5e1; }
  .card-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(280px, 1fr)); gap: 12px; }
  .card {
    background: #0f172a;
    border: 1px solid #1e293b;
    border-radius: 8px;
    padding: 12px 14px;
  }
  .card:hover { border-color: #334155; }
  .badge {
    display: inline-block;
    padding: 2px 7px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    background: #1e293b;
    color: #cbd5e1;
  }
  .badge.extracted { background: rgba(52, 211, 153, 0.16); color: #34d399; }
  .badge.inferred { background: rgba(251, 191, 36, 0.16); color: #fbbf24; }
  .badge.ambiguous { background: rgba(251, 113, 133, 0.16); color: #fb7185; }
  .meta { font-size: 11px; color: #94a3b8; margin-top: 4px; }
  .btn {
    background: #1e293b;
    color: #e2e8f0;
    border: 1px solid #334155;
    border-radius: 6px;
    padding: 4px 9px;
    font-size: 11px;
    cursor: pointer;
  }
  .btn:hover { background: #334155; }
  table { width: 100%; border-collapse: collapse; font-size: 12px; background: #0f172a; border: 1px solid #1e293b; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #1e293b; }
  th { color: #94a3b8; font-weight: 600; background: #020617; }
  .empty { color: #64748b; font-size: 13px; padding: 14px 0; }
`;

class LatticeCanvasElement extends HTMLElement {
  constructor() {
    super();
    this.attachShadow({ mode: 'open' });
    this.selectedId = null;
    this.focusedCommunity = null;
    this.unsubs = [];
    this.rafId = null;
  }
  renderFault(err) {
    this.shadowRoot.innerHTML = `<style>${SHARED_MFE_STYLES}</style><div class="fault-boundary"><strong>Canvas MFE Fault</strong>${escapeHtml(err && err.message ? err.message : String(err))}</div>`;
  }
  connectedCallback() {
    try {
      this.init();
    } catch (err) {
      this.renderFault(err);
    }
  }
  disconnectedCallback() {
    if (this.rafId !== null) cancelAnimationFrame(this.rafId);
    for (const unsub of this.unsubs) unsub();
    this.unsubs = [];
  }
  init() {
    this.shadowRoot.innerHTML = `
      <style>
        ${SHARED_MFE_STYLES}
        .layout { display: flex; width: 100%; height: 100%; }
        aside { width: 320px; border-right: 1px solid #1e293b; padding: 14px; overflow-y: auto; background: #0f172a; flex-shrink: 0; }
        .stage { flex: 1; position: relative; min-width: 0; }
        canvas { width: 100%; height: 100%; display: block; cursor: crosshair; }
        input { width: 100%; padding: 8px 10px; border-radius: 6px; border: 1px solid #334155; background: #020617; color: #f8fafc; margin-bottom: 10px; }
        .filter-row { display: flex; justify-content: space-between; align-items: center; margin-bottom: 10px; font-size: 11px; color: #94a3b8; }
        .item { padding: 7px 8px; border-radius: 6px; cursor: pointer; font-size: 12px; border: 1px solid transparent; margin-bottom: 4px; }
        .item:hover, .item.sel { background: #1e293b; border-color: #38bdf8; }
        .hud {
          position: absolute; right: 14px; bottom: 14px; max-width: 320px;
          background: rgba(15, 23, 42, 0.92); border: 1px solid #334155;
          border-radius: 8px; padding: 10px 12px; font-size: 12px;
        }
      </style>
      <div class="layout">
        <aside>
          <input id="search" placeholder="Filter nodes or files..." />
          <div class="filter-row">
            <span id="scope-label">All communities</span>
            <button class="btn" id="clear-scope" style="display:none">Reset</button>
          </div>
          <div id="list"></div>
        </aside>
        <div class="stage">
          <canvas id="c"></canvas>
          <div class="hud" id="hud" style="display:none"></div>
        </div>
      </div>
    `;

    const rawNodes = Array.isArray(DATA?.nodes) ? DATA.nodes : [];
    const rawLinks = Array.isArray(DATA?.links) ? DATA.links : [];
    const nodes = rawNodes.map((n, i) => {
      const angle = (i / Math.max(1, rawNodes.length)) * Math.PI * 2;
      const r = 140 + ((n.community || 0) % 5) * 45;
      return { ...n, x: Math.cos(angle) * r, y: Math.sin(angle) * r, vx: 0, vy: 0 };
    });
    const byId = new Map(nodes.map(n => [n.id, n]));
    const links = rawLinks.map(l => ({ ...l, s: byId.get(l.source), t: byId.get(l.target) })).filter(l => l.s && l.t);

    const canvas = this.shadowRoot.getElementById('c');
    const ctx = canvas.getContext('2d');
    const listEl = this.shadowRoot.getElementById('list');
    const searchEl = this.shadowRoot.getElementById('search');
    const hudEl = this.shadowRoot.getElementById('hud');
    const scopeEl = this.shadowRoot.getElementById('scope-label');
    const clearScopeBtn = this.shadowRoot.getElementById('clear-scope');

    const updateHud = () => {
      const sel = this.selectedId ? byId.get(this.selectedId) : null;
      if (!sel) {
        hudEl.style.display = 'none';
        return;
      }
      hudEl.style.display = 'block';
      hudEl.innerHTML = `
        <div><b>${escapeHtml(sel.label)}</b> <span class="badge">${escapeHtml(sel.kind)}</span></div>
        <div class="meta">${escapeHtml(sel.source_file)}:${escapeHtml(sel.line)} · ${escapeHtml(sel.language)}</div>
        <div style="margin-top:8px"><button class="btn" id="hud-impact">Inspect Impact</button></div>
      `;
      const btn = hudEl.querySelector('#hud-impact');
      if (btn) btn.onclick = () => window.LatticeBus.emit('show-impact', { nodeId: sel.id });
    };

    const renderList = () => {
      const ql = (searchEl.value || '').toLowerCase();
      const filtered = nodes.filter(n => {
        if (this.focusedCommunity !== null && n.community !== this.focusedCommunity) return false;
        return !ql || String(n.label).toLowerCase().includes(ql) || String(n.source_file).toLowerCase().includes(ql);
      }).slice(0, 100);
      listEl.innerHTML = filtered.map(n => `
        <div class="item ${this.selectedId === n.id ? 'sel' : ''}" data-id="${escapeHtml(n.id)}">
          <b>${escapeHtml(n.label)}</b>
          <div class="meta">${escapeHtml(n.kind)} · ${escapeHtml(n.source_file)}:${escapeHtml(n.line)}</div>
        </div>
      `).join('');
      listEl.querySelectorAll('.item').forEach(el => {
        el.onclick = () => {
          this.selectedId = el.dataset.id;
          window.LatticeBus.emit('select-node', { nodeId: this.selectedId });
          renderList();
          updateHud();
        };
      });
    };

    searchEl.oninput = () => renderList();
    clearScopeBtn.onclick = () => {
      this.focusedCommunity = null;
      scopeEl.textContent = 'All communities';
      clearScopeBtn.style.display = 'none';
      renderList();
    };

    this.unsubs.push(window.LatticeBus.on('select-node', ev => {
      try {
        this.selectedId = ev.detail?.nodeId ?? null;
        renderList();
        updateHud();
      } catch (err) { this.renderFault(err); }
    }));

    this.unsubs.push(window.LatticeBus.on('focus-community', ev => {
      try {
        this.focusedCommunity = ev.detail?.communityId ?? null;
        scopeEl.textContent = this.focusedCommunity === null ? 'All communities' : `Community C${this.focusedCommunity}`;
        clearScopeBtn.style.display = this.focusedCommunity === null ? 'none' : 'inline-block';
        renderList();
      } catch (err) { this.renderFault(err); }
    }));

    canvas.onclick = ev => {
      const rect = canvas.getBoundingClientRect();
      const mx = ev.clientX - rect.left - canvas.width / 2;
      const my = ev.clientY - rect.top - canvas.height / 2;
      let hit = null;
      let best = 144;
      for (const n of nodes) {
        const dx = n.x - mx, dy = n.y - my;
        const d2 = dx * dx + dy * dy;
        if (d2 < best) { best = d2; hit = n; }
      }
      if (hit) {
        this.selectedId = hit.id;
        window.LatticeBus.emit('select-node', { nodeId: hit.id });
        renderList();
        updateHud();
      }
    };

    const resize = () => {
      canvas.width = canvas.clientWidth || 800;
      canvas.height = canvas.clientHeight || 600;
    };
    window.addEventListener('resize', resize);
    this.unsubs.push(() => window.removeEventListener('resize', resize));
    resize();
    renderList();

    let tick = 0;
    const step = () => {
      try {
        if (tick < 140) {
          for (let i = 0; i < nodes.length; i++) {
            for (let j = i + 1; j < nodes.length; j++) {
              const dx = nodes[j].x - nodes[i].x, dy = nodes[j].y - nodes[i].y;
              const d2 = dx * dx + dy * dy + 80;
              const f = 900 / d2;
              nodes[i].vx -= dx * f * 0.01; nodes[i].vy -= dy * f * 0.01;
              nodes[j].vx += dx * f * 0.01; nodes[j].vy += dy * f * 0.01;
            }
          }
          for (const l of links) {
            const dx = l.t.x - l.s.x, dy = l.t.y - l.s.y;
            l.s.vx += dx * 0.008; l.s.vy += dy * 0.008;
            l.t.vx -= dx * 0.008; l.t.vy -= dy * 0.008;
          }
          for (const n of nodes) {
            n.vx = (n.vx - n.x * 0.002) * 0.84;
            n.vy = (n.vy - n.y * 0.002) * 0.84;
            n.x += n.vx; n.y += n.vy;
          }
          tick++;
        }
        ctx.clearRect(0, 0, canvas.width, canvas.height);
        ctx.save();
        ctx.translate(canvas.width / 2, canvas.height / 2);
        ctx.strokeStyle = 'rgba(148,163,184,0.18)';
        for (const l of links) {
          if (this.focusedCommunity !== null && l.s.community !== this.focusedCommunity && l.t.community !== this.focusedCommunity) continue;
          ctx.beginPath(); ctx.moveTo(l.s.x, l.s.y); ctx.lineTo(l.t.x, l.t.y); ctx.stroke();
        }
        for (const n of nodes) {
          const dimmed = this.focusedCommunity !== null && n.community !== this.focusedCommunity;
          const isSel = this.selectedId === n.id;
          ctx.globalAlpha = dimmed ? 0.2 : 1.0;
          ctx.fillStyle = isSel ? '#ffffff' : PALETTE[(n.community || 0) % PALETTE.length];
          ctx.beginPath(); ctx.arc(n.x, n.y, isSel ? 7 : 4, 0, Math.PI * 2); ctx.fill();
          if (isSel || (!dimmed && n.kind === 'file')) {
            ctx.fillStyle = '#cbd5e1'; ctx.font = '11px system-ui';
            ctx.fillText(n.label, n.x + 8, n.y + 3);
          }
        }
        ctx.restore();
        this.rafId = requestAnimationFrame(step);
      } catch (err) {
        this.renderFault(err);
      }
    };
    this.rafId = requestAnimationFrame(step);
  }
}

class LatticeCommunitiesElement extends HTMLElement {
  constructor() {
    super();
    this.attachShadow({ mode: 'open' });
  }
  renderFault(err) {
    this.shadowRoot.innerHTML = `<style>${SHARED_MFE_STYLES}</style><div class="fault-boundary"><strong>Communities MFE Fault</strong>${escapeHtml(err && err.message ? err.message : String(err))}</div>`;
  }
  connectedCallback() {
    try {
      this.render();
    } catch (err) {
      this.renderFault(err);
    }
  }
  render() {
    const comms = Array.isArray(DATA?.communities) ? DATA.communities : [];
    const bridges = Array.isArray(DATA?.surprising_bridges) ? DATA.surprising_bridges : [];
    const cycles = Array.isArray(DATA?.import_cycles) ? DATA.import_cycles : [];

    const commCards = comms.length
      ? `<div class="card-grid">${comms.map(c => `
          <div class="card">
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px">
              <b>C${escapeHtml(c.id)}: ${escapeHtml(c.label)}</b>
              <button class="btn focus-btn" data-cid="${escapeHtml(c.id)}">Focus Canvas</button>
            </div>
            <div class="meta">Nodes: ${(c.node_ids || []).length} · Cohesion: ${Number(c.cohesion || 0).toFixed(2)}</div>
            <div class="meta">Languages: ${(c.languages || []).map(escapeHtml).join(', ') || 'none'}</div>
          </div>
        `).join('')}</div>`
      : `<div class="empty">No communities detected in snapshot.</div>`;

    const bridgeRows = bridges.length
      ? `<table><thead><tr><th>Source</th><th>Relation</th><th>Target</th><th>Communities</th><th>Confidence</th></tr></thead><tbody>
          ${bridges.map(b => `<tr>
            <td>${escapeHtml(b.source_label)}</td>
            <td><code>${escapeHtml(b.relation)}</code></td>
            <td>${escapeHtml(b.target_label)}</td>
            <td>C${escapeHtml(b.source_community)} &rarr; C${escapeHtml(b.target_community)}</td>
            <td><span class="badge ${String(b.confidence || '').toLowerCase()}">${escapeHtml(b.confidence)}</span></td>
          </tr>`).join('')}
        </tbody></table>`
      : `<div class="empty">No cross-community bridges recorded.</div>`;

    const cycleHtml = cycles.length
      ? `<ul>${cycles.map(c => `<li>${c.map(escapeHtml).join(' &harr; ')}</li>`).join('')}</ul>`
      : `<div class="empty">No import cycles detected.</div>`;

    this.shadowRoot.innerHTML = `
      <style>${SHARED_MFE_STYLES}</style>
      <div class="pane">
        <h2>Communities (${comms.length})</h2>
        ${commCards}
        <h3>Cross-Community Bridges (${bridges.length})</h3>
        ${bridgeRows}
        <h3>Import Cycles (${cycles.length})</h3>
        ${cycleHtml}
      </div>
    `;

    this.shadowRoot.querySelectorAll('.focus-btn').forEach(btn => {
      btn.onclick = () => {
        const cid = Number(btn.dataset.cid);
        window.LatticeBus.emit('focus-community', { communityId: cid });
      };
    });
  }
}

class LatticeImpactElement extends HTMLElement {
  constructor() {
    super();
    this.attachShadow({ mode: 'open' });
    this.targetId = null;
    this.unsubs = [];
  }
  renderFault(err) {
    this.shadowRoot.innerHTML = `<style>${SHARED_MFE_STYLES}</style><div class="fault-boundary"><strong>Impact MFE Fault</strong>${escapeHtml(err && err.message ? err.message : String(err))}</div>`;
  }
  connectedCallback() {
    try {
      const gods = Array.isArray(DATA?.god_nodes) ? DATA.god_nodes : [];
      const nodes = Array.isArray(DATA?.nodes) ? DATA.nodes : [];
      this.targetId = gods[0]?.id ?? nodes[0]?.id ?? null;
      this.render();
      this.unsubs.push(window.LatticeBus.on('select-node', ev => {
        try {
          if (ev.detail?.nodeId) {
            this.targetId = ev.detail.nodeId;
            this.render();
          }
        } catch (err) { this.renderFault(err); }
      }));
      this.unsubs.push(window.LatticeBus.on('show-impact', ev => {
        try {
          if (ev.detail?.nodeId) this.targetId = ev.detail.nodeId;
          this.render();
        } catch (err) { this.renderFault(err); }
      }));
    } catch (err) {
      this.renderFault(err);
    }
  }
  disconnectedCallback() {
    for (const unsub of this.unsubs) unsub();
    this.unsubs = [];
  }
  render() {
    const nodes = Array.isArray(DATA?.nodes) ? DATA.nodes : [];
    const links = Array.isArray(DATA?.links) ? DATA.links : [];
    const gods = Array.isArray(DATA?.god_nodes) ? DATA.god_nodes : [];
    const byId = new Map(nodes.map(n => [n.id, n]));
    const target = this.targetId ? byId.get(this.targetId) : null;

    const inbound = target ? links.filter(l => l.target === target.id) : [];
    const outbound = target ? links.filter(l => l.source === target.id) : [];

    const godRows = gods.length
      ? `<table><thead><tr><th>Symbol</th><th>Kind</th><th>File</th><th>Degree (In / Out)</th><th></th></tr></thead><tbody>
          ${gods.map(g => `<tr>
            <td><b>${escapeHtml(g.label)}</b></td>
            <td>${escapeHtml(g.kind)}</td>
            <td><code>${escapeHtml(g.source_file)}</code></td>
            <td>${escapeHtml(g.degree)} (${escapeHtml(g.in_degree)} / ${escapeHtml(g.out_degree)})</td>
            <td><button class="btn pick-node" data-id="${escapeHtml(g.id)}">Inspect</button></td>
          </tr>`).join('')}
        </tbody></table>`
      : `<div class="empty">No god nodes reported.</div>`;

    const renderEdgeTable = (rows, dir) => rows.length
      ? `<table><thead><tr><th>${dir === 'in' ? 'Source' : 'Target'}</th><th>Relation</th><th>Confidence</th><th>Provenance</th></tr></thead><tbody>
          ${rows.map(e => {
            const peerId = dir === 'in' ? e.source : e.target;
            const peer = byId.get(peerId);
            return `<tr>
              <td><button class="btn pick-node" data-id="${escapeHtml(peerId)}">${escapeHtml(peer ? peer.label : peerId)}</button></td>
              <td><code>${escapeHtml(e.relation)}</code></td>
              <td><span class="badge ${String(e.confidence || '').toLowerCase()}">${escapeHtml(e.confidence)} (${Number(e.confidence_score || 0).toFixed(2)})</span></td>
              <td><code>${escapeHtml(e.source_file)}:${escapeHtml(e.line)}</code></td>
            </tr>`;
          }).join('')}
        </tbody></table>`
      : `<div class="empty">None</div>`;

    this.shadowRoot.innerHTML = `
      <style>${SHARED_MFE_STYLES}</style>
      <div class="pane">
        <h2>Impact &amp; Provenance Inspector</h2>
        ${target ? `
          <div class="card" style="margin-bottom:16px">
            <div><b>${escapeHtml(target.label)}</b> <span class="badge">${escapeHtml(target.kind)}</span></div>
            <div class="meta">${escapeHtml(target.id)} · ${escapeHtml(target.source_file)}:${escapeHtml(target.line)}</div>
          </div>
          <h3>Inbound Dependents (${inbound.length})</h3>
          ${renderEdgeTable(inbound, 'in')}
          <h3>Outbound Dependencies (${outbound.length})</h3>
          ${renderEdgeTable(outbound, 'out')}
        ` : `<div class="empty">Select a node in Canvas or God Nodes below to inspect impact.</div>`}
        <h3>God Nodes (${gods.length})</h3>
        ${godRows}
      </div>
    `;

    this.shadowRoot.querySelectorAll('.pick-node').forEach(btn => {
      btn.onclick = () => {
        this.targetId = btn.dataset.id;
        window.LatticeBus.emit('select-node', { nodeId: this.targetId });
        this.render();
      };
    });
  }
}

class LatticeDiffElement extends HTMLElement {
  constructor() {
    super();
    this.attachShadow({ mode: 'open' });
    this.unsubs = [];
  }
  renderFault(err) {
    this.shadowRoot.innerHTML = `<style>${SHARED_MFE_STYLES}</style><div class="fault-boundary"><strong>Diff MFE Fault</strong>${escapeHtml(err && err.message ? err.message : String(err))}</div>`;
  }
  connectedCallback() {
    try {
      this.render();
      this.unsubs.push(window.LatticeBus.on('show-diff', () => {
        try { this.render(); } catch (err) { this.renderFault(err); }
      }));
    } catch (err) {
      this.renderFault(err);
    }
  }
  disconnectedCallback() {
    for (const unsub of this.unsubs) unsub();
    this.unsubs = [];
  }
  render() {
    const diff = DATA?.diff ?? null;
    const diags = Array.isArray(DATA?.diagnostics) ? DATA.diagnostics : [];

    const diffSection = diff ? `
      <div class="card-grid">
        <div class="card"><b>Added Nodes</b><div style="font-size:20px;color:#34d399;margin-top:4px">${(diff.added_nodes || []).length}</div></div>
        <div class="card"><b>Removed Nodes</b><div style="font-size:20px;color:#fb7185;margin-top:4px">${(diff.removed_nodes || []).length}</div></div>
        <div class="card"><b>Added Edges</b><div style="font-size:20px;color:#34d399;margin-top:4px">${(diff.added_edges || []).length}</div></div>
        <div class="card"><b>Removed Edges</b><div style="font-size:20px;color:#fb7185;margin-top:4px">${(diff.removed_edges || []).length}</div></div>
      </div>
    ` : `<div class="empty">No GraphDiff attached to this export.</div>`;

    const diagSection = diags.length ? `
      <table><thead><tr><th>Service</th><th>Severity</th><th>File</th><th>Message</th></tr></thead><tbody>
        ${diags.map(d => `<tr>
          <td><code>${escapeHtml(d.service_id)}</code></td>
          <td><span class="badge ${d.severity === 'error' ? 'ambiguous' : 'inferred'}">${escapeHtml(d.severity)}</span></td>
          <td><code>${escapeHtml(d.source_file || '-')}</code></td>
          <td>${escapeHtml(d.message)}</td>
        </tr>`).join('')}
      </tbody></table>
    ` : `<div class="empty">Zero service diagnostics — all extraction &amp; graph boundaries succeeded cleanly.</div>`;

    this.shadowRoot.innerHTML = `
      <style>${SHARED_MFE_STYLES}</style>
      <div class="pane">
        <h2>Graph Diff</h2>
        ${diffSection}
        <h3>Service Diagnostics (${diags.length})</h3>
        ${diagSection}
      </div>
    `;
  }
}

customElements.define('lattice-canvas', LatticeCanvasElement);
customElements.define('lattice-communities', LatticeCommunitiesElement);
customElements.define('lattice-impact', LatticeImpactElement);
customElements.define('lattice-diff', LatticeDiffElement);

(function bootstrapShell() {
  const stats = DATA?.stats || {};
  const badge = document.getElementById('stats-badge');
  badge.innerHTML = `Files: <b>${escapeHtml(stats.total_files ?? 0)}</b> &middot; Nodes: <b>${escapeHtml(stats.total_nodes ?? 0)}</b> &middot; Edges: <b>${escapeHtml(stats.total_edges ?? 0)}</b> &middot; Communities: <b>${escapeHtml(stats.communities ?? 0)}</b>`;

  const tabs = Array.from(document.querySelectorAll('nav.shell-tabs button'));
  const panels = Array.from(document.querySelectorAll('.mfe-panel'));
  const activateTab = (name) => {
    tabs.forEach(t => t.classList.toggle('active', t.dataset.tab === name));
    panels.forEach(p => p.classList.toggle('active', p.dataset.panel === name));
  };

  tabs.forEach(btn => {
    btn.onclick = () => {
      const tab = btn.dataset.tab;
      activateTab(tab);
      if (tab === 'impact') window.LatticeBus.emit('show-impact', {});
      if (tab === 'diff') window.LatticeBus.emit('show-diff', {});
    };
  });

  window.LatticeBus.on('focus-community', () => activateTab('canvas'));
  window.LatticeBus.on('show-impact', () => activateTab('impact'));
  window.LatticeBus.on('show-diff', () => activateTab('diff'));
})();
</script>
</body>
</html>
"#;
