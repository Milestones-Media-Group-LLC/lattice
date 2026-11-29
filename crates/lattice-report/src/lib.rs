use anyhow::{Context, Result};
use lattice_core::GraphSnapshot;
use std::fs;
use std::path::Path;

/// Render a Graphify-compatible `GRAPH_REPORT.md` architecture summary.
pub fn render_markdown_report(snap: &GraphSnapshot) -> String {
    let mut out = String::new();
    out.push_str("# Lattice Knowledge Graph Report\n\n");
    out.push_str(&format!("- **Root:** `{}`\n", snap.root));
    out.push_str(&format!(
        "- **Files indexed:** {}\n",
        snap.stats.total_files
    ));
    out.push_str(&format!("- **Nodes:** {}\n", snap.stats.total_nodes));
    out.push_str(&format!(
        "- **Edges:** {} (`EXTRACTED`: {}, `INFERRED`: {}, `AMBIGUOUS`: {})\n",
        snap.stats.total_edges,
        snap.stats.extracted_edges,
        snap.stats.inferred_edges,
        snap.stats.ambiguous_edges
    ));
    out.push_str(&format!(
        "- **Communities:** {}\n\n",
        snap.stats.communities
    ));

    if !snap.stats.languages.is_empty() {
        out.push_str("## Languages\n\n| Language | Files |\n| --- | ---: |\n");
        for (lang, count) in &snap.stats.languages {
            out.push_str(&format!("| `{lang}` | {count} |\n"));
        }
        out.push('\n');
    }

    if !snap.god_nodes.is_empty() {
        out.push_str("## God Nodes (Highest Connectivity)\n\n");
        out.push_str("| Symbol | Kind | File | Degree (In / Out) |\n| --- | --- | --- | ---: |\n");
        for g in &snap.god_nodes {
            out.push_str(&format!(
                "| `{}` | `{:?}` | `{}` | {} ({} / {}) |\n",
                g.label, g.kind, g.source_file, g.degree, g.in_degree, g.out_degree
            ));
        }
        out.push('\n');
    }

    if !snap.communities.is_empty() {
        out.push_str("## Communities (Subsystems)\n\n");
        out.push_str(
            "| ID | Label | Nodes | Cohesion | Languages |\n| ---: | --- | ---: | ---: | --- |\n",
        );
        for c in snap.communities.iter().take(25) {
            out.push_str(&format!(
                "| {} | `{}` | {} | {:.2} | {} |\n",
                c.id,
                c.label,
                c.node_ids.len(),
                c.cohesion,
                c.languages.join(", ")
            ));
        }
        out.push('\n');
    }

    if !snap.surprising_bridges.is_empty() {
        out.push_str("## Cross-Community Bridges\n\n");
        out.push_str("| Source | Target | Relation | Communities | Confidence |\n| --- | --- | --- | --- | --- |\n");
        for b in &snap.surprising_bridges {
            out.push_str(&format!(
                "| `{}` | `{}` | `{:?}` | C{} → C{} | `{:?}` |\n",
                b.source_label,
                b.target_label,
                b.relation,
                b.source_community,
                b.target_community,
                b.confidence
            ));
        }
        out.push('\n');
    }

    if !snap.import_cycles.is_empty() {
        out.push_str("## Import Cycles\n\n");
        for cycle in &snap.import_cycles {
            out.push_str(&format!("- {}\n", cycle.join(" ↔ ")));
        }
        out.push('\n');
    }

    out.push_str("## Suggested Exploration Commands\n\n```bash\n");
    if let Some(top) = snap.god_nodes.first() {
        out.push_str(&format!("lattice explain \"{}\"\n", top.id));
        out.push_str(&format!("lattice impact \"{}\"\n", top.id));
    }
    if let Some(bridge) = snap.surprising_bridges.first() {
        out.push_str(&format!(
            "lattice path \"{}\" \"{}\"\n",
            bridge.source, bridge.target
        ));
    }
    out.push_str("```\n");

    out
}

/// Write `GRAPH_REPORT.md` to disk.
pub fn write_markdown_report(snap: &GraphSnapshot, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, render_markdown_report(snap))
        .with_context(|| format!("failed to write {}", path.display()))
}

/// Write a self-contained, zero-CDN interactive HTML explorer (`graph.html`).
pub fn write_interactive_html(snap: &GraphSnapshot, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Cap embedded view to top 400 nodes by degree for smooth 60fps canvas rendering.
    let mut node_subset = snap.nodes.clone();
    node_subset.truncate(400);
    let kept: std::collections::HashSet<&str> = node_subset.iter().map(|n| n.id.as_str()).collect();
    let link_subset: Vec<_> = snap
        .links
        .iter()
        .filter(|e| kept.contains(e.source.as_str()) && kept.contains(e.target.as_str()))
        .cloned()
        .collect();

    let payload = serde_json::json!({
        "stats": snap.stats,
        "nodes": node_subset,
        "links": link_subset,
        "communities": snap.communities,
    });
    let json_data = serde_json::to_string(&payload)?.replace("</", "<\\/");

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Lattice Knowledge Graph</title>
<style>
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; background: #0b1020; color: #e2e8f0; font-family: system-ui, -apple-system, sans-serif; display: flex; height: 100vh; overflow: hidden; }}
  aside {{ width: 320px; border-right: 1px solid #1e293b; padding: 16px; overflow-y: auto; background: #0f172a; }}
  main {{ flex: 1; position: relative; }}
  canvas {{ width: 100%; height: 100%; display: block; }}
  h1 {{ font-size: 16px; margin: 0 0 8px; letter-spacing: 0.04em; color: #38bdf8; }}
  input {{ width: 100%; padding: 8px 10px; border-radius: 6px; border: 1px solid #334155; background: #020617; color: #f8fafc; margin-bottom: 12px; }}
  .stat {{ font-size: 12px; color: #94a3b8; margin-bottom: 12px; line-height: 1.5; }}
  .item {{ padding: 6px 8px; border-radius: 6px; cursor: pointer; font-size: 12px; border: 1px solid transparent; margin-bottom: 4px; }}
  .item:hover {{ background: #1e293b; border-color: #334155; }}
  .meta {{ font-size: 11px; color: #64748b; }}
</style>
</head>
<body>
<aside>
  <h1>LATTICE GRAPH</h1>
  <div class="stat" id="stats"></div>
  <input id="search" placeholder="Filter nodes or files..." />
  <div id="list"></div>
</aside>
<main><canvas id="c"></canvas></main>
<script>
const DATA = {json_data};
const palette = ['#38bdf8','#34d399','#f472b6','#fbbf24','#a78bfa','#fb7185','#2dd4bf','#f97316'];
const canvas = document.getElementById('c');
const ctx = canvas.getContext('2d');
const statsEl = document.getElementById('stats');
const listEl = document.getElementById('list');
const searchEl = document.getElementById('search');

statsEl.innerHTML = `Files: <b>${{DATA.stats.total_files}}</b> · Nodes: <b>${{DATA.stats.total_nodes}}</b> · Edges: <b>${{DATA.stats.total_edges}}</b> · Communities: <b>${{DATA.stats.communities}}</b>`;

const nodes = DATA.nodes.map((n, i) => {{
  const angle = (i / Math.max(1, DATA.nodes.length)) * Math.PI * 2;
  const r = 160 + ((n.community || 0) % 5) * 45;
  return {{ ...n, x: Math.cos(angle) * r, y: Math.sin(angle) * r, vx: 0, vy: 0 }};
}});
const byId = new Map(nodes.map(n => [n.id, n]));
const links = DATA.links.map(l => ({{ ...l, s: byId.get(l.source), t: byId.get(l.target) }})).filter(l => l.s && l.t);

let selected = null;
function renderList(q = '') {{
  const ql = q.toLowerCase();
  const filtered = nodes.filter(n => !ql || n.label.toLowerCase().includes(ql) || n.source_file.toLowerCase().includes(ql)).slice(0, 80);
  listEl.innerHTML = filtered.map(n => `<div class="item" data-id="${{n.id}}"><b>${{n.label}}</b><div class="meta">${{n.kind}} · ${{n.source_file}}:${{n.line}}</div></div>`).join('');
  listEl.querySelectorAll('.item').forEach(el => el.onclick = () => {{ selected = byId.get(el.dataset.id); }});
}}
searchEl.oninput = e => renderList(e.target.value);
renderList();

function resize() {{ canvas.width = canvas.clientWidth; canvas.height = canvas.clientHeight; }}
window.onresize = resize; resize();

let tick = 0;
function step() {{
  if (tick < 140) {{
    for (let i = 0; i < nodes.length; i++) {{
      for (let j = i + 1; j < nodes.length; j++) {{
        const dx = nodes[j].x - nodes[i].x, dy = nodes[j].y - nodes[i].y;
        const d2 = dx*dx + dy*dy + 80;
        const f = 900 / d2;
        nodes[i].vx -= dx * f * 0.01; nodes[i].vy -= dy * f * 0.01;
        nodes[j].vx += dx * f * 0.01; nodes[j].vy += dy * f * 0.01;
      }}
    }}
    for (const l of links) {{
      const dx = l.t.x - l.s.x, dy = l.t.y - l.s.y;
      l.s.vx += dx * 0.008; l.s.vy += dy * 0.008;
      l.t.vx -= dx * 0.008; l.t.vy -= dy * 0.008;
    }}
    for (const n of nodes) {{
      n.vx = (n.vx - n.x * 0.002) * 0.84;
      n.vy = (n.vy - n.y * 0.002) * 0.84;
      n.x += n.vx; n.y += n.vy;
    }}
    tick++;
  }}
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  ctx.save();
  ctx.translate(canvas.width / 2, canvas.height / 2);
  ctx.strokeStyle = 'rgba(148,163,184,0.18)';
  for (const l of links) {{
    ctx.beginPath(); ctx.moveTo(l.s.x, l.s.y); ctx.lineTo(l.t.x, l.t.y); ctx.stroke();
  }}
  for (const n of nodes) {{
    const isSel = selected && selected.id === n.id;
    ctx.fillStyle = isSel ? '#ffffff' : palette[(n.community || 0) % palette.length];
    ctx.beginPath(); ctx.arc(n.x, n.y, isSel ? 7 : 4, 0, Math.PI * 2); ctx.fill();
    if (isSel || n.kind === 'file') {{
      ctx.fillStyle = '#cbd5e1'; ctx.font = '11px system-ui';
      ctx.fillText(n.label, n.x + 8, n.y + 3);
    }}
  }}
  ctx.restore();
  requestAnimationFrame(step);
}}
requestAnimationFrame(step);
</script>
</body>
</html>
"#
    );

    fs::write(path, html).with_context(|| format!("failed to write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{GraphStats, GRAPH_SCHEMA_VERSION};
    use std::collections::BTreeMap;
    use tempfile::tempdir;

    #[test]
    fn writes_markdown_and_html_reports() {
        let snap = GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.into(),
            root: ".".into(),
            stats: GraphStats {
                total_files: 1,
                total_nodes: 2,
                total_edges: 1,
                extracted_edges: 1,
                inferred_edges: 0,
                ambiguous_edges: 0,
                communities: 1,
                languages: BTreeMap::from([("rust".into(), 1)]),
            },
            nodes: vec![],
            links: vec![],
            communities: vec![],
            god_nodes: vec![],
            surprising_bridges: vec![],
            import_cycles: vec![],
        };
        let dir = tempdir().unwrap();
        let md = dir.path().join("GRAPH_REPORT.md");
        let html = dir.path().join("graph.html");
        write_markdown_report(&snap, &md).unwrap();
        write_interactive_html(&snap, &html).unwrap();
        assert!(fs::read_to_string(md)
            .unwrap()
            .contains("Lattice Knowledge Graph Report"));
        assert!(fs::read_to_string(html).unwrap().contains("LATTICE GRAPH"));
    }
}
