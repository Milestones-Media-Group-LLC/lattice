# Lattice Brand & Visual Identity Guide

> **Tagline:** *"See the shape of your entire codebase in seconds."*  
> **Descriptor:** Deterministic polyglot knowledge graphs & MCP context engine.

![Lattice Hero Banner](assets/lattice-banner.svg)

---

## 1. Brand Essence

**Lattice** turns complex polyglot repositories into deterministic, provenance-verified architectural knowledge graphs—compiled into a single zero-Python Rust binary (`L0`–`L3`, 49 registered nano-services) for both human engineers and autonomous AI agents.

Our visual and verbal identity reflects four engineering commitments:

1. **Deterministic Speed:** Single Rust binary, parallel `rayon` AST extraction, versioned SHA-256 caching, and sub-second incremental updates.
2. **Epistemic Honesty:** Every relationship carries explicit provenance (`EXTRACTED`, `INFERRED`, or `AMBIGUOUS`), finite `0.0..=1.0` confidence scores, and exact `source_file:line` citations.
3. **Fault-Contained Modularity:** Clean four-layer nano-service boundaries (`ServiceBoundary`, isolated L1 crates, and Shadow-DOM microfrontends with `.fault-boundary` containment).
4. **Zero-CDN Self-Containment:** Every visual artifact—including the interactive `graph.html` explorer and all brand SVGs—renders completely offline with zero external fonts, scripts, or network requests.

---

## 2. Tone of Voice

Lattice speaks like a senior staff systems engineer giving a crisp architectural briefing:

- **Direct:** Lead with what the tool computes and guarantees, never marketing superlatives.
- **Engineering-First:** Cite concrete primitives (`tree-sitter`, `petgraph`, Louvain communities, BM25, SCIP, JSON-RPC 2.0) and real metrics (`9` compiled grammars, `49` nano-services, `19` MCP tools, `17` CLI commands, `7` export formats).
- **Calm Precision:** Communicate blast radius, import cycles, and epistemic uncertainty clearly without alarmist jargon.
- **Evidence-Backed:** Anchor claims in repository artifacts, invariants (`INV-01..INV-08`), and exact symbol/line paths.

| Context | Avoid | Prefer |
| --- | --- | --- |
| Product intro | *"Revolutionary AI-powered next-gen code intelligence!"* | *"See the shape of your entire codebase in seconds. Deterministic polyglot knowledge graphs & MCP context engine."* |
| Provenance | *"Smartly guesses how your code connects."* | *"Tags every edge `EXTRACTED`, `INFERRED`, or `AMBIGUOUS` with `file:line` provenance and `0.0..=1.0` confidence."* |
| UI / MFE | *"Modern cloud-ready web dashboard."* | *"Zero-CDN Shadow-DOM `graph.html` explorer with LOD community overview, viewport culling, and `.fault-boundary` isolation."* |

---

## 3. Color Palette

All surfaces share the exact palette defined in [`crates/lattice-report/src/exporters/html.rs`](../crates/lattice-report/src/exporters/html.rs) so CLI outputs, documentation diagrams, social cards, and the interactive `graph.html` explorer feel visually continuous.

| Swatch | Token Name | Hex | CSS Variable (`html.rs`) | Role Across CLI / UI / HTML / Diagrams |
| --- | --- | --- | --- | --- |
| ⬛ | **Obsidian Navy** | `#0b1020` | `--bg` | Primary dark canvas background across `graph.html`, banners, and diagrams |
| ⬛ | **Deep Void** | `#020617` | — | Stats pills, search/dropdown inputs, table headers, active pill foreground text |
| 🟦 | **Slate Panel** | `#0f172a` | `--panel` | Header bars, sidebar drawers, HUD inspector cards, pipeline stage containers |
| 🟦 | **Subtle Border** | `#1e293b` | `--border` | Card hairlines, panel dividers, dot-grid matrices, table cell rules |
| 🟦 | **Elevated Border** | `#334155` | — | HUD card outlines, button/input borders, hover card highlights |
| ⬜ | **Primary Text** | `#e2e8f0` | `--text` | Primary labels, node titles, body copy, emphasized stats values (`#f8fafc` for display headings) |
| 🌫️ | **Muted Text** | `#94a3b8` | `--muted` | Subtitles, file paths, metadata captions, inactive navigation tabs |
| 🩵 | **Primary Sky Cyan** | `#38bdf8` | `--accent` | Brand wordmark accent (`LATTICE GRAPH`), active tabs/toggles, primary super-node selection, `INFERRED` pipeline badge |
| 💚 | **Extracted Emerald** | `#34d399` | `--ok` | `EXTRACTED` provenance badges, deterministic AST/SCIP edges, added-node diff metrics |
| 💜 | **Inferred Violet** | `#a78bfa` | `PALETTE[4]` | `INFERRED` dashed graph edges, secondary community hulls, AI/MCP surface accents |
| 🟨 | **Bridge Amber** | `#fbbf24` | `--warn` | Cross-community bridges (`SurprisingBridgesPass`), `AMBIGUOUS` warnings, blast-radius counters |
| 🟥 | **Blast-Radius Coral** | `#fb7185` | `--danger` | `.fault-boundary` alerts, `AMBIGUOUS` / error severity tags, removed-node diff metrics |

> **Provenance Color Convention:** In the interactive `graph.html` explorer and graph visualizations, **Emerald (`#34d399`)** denotes verified `EXTRACTED` structural/SCIP links, **Violet (`#a78bfa`)** or **Sky Cyan (`#38bdf8`)** denotes `INFERRED` / heuristic relationships, **Amber (`#fbbf24`)** highlights cross-community bridges and `AMBIGUOUS` signals, and **Coral (`#fb7185`)** flags faults, removals, and high-risk diagnostics.

---

## 4. Typography Tokens

Lattice enforces a **zero-CDN system font stack** matching [`crates/lattice-report/src/exporters/html.rs`](../crates/lattice-report/src/exporters/html.rs) so every exported HTML artifact and SVG renders crisply offline across macOS, Linux, and Windows.

- **UI & Display Sans:** `system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`
- **Technical & Provenance Monospace:** `ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace`

| Role | Font Family | Size | Weight | Tracking | Color |
| --- | --- | --- | --- | --- | --- |
| **Hero Wordmark (`LATTICE`)** | Sans | `60px` | `800` | `-0.6px` | `#f8fafc` → `#cbd5e1` |
| **Tagline / Display Subhead** | Sans | `20px` | `600` | `0` | `#e2e8f0` |
| **MFE Shell Brand (`LATTICE GRAPH`)** | Sans | `15px` | `800` | `+0.06em` | `#38bdf8` |
| **Section / Stage Heading** | Sans | `15px` | `700` | `+0.03em` | `#f8fafc` / `#38bdf8` |
| **HUD Symbol Title** | Sans | `18px` | `700` | `0` | `#f8fafc` |
| **Body / UI Control / Tab** | Sans | `11.5px–14.5px` | `400–600` | `0` | `#e2e8f0` / `#94a3b8` |
| **Provenance Badge / Path / CLI** | Monospace | `9.5px–11.5px` | `600–700` | `+0.02em` | `#34d399` / `#cbd5e1` |

---

## 5. Logo & Mark Usage Rules

### Mark Anatomy

The Lattice mark ([`lattice-mark.svg`](assets/lattice-mark.svg)) is a **19-node order-2 isometric hexagonal crystal lattice** enclosed in a `512×512` rounded obsidian container (`rx="96"`):

- **Outer Hexagonal Ring:** Represents deterministic structural boundaries and containment.
- **Interlocking Isometric Struts:** Represent cross-module call, import, inheritance, and manifest relationships.
- **Cyan → Emerald → Violet Spectrum:** Flows top-left (`#38bdf8`) through the emerald core (`#34d399`) to bottom-right (`#a78bfa`), symbolizing raw ingestion transforming into verified graph structure and semantic insight.

### Clear Space & Minimum Sizing

- **Clear Space:** Maintain at least **`0.25 × W`** unobstructed padding around all sides of the outer rounded square (or outer hex vertices when used unboxed), where `W` is the rendered width of the mark.
- **Minimum Size:**
  - Standalone crystal mark (`lattice-mark.svg`): **`24×24 px`** digital minimum (`16×16 px` favicon permissible with simplified crisp container).
  - Horizontal banner lockup (`lattice-banner.svg`): **`240 px`** minimum width for legible tagline/badge rendering.

### Dark & Light Surface Rules

- **Dark Surfaces (Default):** Place the mark or banner directly on Obsidian Navy (`#0b1020`), Slate (`#0f172a`), or darker neutral backgrounds (`#020617`).
- **Light Surfaces (Docs, Slides, Print):** Always retain the `#0b1020` rounded container (`rx="96"` or `rx="20"`) with its `#1e293b` border—never strip the dark container and place luminous cyan/emerald strokes directly onto pure white backgrounds where contrast collapses.

### Don'ts

- Do **not** stretch, skew, rotate, or alter the 60° isometric geometry of the hexagonal lattice.
- Do **not** substitute custom external webfonts (`@import` / Google Fonts) inside official SVG assets.
- Do **not** replace semantic provenance colors (Emerald / Violet / Amber / Coral) with off-brand hues.

---

## 6. Visual Asset Inventory

All official brand assets live in [`docs/assets/`](assets/) and are self-contained (zero external URLs, valid XML).

| Asset | Dimensions | Format | Primary Use |
| --- | --- | --- | --- |
| [`docs/assets/lattice-banner.svg`](assets/lattice-banner.svg) | `1280 × 360` | SVG | `README.md` hero banner, documentation headers, release notes |
| [`docs/assets/lattice-mark.svg`](assets/lattice-mark.svg) | `512 × 512` | SVG | App icon, favicon, crates/workspace emblem, profile avatar |
| [`docs/assets/lattice-pipeline.svg`](assets/lattice-pipeline.svg) | `1200 × 340` | SVG | 3-stage architecture overview (`1. INGEST` → `2. BUILD GRAPH` → `3. EXPLORE & AUTOMATE`) |
| [`docs/assets/lattice-explorer-preview.svg`](assets/lattice-explorer-preview.svg) | `1200 × 680` | SVG | Preview of the zero-CDN Shadow-DOM `graph.html` MFE explorer |
| [`docs/assets/lattice-social-preview.png`](assets/lattice-social-preview.png) | Social Card | PNG | GitHub repository social preview & OpenGraph sharing card |

### Pipeline Architecture (`lattice-pipeline.svg`)

![Lattice 3-Stage Pipeline](assets/lattice-pipeline.svg)

### Interactive Explorer Preview (`lattice-explorer-preview.svg`)

![Lattice Explorer Preview](assets/lattice-explorer-preview.svg)

### Mark & Social Card (`lattice-mark.svg` & `lattice-social-preview.png`)

| App Mark (`512 × 512`) | Social Preview Card |
| :---: | :---: |
| <img src="assets/lattice-mark.svg" alt="Lattice Mark" width="200" /> | <img src="assets/lattice-social-preview.png" alt="Lattice Social Preview" width="380" /> |

---

## 7. Canonical Metrics for Documentation & Diagrams

When updating diagrams or promotional copy, verify counts against the workspace rather than hardcoding stale figures:

- **Compiled Language Grammars:** 9 native `tree-sitter` grammars (`lang-rust`, `lang-dart`, `lang-go`, `lang-python`, `lang-js-ts`, `lang-proto`, `lang-html`, `lang-css`) plus Markdown/YAML/JSON and binary SCIP / manifest / git corpus extractors
- **Registered Nano-Services:** 49 nano-services across `L0`–`L3` (`lattice services`)
- **MCP Surface:** 19 typed tools across 9 `McpToolModule`s over `stdio` and pure-std `HTTP/SSE`
- **CLI & Export Surface:** 17 CLI subcommands and 7 export formats (`json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, `mermaid`)
- **Dogfood Reference Snapshot (Explorer Preview):** `Files: 76 · Nodes: 1,035 · Edges: 3,053 · Communities: 97`
