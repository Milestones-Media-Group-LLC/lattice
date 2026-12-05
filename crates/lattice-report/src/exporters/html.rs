use anyhow::Result;
use lattice_core::{
    Community, Edge, EdgeKind, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot, Node,
    ServiceDescriptor, ServiceKind,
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
        let community_graph = build_community_overview(snap);
        let repos = collect_repos(snap);

        let payload = serde_json::json!({
            "stats": &snap.stats,
            "nodes": node_subset,
            "links": link_subset,
            "communities": &snap.communities,
            "community_graph": community_graph,
            "repos": repos,
            "extensions": &snap.extensions,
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

/// Collect sorted unique `meta["repo"]` tags across all nodes in `snap`.
fn collect_repos(snap: &GraphSnapshot) -> Vec<String> {
    let mut repos = BTreeSet::new();
    for node in &snap.nodes {
        if let Some(repo) = node.meta.get("repo").and_then(|v| v.as_str()) {
            let trimmed = repo.trim();
            if !trimmed.is_empty() {
                repos.insert(trimmed.to_string());
            }
        }
    }
    repos.into_iter().collect()
}

/// Aggregate ALL `snap.nodes` by `node.community` and ALL cross-community non-`Contains`
/// `snap.links` into a deterministic LOD community overview graph (`nodes` + weighted `links`).
pub fn build_community_overview(snap: &GraphSnapshot) -> serde_json::Value {
    #[derive(Default)]
    struct CommunityAgg {
        size: usize,
        repos: BTreeSet<String>,
        languages: BTreeSet<String>,
    }

    let comm_meta: BTreeMap<usize, &Community> =
        snap.communities.iter().map(|c| (c.id, c)).collect();
    let mut node_comm: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_comm: BTreeMap<usize, CommunityAgg> = BTreeMap::new();

    for node in &snap.nodes {
        if let Some(cid) = node.community {
            node_comm.insert(node.id.as_str(), cid);
            let agg = by_comm.entry(cid).or_default();
            agg.size += 1;
            if !node.language.trim().is_empty() {
                agg.languages.insert(node.language.clone());
            }
            if let Some(repo) = node.meta.get("repo").and_then(|v| v.as_str()) {
                let trimmed = repo.trim();
                if !trimmed.is_empty() {
                    agg.repos.insert(trimmed.to_string());
                }
            }
        }
    }

    for c in &snap.communities {
        by_comm.entry(c.id).or_default();
        for nid in &c.node_ids {
            node_comm.entry(nid.as_str()).or_insert(c.id);
        }
    }

    let mut edge_weights: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for link in &snap.links {
        if matches!(link.relation, EdgeKind::Contains) {
            continue;
        }
        if let (Some(&src_comm), Some(&tgt_comm)) = (
            node_comm.get(link.source.as_str()),
            node_comm.get(link.target.as_str()),
        ) {
            if src_comm != tgt_comm {
                *edge_weights.entry((src_comm, tgt_comm)).or_insert(0) += 1;
            }
        }
    }

    let comm_nodes: Vec<serde_json::Value> = by_comm
        .into_iter()
        .map(|(cid, agg)| {
            let (label, cohesion, mut languages, fallback_size) = match comm_meta.get(&cid) {
                Some(c) => (
                    c.label.clone(),
                    c.cohesion,
                    c.languages.iter().cloned().collect::<BTreeSet<String>>(),
                    c.node_ids.len(),
                ),
                None => (format!("C{cid}"), 0.0, BTreeSet::new(), 0),
            };
            if languages.is_empty() {
                languages = agg.languages;
            }
            let size = if agg.size > 0 {
                agg.size
            } else {
                fallback_size
            };
            let repos: Vec<String> = agg.repos.into_iter().collect();
            let langs: Vec<String> = languages.into_iter().collect();

            serde_json::json!({
                "id": cid,
                "label": label,
                "size": size,
                "cohesion": cohesion,
                "languages": langs,
                "repos": repos,
            })
        })
        .collect();

    let comm_links: Vec<serde_json::Value> = edge_weights
        .into_iter()
        .map(|((source, target), weight)| {
            serde_json::json!({
                "source": source,
                "target": target,
                "weight": weight,
            })
        })
        .collect();

    serde_json::json!({
        "nodes": comm_nodes,
        "links": comm_links,
    })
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

const HTML_TEMPLATE: &str = r##"<!DOCTYPE html>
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
    this.selectedRepo = '';
    this.mode = 'detail';
    this.drilledFromOverview = false;
    this.panX = 0;
    this.panY = 0;
    this.scale = 1.0;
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
        canvas { width: 100%; height: 100%; display: block; cursor: grab; }
        canvas.dragging { cursor: grabbing; }
        input, select { width: 100%; padding: 8px 10px; border-radius: 6px; border: 1px solid #334155; background: #020617; color: #f8fafc; margin-bottom: 8px; font-size: 12px; }
        .toolbar { display: flex; gap: 6px; margin-bottom: 10px; align-items: center; }
        .toolbar .btn { flex: 1; text-align: center; font-weight: 600; padding: 5px 8px; }
        .btn.active { background: #38bdf8; color: #020617; border-color: #38bdf8; }
        .filter-row { display: flex; justify-content: space-between; align-items: center; gap: 8px; margin-bottom: 10px; font-size: 11px; color: #94a3b8; }
        .item { padding: 7px 8px; border-radius: 6px; cursor: pointer; font-size: 12px; border: 1px solid transparent; margin-bottom: 4px; }
        .item:hover, .item.sel { background: #1e293b; border-color: #38bdf8; }
        .hud {
          position: absolute; right: 14px; bottom: 14px; max-width: 320px;
          background: rgba(15, 23, 42, 0.92); border: 1px solid #334155;
          border-radius: 8px; padding: 10px 12px; font-size: 12px;
        }
        .zoom-hud {
          position: absolute; left: 14px; bottom: 14px; display: flex; gap: 6px; align-items: center;
          background: rgba(15, 23, 42, 0.92); border: 1px solid #334155;
          border-radius: 8px; padding: 5px 8px; font-size: 11px; color: #cbd5e1;
        }
      </style>
      <div class="layout">
        <aside>
          <div class="toolbar">
            <button type="button" class="btn mode-btn" id="mode-overview" data-mode="overview">Overview</button>
            <button type="button" class="btn mode-btn" id="mode-detail" data-mode="detail">Detail</button>
          </div>
          <input id="search" placeholder="Filter nodes, files, or communities..." />
          <select id="repo-filter" style="display:none"></select>
          <div class="filter-row">
            <span id="scope-label">All communities</span>
            <button type="button" class="btn" id="clear-scope" style="display:none">← All Communities</button>
          </div>
          <div id="list"></div>
        </aside>
        <div class="stage">
          <canvas id="c"></canvas>
          <div class="zoom-hud">
            <button type="button" class="btn" id="zoom-out">-</button>
            <span id="zoom-pct">100%</span>
            <button type="button" class="btn" id="zoom-in">+</button>
            <button type="button" class="btn" id="zoom-reset">Reset</button>
          </div>
          <div class="hud" id="hud" style="display:none"></div>
        </div>
      </div>
    `;

    const rawNodes = Array.isArray(DATA?.nodes) ? DATA.nodes : [];
    const rawLinks = Array.isArray(DATA?.links) ? DATA.links : [];
    const rawCommNodes = Array.isArray(DATA?.community_graph?.nodes) ? DATA.community_graph.nodes : [];
    const rawCommLinks = Array.isArray(DATA?.community_graph?.links) ? DATA.community_graph.links : [];
    const repos = Array.isArray(DATA?.repos) ? DATA.repos : [];
    const isTruncated = (DATA?.stats?.total_nodes ?? 0) > (DATA?.nodes?.length ?? 0);

    this.mode = (isTruncated && rawCommNodes.length > 0) ? 'overview' : 'detail';
    this.drilledFromOverview = false;
    this.panX = 0;
    this.panY = 0;
    this.scale = 1.0;

    const commNodes = rawCommNodes.map((c, i) => {
      const angle = (i / Math.max(1, rawCommNodes.length)) * Math.PI * 2;
      const r = Math.min(260, 80 + rawCommNodes.length * 6);
      const sz = Math.max(1, Number(c.size || 1));
      const radius = Math.min(54, 12 + Math.log(sz + 1) * 7);
      return {
        ...c,
        radius,
        x: Math.cos(angle) * r,
        y: Math.sin(angle) * r,
        vx: 0,
        vy: 0,
      };
    });
    const commById = new Map(commNodes.map(c => [c.id, c]));
    const commLinks = rawCommLinks
      .map(l => ({ ...l, s: commById.get(l.source), t: commById.get(l.target) }))
      .filter(l => l.s && l.t);

    const nodes = rawNodes.map((n, i) => {
      const angle = (i / Math.max(1, rawNodes.length)) * Math.PI * 2;
      const r = 140 + ((n.community || 0) % 5) * 45;
      return { ...n, x: Math.cos(angle) * r, y: Math.sin(angle) * r, vx: 0, vy: 0 };
    });
    const byId = new Map(nodes.map(n => [n.id, n]));
    const links = rawLinks
      .map(l => ({ ...l, s: byId.get(l.source), t: byId.get(l.target) }))
      .filter(l => l.s && l.t);

    const canvas = this.shadowRoot.getElementById('c');
    const ctx = canvas.getContext('2d');
    const listEl = this.shadowRoot.getElementById('list');
    const searchEl = this.shadowRoot.getElementById('search');
    const repoFilterEl = this.shadowRoot.getElementById('repo-filter');
    const hudEl = this.shadowRoot.getElementById('hud');
    const scopeEl = this.shadowRoot.getElementById('scope-label');
    const clearScopeBtn = this.shadowRoot.getElementById('clear-scope');
    const btnOverview = this.shadowRoot.getElementById('mode-overview');
    const btnDetail = this.shadowRoot.getElementById('mode-detail');
    const zoomPctEl = this.shadowRoot.getElementById('zoom-pct');
    const zoomInBtn = this.shadowRoot.getElementById('zoom-in');
    const zoomOutBtn = this.shadowRoot.getElementById('zoom-out');
    const zoomResetBtn = this.shadowRoot.getElementById('zoom-reset');

    if (repos.length > 0) {
      repoFilterEl.style.display = 'block';
      repoFilterEl.innerHTML = `<option value="">All repos (${repos.length})</option>` +
        repos.map(r => `<option value="${escapeHtml(r)}">${escapeHtml(r)}</option>`).join('');
      repoFilterEl.onchange = () => {
        this.selectedRepo = repoFilterEl.value || '';
        renderList();
      };
    }

    const clampScale = (s) => Math.min(4.0, Math.max(0.2, s));
    const updateZoomReadout = () => {
      zoomPctEl.textContent = `${Math.round(this.scale * 100)}%`;
    };

    const matchesCommunityFilter = (c, ql) => {
      if (this.selectedRepo && !(Array.isArray(c.repos) && c.repos.includes(this.selectedRepo))) {
        return false;
      }
      if (!ql) return true;
      const cidText = `c${c.id}`;
      return (
        cidText.includes(ql) ||
        String(c.label || '').toLowerCase().includes(ql) ||
        (c.languages || []).some(lang => String(lang).toLowerCase().includes(ql)) ||
        (c.repos || []).some(repo => String(repo).toLowerCase().includes(ql))
      );
    };

    const matchesDetailFilter = (n, ql) => {
      if (this.focusedCommunity !== null && n.community !== this.focusedCommunity) {
        return false;
      }
      if (this.selectedRepo && (n.meta?.repo ?? '') !== this.selectedRepo) {
        return false;
      }
      if (!ql) return true;
      return (
        String(n.label || '').toLowerCase().includes(ql) ||
        String(n.source_file || '').toLowerCase().includes(ql)
      );
    };

    const updateHud = () => {
      const sel = this.selectedId ? byId.get(this.selectedId) : null;
      if (!sel || this.mode === 'overview') {
        hudEl.style.display = 'none';
        return;
      }
      hudEl.style.display = 'block';
      const repoBadge = sel.meta?.repo ? ` · ${escapeHtml(sel.meta.repo)}` : '';
      hudEl.innerHTML = `
        <div><b>${escapeHtml(sel.label)}</b> <span class="badge">${escapeHtml(sel.kind)}</span></div>
        <div class="meta">${escapeHtml(sel.source_file)}:${escapeHtml(sel.line)} · ${escapeHtml(sel.language)}${repoBadge}</div>
        <div style="margin-top:8px"><button type="button" class="btn" id="hud-impact">Inspect Impact</button></div>
      `;
      const btn = hudEl.querySelector('#hud-impact');
      if (btn) btn.onclick = () => window.LatticeBus.emit('show-impact', { nodeId: sel.id });
    };

    const renderList = () => {
      const ql = (searchEl.value || '').trim().toLowerCase();
      if (this.mode === 'overview') {
        const filtered = commNodes.filter(c => matchesCommunityFilter(c, ql)).slice(0, 100);
        listEl.innerHTML = filtered.length
          ? filtered.map(c => `
              <div class="item ${this.focusedCommunity === c.id ? 'sel' : ''}" data-cid="${escapeHtml(c.id)}">
                <b>C${escapeHtml(c.id)}: ${escapeHtml(c.label)}</b>
                <div class="meta">${escapeHtml(c.size)} nodes · ${(c.languages || []).map(escapeHtml).join(', ') || 'mixed'}</div>
              </div>
            `).join('')
          : `<div class="empty">No matching communities.</div>`;
        listEl.querySelectorAll('.item').forEach(el => {
          el.onclick = () => {
            const cid = Number(el.dataset.cid);
            this.focusedCommunity = cid;
            this.drilledFromOverview = true;
            this.mode = 'detail';
            this.panX = 0;
            this.panY = 0;
            this.scale = 1.0;
            syncUi();
          };
        });
      } else {
        const filtered = nodes.filter(n => matchesDetailFilter(n, ql)).slice(0, 100);
        listEl.innerHTML = filtered.length
          ? filtered.map(n => `
              <div class="item ${this.selectedId === n.id ? 'sel' : ''}" data-id="${escapeHtml(n.id)}">
                <b>${escapeHtml(n.label)}</b>
                <div class="meta">${escapeHtml(n.kind)} · ${escapeHtml(n.source_file)}:${escapeHtml(n.line)}</div>
              </div>
            `).join('')
          : `<div class="empty">No matching nodes in current view.</div>`;
        listEl.querySelectorAll('.item').forEach(el => {
          el.onclick = () => {
            this.selectedId = el.dataset.id;
            const picked = byId.get(this.selectedId);
            if (picked) {
              this.panX = -picked.x * this.scale;
              this.panY = -picked.y * this.scale;
            }
            window.LatticeBus.emit('select-node', { nodeId: this.selectedId });
            renderList();
            updateHud();
          };
        });
      }
    };

    const syncUi = () => {
      btnOverview.classList.toggle('active', this.mode === 'overview');
      btnDetail.classList.toggle('active', this.mode === 'detail');
      if (this.focusedCommunity === null) {
        scopeEl.textContent = this.mode === 'overview'
          ? `Overview (${commNodes.length} communities)`
          : 'All communities';
        clearScopeBtn.style.display = 'none';
      } else {
        const meta = commById.get(this.focusedCommunity);
        scopeEl.textContent = meta
          ? `C${this.focusedCommunity}: ${meta.label}`
          : `Community C${this.focusedCommunity}`;
        clearScopeBtn.style.display = 'inline-block';
      }
      updateZoomReadout();
      renderList();
      updateHud();
    };

    btnOverview.onclick = () => {
      this.mode = 'overview';
      this.drilledFromOverview = false;
      this.panX = 0;
      this.panY = 0;
      this.scale = 1.0;
      syncUi();
    };
    btnDetail.onclick = () => {
      this.mode = 'detail';
      this.drilledFromOverview = false;
      this.panX = 0;
      this.panY = 0;
      this.scale = 1.0;
      syncUi();
    };

    searchEl.oninput = () => renderList();
    clearScopeBtn.onclick = () => {
      this.focusedCommunity = null;
      if (this.drilledFromOverview) {
        this.mode = 'overview';
        this.drilledFromOverview = false;
      }
      this.panX = 0;
      this.panY = 0;
      this.scale = 1.0;
      syncUi();
    };

    zoomInBtn.onclick = () => {
      this.scale = clampScale(this.scale * 1.25);
      updateZoomReadout();
    };
    zoomOutBtn.onclick = () => {
      this.scale = clampScale(this.scale / 1.25);
      updateZoomReadout();
    };
    zoomResetBtn.onclick = () => {
      this.panX = 0;
      this.panY = 0;
      this.scale = 1.0;
      updateZoomReadout();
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
        const cid = ev.detail?.communityId ?? null;
        this.focusedCommunity = cid;
        if (cid !== null) {
          this.mode = 'detail';
        }
        syncUi();
      } catch (err) { this.renderFault(err); }
    }));

    let dragState = null;
    let suppressNextClick = false;

    const onWheel = ev => {
      ev.preventDefault();
      const rect = canvas.getBoundingClientRect();
      const mx = (ev.clientX - rect.left) * (canvas.width / Math.max(1, rect.width));
      const my = (ev.clientY - rect.top) * (canvas.height / Math.max(1, rect.height));
      const wx = (mx - canvas.width / 2 - this.panX) / this.scale;
      const wy = (my - canvas.height / 2 - this.panY) / this.scale;
      const factor = ev.deltaY < 0 ? 1.12 : 1 / 1.12;
      this.scale = clampScale(this.scale * factor);
      this.panX = mx - canvas.width / 2 - wx * this.scale;
      this.panY = my - canvas.height / 2 - wy * this.scale;
      updateZoomReadout();
    };
    canvas.addEventListener('wheel', onWheel, { passive: false });
    this.unsubs.push(() => canvas.removeEventListener('wheel', onWheel));

    const onMouseDown = ev => {
      if (ev.button !== 0) return;
      dragState = {
        x: ev.clientX,
        y: ev.clientY,
        panX: this.panX,
        panY: this.panY,
        moved: false,
      };
      canvas.classList.add('dragging');
    };
    const onMouseMove = ev => {
      if (!dragState) return;
      const dx = ev.clientX - dragState.x;
      const dy = ev.clientY - dragState.y;
      if (dx * dx + dy * dy > 16) {
        dragState.moved = true;
      }
      if (dragState.moved) {
        const rect = canvas.getBoundingClientRect();
        const scaleX = canvas.width / Math.max(1, rect.width);
        const scaleY = canvas.height / Math.max(1, rect.height);
        this.panX = dragState.panX + dx * scaleX;
        this.panY = dragState.panY + dy * scaleY;
      }
    };
    const onMouseUp = () => {
      if (!dragState) return;
      if (dragState.moved) suppressNextClick = true;
      dragState = null;
      canvas.classList.remove('dragging');
    };
    canvas.addEventListener('mousedown', onMouseDown);
    window.addEventListener('mousemove', onMouseMove);
    window.addEventListener('mouseup', onMouseUp);
    this.unsubs.push(() => canvas.removeEventListener('mousedown', onMouseDown));
    this.unsubs.push(() => window.removeEventListener('mousemove', onMouseMove));
    this.unsubs.push(() => window.removeEventListener('mouseup', onMouseUp));

    canvas.onclick = ev => {
      if (suppressNextClick) {
        suppressNextClick = false;
        return;
      }
      const rect = canvas.getBoundingClientRect();
      const mx = (ev.clientX - rect.left) * (canvas.width / Math.max(1, rect.width));
      const my = (ev.clientY - rect.top) * (canvas.height / Math.max(1, rect.height));
      const wx = (mx - canvas.width / 2 - this.panX) / this.scale;
      const wy = (my - canvas.height / 2 - this.panY) / this.scale;

      if (this.mode === 'overview') {
        let hit = null;
        let best = Infinity;
        for (const c of commNodes) {
          const hitR = Math.max(c.radius, 12 / this.scale);
          const dx = c.x - wx;
          const dy = c.y - wy;
          const d2 = dx * dx + dy * dy;
          if (d2 <= hitR * hitR && d2 < best) {
            best = d2;
            hit = c;
          }
        }
        if (hit) {
          this.focusedCommunity = hit.id;
          this.drilledFromOverview = true;
          this.mode = 'detail';
          this.panX = 0;
          this.panY = 0;
          this.scale = 1.0;
          syncUi();
          window.LatticeBus.emit('focus-community', { communityId: hit.id });
        }
        return;
      }

      let hit = null;
      const hitR = 12 / this.scale;
      let best = hitR * hitR;
      for (const n of nodes) {
        const dx = n.x - wx;
        const dy = n.y - wy;
        const d2 = dx * dx + dy * dy;
        if (d2 < best) {
          best = d2;
          hit = n;
        }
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
    syncUi();

    let tick = 0;
    let commTick = 0;
    const step = () => {
      try {
        const cw = canvas.clientWidth || 800;
        const ch = canvas.clientHeight || 600;
        if (canvas.width !== cw || canvas.height !== ch) {
          canvas.width = cw;
          canvas.height = ch;
        }

        const ql = (searchEl.value || '').trim().toLowerCase();
        const margin = 48 / this.scale;
        const viewMinX = (0 - canvas.width / 2 - this.panX) / this.scale - margin;
        const viewMaxX = (canvas.width - canvas.width / 2 - this.panX) / this.scale + margin;
        const viewMinY = (0 - canvas.height / 2 - this.panY) / this.scale - margin;
        const viewMaxY = (canvas.height - canvas.height / 2 - this.panY) / this.scale + margin;

        ctx.clearRect(0, 0, canvas.width, canvas.height);
        ctx.save();
        ctx.translate(canvas.width / 2 + this.panX, canvas.height / 2 + this.panY);
        ctx.scale(this.scale, this.scale);

        if (this.mode === 'overview') {
          if (commTick < 100 && commNodes.length > 0) {
            for (let i = 0; i < commNodes.length; i++) {
              for (let j = i + 1; j < commNodes.length; j++) {
                const dx = commNodes[j].x - commNodes[i].x;
                const dy = commNodes[j].y - commNodes[i].y;
                const minDist = commNodes[i].radius + commNodes[j].radius + 24;
                const d2 = dx * dx + dy * dy + minDist * minDist * 0.25;
                const f = 2400 / d2;
                commNodes[i].vx -= dx * f * 0.015;
                commNodes[i].vy -= dy * f * 0.015;
                commNodes[j].vx += dx * f * 0.015;
                commNodes[j].vy += dy * f * 0.015;
              }
            }
            for (const l of commLinks) {
              const dx = l.t.x - l.s.x;
              const dy = l.t.y - l.s.y;
              const pull = 0.004 * (1 + Math.log((l.weight || 1) + 1) * 0.35);
              l.s.vx += dx * pull;
              l.s.vy += dy * pull;
              l.t.vx -= dx * pull;
              l.t.vy -= dy * pull;
            }
            for (const c of commNodes) {
              c.vx = (c.vx - c.x * 0.003) * 0.82;
              c.vy = (c.vy - c.y * 0.003) * 0.82;
              c.x += c.vx;
              c.y += c.vy;
            }
            commTick++;
          }

          const hasOverviewFilter = Boolean(this.selectedRepo) || Boolean(ql);
          for (const l of commLinks) {
            const sMatch = matchesCommunityFilter(l.s, ql);
            const tMatch = matchesCommunityFilter(l.t, ql);
            if (hasOverviewFilter && !sMatch && !tMatch) continue;
            if (
              Math.max(l.s.x, l.t.x) < viewMinX ||
              Math.min(l.s.x, l.t.x) > viewMaxX ||
              Math.max(l.s.y, l.t.y) < viewMinY ||
              Math.min(l.s.y, l.t.y) > viewMaxY
            ) {
              continue;
            }
            ctx.globalAlpha = sMatch && tMatch ? 0.45 : 0.14;
            ctx.strokeStyle = '#38bdf8';
            ctx.lineWidth = Math.min(8, 1 + Math.log((l.weight || 1) + 1) * 1.3) / Math.sqrt(this.scale);
            ctx.beginPath();
            ctx.moveTo(l.s.x, l.s.y);
            ctx.lineTo(l.t.x, l.t.y);
            ctx.stroke();
          }

          for (const c of commNodes) {
            if (
              c.x + c.radius < viewMinX ||
              c.x - c.radius > viewMaxX ||
              c.y + c.radius < viewMinY ||
              c.y - c.radius > viewMaxY
            ) {
              continue;
            }
            const matched = matchesCommunityFilter(c, ql);
            const isFocused = this.focusedCommunity === c.id;
            ctx.globalAlpha = matched ? 1.0 : 0.2;
            ctx.fillStyle = PALETTE[c.id % PALETTE.length];
            ctx.beginPath();
            ctx.arc(c.x, c.y, c.radius, 0, Math.PI * 2);
            ctx.fill();
            ctx.lineWidth = (isFocused ? 3 : 1.5) / this.scale;
            ctx.strokeStyle = isFocused ? '#ffffff' : 'rgba(255,255,255,0.3)';
            ctx.stroke();

            if (this.scale >= 0.6) {
              ctx.textAlign = 'center';
              ctx.fillStyle = '#020617';
              ctx.font = '700 10px system-ui';
              ctx.fillText(String(c.size), c.x, c.y + 3);
              ctx.fillStyle = '#e2e8f0';
              ctx.font = '600 11px system-ui';
              ctx.fillText(`C${c.id}: ${c.label}`, c.x, c.y + c.radius + 13);
            }
          }
          ctx.textAlign = 'left';
        } else {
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

          const hasDetailFilter = this.focusedCommunity !== null || Boolean(this.selectedRepo) || Boolean(ql);
          ctx.strokeStyle = 'rgba(148,163,184,0.22)';
          ctx.lineWidth = 1 / this.scale;
          for (const l of links) {
            const sMatch = matchesDetailFilter(l.s, ql);
            const tMatch = matchesDetailFilter(l.t, ql);
            if (hasDetailFilter && !sMatch && !tMatch) continue;
            if (
              Math.max(l.s.x, l.t.x) < viewMinX ||
              Math.min(l.s.x, l.t.x) > viewMaxX ||
              Math.max(l.s.y, l.t.y) < viewMinY ||
              Math.min(l.s.y, l.t.y) > viewMaxY
            ) {
              continue;
            }
            ctx.globalAlpha = !hasDetailFilter || (sMatch && tMatch) ? 1.0 : 0.25;
            ctx.beginPath();
            ctx.moveTo(l.s.x, l.s.y);
            ctx.lineTo(l.t.x, l.t.y);
            ctx.stroke();
          }

          for (const n of nodes) {
            const isSel = this.selectedId === n.id;
            const r = isSel ? 7 : 4;
            if (
              n.x + r < viewMinX ||
              n.x - r > viewMaxX ||
              n.y + r < viewMinY ||
              n.y - r > viewMaxY
            ) {
              continue;
            }
            const matched = matchesDetailFilter(n, ql);
            ctx.globalAlpha = matched ? 1.0 : 0.16;
            ctx.fillStyle = isSel ? '#ffffff' : PALETTE[(n.community || 0) % PALETTE.length];
            ctx.beginPath();
            ctx.arc(n.x, n.y, r, 0, Math.PI * 2);
            ctx.fill();
            if (this.scale >= 0.6 && (isSel || (matched && (n.kind === 'file' || this.focusedCommunity !== null)))) {
              ctx.fillStyle = '#cbd5e1';
              ctx.font = '11px system-ui';
              ctx.fillText(n.label, n.x + 8, n.y + 3);
            }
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
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{Confidence, GraphDiff, GraphStats, NodeKind, GRAPH_SCHEMA_VERSION};

    fn make_node(
        id: &str,
        label: &str,
        file: &str,
        lang: &str,
        comm: Option<usize>,
        repo: Option<&str>,
    ) -> Node {
        let mut meta = BTreeMap::new();
        if let Some(r) = repo {
            meta.insert("repo".to_string(), serde_json::json!(r));
        }
        Node {
            id: id.to_string(),
            label: label.to_string(),
            kind: NodeKind::Function,
            language: lang.to_string(),
            source_file: file.to_string(),
            line: 1,
            end_line: Some(5),
            community: comm,
            signature: None,
            meta,
        }
    }

    fn make_edge(source: &str, target: &str, relation: EdgeKind, file: &str, line: usize) -> Edge {
        Edge {
            source: source.to_string(),
            target: target.to_string(),
            relation,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: file.to_string(),
            line,
            meta: BTreeMap::new(),
        }
    }

    fn build_multi_community_snapshot() -> GraphSnapshot {
        let nodes = vec![
            make_node(
                "n:c0_a",
                "c0_a",
                "a.rs",
                "rust",
                Some(0),
                Some("apps/alpha"),
            ),
            make_node(
                "n:c0_b",
                "c0_b",
                "b.rs",
                "rust",
                Some(0),
                Some("apps/alpha"),
            ),
            make_node(
                "n:c0_c",
                "c0_c",
                "c.ts",
                "typescript",
                Some(0),
                Some("libs/beta"),
            ),
            make_node("n:c0_d", "c0_d", "d.rs", "rust", Some(0), None),
            make_node("n:c1_a", "c1_a", "e.rs", "rust", Some(1), Some("libs/beta")),
            make_node("n:c1_b", "c1_b", "f.rs", "rust", Some(1), Some("libs/beta")),
            make_node(
                "n:c1_c",
                "c1_c",
                "g.go",
                "go",
                Some(1),
                Some("services/gamma"),
            ),
            make_node(
                "n:c2_a",
                "c2_a",
                "h.py",
                "python",
                Some(2),
                Some("services/gamma"),
            ),
            make_node(
                "n:c2_b",
                "c2_b",
                "i.py",
                "python",
                Some(2),
                Some("services/gamma"),
            ),
            make_node("n:c2_c", "c2_c", "j.py", "python", Some(2), None),
        ];

        let links = vec![
            // Cross-community non-Contains links: C0 -> C1 (weight 3)
            make_edge("n:c0_a", "n:c1_a", EdgeKind::Calls, "a.rs", 10),
            make_edge("n:c0_b", "n:c1_a", EdgeKind::Imports, "b.rs", 11),
            make_edge("n:c0_c", "n:c1_b", EdgeKind::References, "c.ts", 12),
            // Contains link across C0 -> C1 MUST be ignored
            make_edge("n:c0_d", "n:c1_c", EdgeKind::Contains, "d.rs", 13),
            // Cross-community non-Contains links: C1 -> C2 (weight 2)
            make_edge("n:c1_a", "n:c2_a", EdgeKind::Calls, "e.rs", 14),
            make_edge("n:c1_c", "n:c2_b", EdgeKind::Documents, "g.go", 15),
            // Intra-community link within C0 MUST be ignored in overview
            make_edge("n:c0_a", "n:c0_b", EdgeKind::Calls, "a.rs", 16),
        ];

        let communities = vec![
            Community {
                id: 0,
                label: "core".to_string(),
                node_ids: vec![
                    "n:c0_a".into(),
                    "n:c0_b".into(),
                    "n:c0_c".into(),
                    "n:c0_d".into(),
                ],
                cohesion: 0.85,
                languages: vec!["rust".into(), "typescript".into()],
            },
            Community {
                id: 1,
                label: "gateway".to_string(),
                node_ids: vec!["n:c1_a".into(), "n:c1_b".into(), "n:c1_c".into()],
                cohesion: 0.9,
                languages: vec!["go".into(), "rust".into()],
            },
            Community {
                id: 2,
                label: "workers".to_string(),
                node_ids: vec!["n:c2_a".into(), "n:c2_b".into(), "n:c2_c".into()],
                cohesion: 1.0,
                languages: vec!["python".into()],
            },
        ];

        let mut extensions = BTreeMap::new();
        extensions.insert(
            "boundary_audit".to_string(),
            serde_json::json!({ "cross_boundary_edges": 5 }),
        );

        GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.to_string(),
            root: ".".to_string(),
            stats: GraphStats {
                total_files: 10,
                total_nodes: nodes.len(),
                total_edges: links.len(),
                extracted_edges: links.len(),
                inferred_edges: 0,
                ambiguous_edges: 0,
                communities: communities.len(),
                languages: BTreeMap::from([
                    ("go".into(), 1),
                    ("python".into(), 3),
                    ("rust".into(), 5),
                    ("typescript".into(), 1),
                ]),
            },
            nodes,
            links,
            communities,
            god_nodes: vec![],
            surprising_bridges: vec![],
            import_cycles: vec![],
            diagnostics: vec![],
            extensions,
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn build_community_overview_aggregates_all_nodes_and_weights_beyond_max_html_nodes() {
        let snap = build_multi_community_snapshot();
        let overview = build_community_overview(&snap);

        let comm_nodes = overview["nodes"].as_array().unwrap();
        assert_eq!(comm_nodes.len(), 3);

        assert_eq!(comm_nodes[0]["id"], 0);
        assert_eq!(comm_nodes[0]["label"], "core");
        assert_eq!(comm_nodes[0]["size"], 4);
        assert_eq!(
            comm_nodes[0]["repos"],
            serde_json::json!(["apps/alpha", "libs/beta"])
        );
        assert_eq!(
            comm_nodes[0]["languages"],
            serde_json::json!(["rust", "typescript"])
        );

        assert_eq!(comm_nodes[1]["id"], 1);
        assert_eq!(comm_nodes[1]["label"], "gateway");
        assert_eq!(comm_nodes[1]["size"], 3);
        assert_eq!(
            comm_nodes[1]["repos"],
            serde_json::json!(["libs/beta", "services/gamma"])
        );

        assert_eq!(comm_nodes[2]["id"], 2);
        assert_eq!(comm_nodes[2]["label"], "workers");
        assert_eq!(comm_nodes[2]["size"], 3);
        assert_eq!(
            comm_nodes[2]["repos"],
            serde_json::json!(["services/gamma"])
        );

        let comm_links = overview["links"].as_array().unwrap();
        assert_eq!(
            comm_links,
            &vec![
                serde_json::json!({ "source": 0, "target": 1, "weight": 3 }),
                serde_json::json!({ "source": 1, "target": 2, "weight": 2 }),
            ]
        );

        // Even when max_html_nodes=2 truncates detail nodes, overview retains all 10 nodes & weights.
        let opts = ExportOptions {
            max_html_nodes: Some(2),
            diff: None,
        };
        let bundle = HtmlExporter.export(&snap, &opts).unwrap();
        let ExportBundle::Single { bytes, .. } = bundle else {
            panic!("expected single html bundle");
        };
        let html = String::from_utf8(bytes).unwrap();
        let start = html.find("const DATA = ").unwrap() + "const DATA = ".len();
        let end = html[start..].find(";\nconst PALETTE").unwrap() + start;
        let data_json: serde_json::Value =
            serde_json::from_str(&html[start..end].replace("<\\/", "</")).unwrap();

        assert_eq!(data_json["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(data_json["stats"]["total_nodes"], 10);
        assert_eq!(data_json["community_graph"], overview);
    }

    #[test]
    fn html_exporter_embeds_lod_overview_repos_escapes_and_is_deterministic() {
        let mut snap = build_multi_community_snapshot();
        let opts = ExportOptions {
            max_html_nodes: Some(4),
            diff: Some(GraphDiff {
                old_root: "old".into(),
                new_root: "new".into(),
                added_nodes: vec![make_node(
                    "</script>xss",
                    "</script>",
                    "xss.rs",
                    "rust",
                    Some(0),
                    None,
                )],
                removed_nodes: vec![],
                added_edges: vec![],
                removed_edges: vec![],
                added_cycles: vec![],
                resolved_cycles: vec![],
            }),
        };
        snap.nodes[0].label = "</script>alpha".to_string();

        let bundle_a = HtmlExporter.export(&snap, &opts).unwrap();
        let bundle_b = HtmlExporter.export(&snap, &opts).unwrap();
        let ExportBundle::Single { bytes: bytes_a, .. } = bundle_a else {
            panic!("expected single html bundle");
        };
        let ExportBundle::Single { bytes: bytes_b, .. } = bundle_b else {
            panic!("expected single html bundle");
        };
        assert_eq!(
            bytes_a, bytes_b,
            "HTML output must be byte-for-byte deterministic"
        );

        let html = String::from_utf8(bytes_a).unwrap();

        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("</script>xss"));
        assert!(!html.contains("</script>alpha"));
        assert!(html.contains("<\\/script>xss"));
        assert!(html.contains("<\\/script>alpha"));

        assert!(html.contains("\"community_graph\""));
        assert!(html.contains("\"repos\""));
        assert!(html.contains("\"extensions\""));
        assert!(html.contains("apps/alpha"));
        assert!(html.contains("libs/beta"));
        assert!(html.contains("services/gamma"));

        assert!(html.contains("Overview"));
        assert!(html.contains("Detail"));
        assert!(html.contains("← All Communities"));
        assert!(html.contains("repo-filter"));
        assert!(html.contains("(DATA?.stats?.total_nodes ?? 0) > (DATA?.nodes?.length ?? 0)"));
        assert!(html.contains("this.scale >= 0.6"));
        assert!(html.contains("Math.min(4.0, Math.max(0.2"));
    }
}
