# Monorepos & CI Automation

Lattice is built for polyglot monorepos—combining multi-repo federation, zero-SCIP manifest cross-linking, Level-of-Detail (LOD) HTML exploration, git churn analysis, and deterministic PR blast-radius gates.

---

## Indexing Multi-Repo Workspaces (`lattice federate`)

Run `lattice federate` from a monorepo root to index all subrepositories into a single cross-linked graph (implemented in [`crates/lattice-app/src/federation.rs`](../crates/lattice-app/src/federation.rs)):

```bash
lattice federate /path/to/monorepo --html
```

By default, output artifacts (`graph.json`, `GRAPH_REPORT.md`, `cache.json`, and optional `graph.html`) are written to `<root>/.lattice/federated/`.

### Two Ways to Select Repositories

1. **Automatic `.gitrepo` discovery (default):**
   When `--repo` is omitted, Lattice walks recursively under `<root>` looking for `.gitrepo` marker files.
   - Skips `.git`, `target`, `node_modules`, `.lattice`, `.scratch`, `bin`, `.dart_tool`, and `build`.
   - Stops descending into a directory once a `.gitrepo` file is found (so nested `.gitrepo` files inside an already-discovered subrepo are ignored).
   - Names each repo after its normalized relative path (for example `apps/alpha`, `services/beta`).

2. **Explicit `--repo name=path` targets:**
   Pass repeatable `--repo` flags to override discovery and map any directory layout explicitly (relative paths resolve against `<root>`, and a bare `path` without `=` uses the normalized path as its repo name):

   ```bash
   lattice federate . \
     --repo core=../shared-core \
     --repo api=services/api \
     --out .lattice/federated \
     --html
   ```

### Shared Cache & Repo-Prefixed Identities

- **Shared extraction cache (`<out>/cache.json`):** Lattice slices the shared cache per repo prefix (`<repo>/`) before parallel extraction and writes updated entries back into `<out>/cache.json`. Pass `--no-cache` to bypass it.
- **Collision-free IDs and metadata:** Every node and edge from subrepo `<repo>` receives:
  - Prefixed IDs: `file:<repo>/<rel_path>`, `sym:<repo>/<rel_path>::...`, and `<repo>/<id>` for custom IDs.
  - Prefixed `source_file`, `meta.package_root`, and `meta.manifest_path`.
  - `Node.meta["repo"] = "<repo>"` on every node for filtering in `lattice search --repo` and `graph.html`.

---

## Zero-SCIP Cross-Repo Linking via Manifests

Even without running external SCIP compilers, the `federated` (and `default` / `scip`) pipeline links packages and source imports across repositories using [`ManifestCorpusExtractor`](../crates/lattice-extract/src/extractors/manifest.rs) and [`ManifestRefResolver`](../crates/lattice-graph/src/manifest_resolver.rs):

| Ecosystem | Manifest Parsed | Cross-Repo Linking Behavior |
| --- | --- | --- |
| **Rust (Cargo)** | `Cargo.toml` | Indexes `[package] name` (normalizing hyphens to underscores, e.g. `shared-core` → `shared_core`) and `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, `[workspace.dependencies]`, and `[target.*.dependencies]`. Resolves Rust `use other_crate::mod::Item;` imports directly to `<pkg_root>/src/mod.rs`, `src/mod/mod.rs`, or `src/lib.rs` (`EXTRACTED`, `0.94`–`0.98`). |
| **Dart / Flutter** | `pubspec.yaml` | Indexes `name:` and dependencies, resolving `import 'package:<pkg>/path.dart';` across packages and subrepos directly to `<pkg_root>/lib/path.dart` (`EXTRACTED`, `0.96`). |
| **Go** | `go.mod` | Indexes `module <path>` and `require` blocks. Matches Go imports by longest `module` prefix and resolves subpackages (such as `github.com/org/repo/pkg/sub`) to `<pkg_root>/pkg/sub/*.go` (preferring `<subpkg>.go`, skipping `_test.go`, `EXTRACTED`, `0.95`). |
| **Protobuf** | `*.proto` | Indexes `package foo.v1;` declarations and resolves `import "foo/v1/common.proto";` or relative `./`/`../` imports across repo boundaries (`EXTRACTED`, `0.95`–`0.96`). |

In addition, [`FederatedRepoResolver`](../crates/lattice-graph/src/resolvers.rs) resolves explicit `repo:path`, `repo::Symbol`, and `<repo>/<path>` references as well as unique cross-repo path suffixes (such as Markdown links pointing to `services/beta/README.md`).

---

## Navigating 30k+ Node Graphs in `graph.html`

Large monorepo graphs often exceed tens of thousands of nodes—too dense to lay out raw AST symbols on a single 2D canvas. [`HtmlExporter`](../crates/lattice-report/src/exporters/html.rs) keeps `graph.html` snappy while preserving full architectural context:

1. **LOD Community Overview (`Overview` vs `Detail`):**
   - Detail nodes embedded in `graph.html` are capped by default at the top **400** nodes sorted by total degree (`in + out`).
   - Meanwhile, `build_community_overview` aggregates **100% of `snap.nodes`** and **100% of cross-community non-`Contains` edges** into `community_graph`.
   - Whenever `stats.total_nodes > nodes.length`, `<lattice-canvas>` opens automatically in **Overview** mode—rendering each subsystem as a logarithmically scaled super-node connected by weighted cross-community edges.
2. **Repo Filter Dropdown:**
   When `meta.repo` tags are present, `<lattice-canvas>` renders an **All repos (N)** selector (`#repo-filter`) so you can isolate a single repository in both `Overview` and `Detail` modes.
3. **Click-to-Drill-Down & Frustum Culling:**
   Click any community bubble (or sidebar community card) to switch into **Detail** mode scoped to that community; click **← All Communities** to zoom back out. During rendering, off-screen nodes/edges are culled from the viewport and labels hide automatically below `60%` zoom.

---

## Git Churn Hotspots & Co-Change Coupling

When `git` is available, [`GitHistoryCorpusExtractor`](../crates/lattice-extract/src/extractors/git.rs) enriches indexed files with recent commit history (defaults: `max_commits = 200`, `min_co_changes = 2`, `max_files_per_commit = 25`):

- **Node metadata:** Adds `meta.git_commits` (commit count touching the file) and `meta.git_last_commit_ts` (Unix timestamp) to file and document nodes.
- **Jaccard co-change edges:** Files modified together in at least `2` commits (ignoring bulk commits touching `> 25` files) gain `References` (`Confidence::Inferred`) edges with `meta.kind = "git_co_change"`, `meta.co_change_commits`, and Jaccard score clamped to `0.30..=0.95`.
- **Hotspot ranking (`ChurnHotspotsPass`):** Computes `risk_score = commits * ln(2.0 + degree)` across the graph and stores the top 15 hotspots in `GraphSnapshot.extensions["churn_hotspots"]`.

---

## PR Blast-Radius Automation (`lattice pr-impact`)

Compare a baseline `graph.json` (e.g., from your target branch) against a PR head `graph.json` using [`lattice pr-impact`](../crates/lattice-app/src/pr_impact.rs):

```bash
lattice pr-impact base-graph.json head-graph.json --depth 3 --max-items 25 --markdown
```

### Risk Classification Rules

| Risk Level | Trigger Conditions |
| --- | --- |
| **`HIGH`** | Introduced `>= 1` new import cycle, OR `blast_radius_count >= 25`, OR `impacted_repos >= 3`, OR `cross_boundary_delta >= 10` |
| **`MEDIUM`** | Not `HIGH`, AND (`blast_radius_count >= 5`, OR `impacted_repos >= 2`, OR `cross_boundary_delta > 0`) |
| **`LOW`** | All remaining contained changes (or no structural diff) |

### GitHub Actions Job Example

Add a job to your CI workflow that builds both the PR head graph and the base branch graph (or downloads a cached base artifact), then writes the `pr-impact` Markdown risk report directly to `$GITHUB_STEP_SUMMARY`:

```yaml
jobs:
  lattice-pr-impact:
    if: github.event_name == 'pull_request'
    runs-on: ubuntu-latest
    steps:
      - name: Checkout PR head
        uses: actions/checkout@v4
        with:
          path: head
          fetch-depth: 0

      - name: Checkout PR base
        uses: actions/checkout@v4
        with:
          path: base
          ref: ${{ github.base_ref }}
          fetch-depth: 0

      - uses: dtolnay/rust-toolchain@stable

      - name: Install Lattice CLI
        run: cargo install --locked --git https://github.com/Milestones-Media-Group-LLC/lattice.git lattice-cli

      - name: Build base & head knowledge graphs
        run: |
          # Replace `build` with `federate` for multi-repo workspaces
          lattice build base --out .lattice-base
          lattice build head --out .lattice-head

      - name: Publish PR blast-radius summary
        run: |
          lattice pr-impact .lattice-base/graph.json .lattice-head/graph.json \
            --depth 3 --max-items 25 --markdown >> "$GITHUB_STEP_SUMMARY"
```

---

## Lattice's Own Two-Trunk True CI/CD & Microrelease Pipeline

Lattice ships through a two-trunk Modified Git Flow pipeline defined across [`.github/workflows/`](../.github/workflows/ci.yml) and [`.context/orchestration/workflow.md`](../.context/orchestration/workflow.md):

1. **Tier 1 Integration CI ([`ci.yml`](../.github/workflows/ci.yml)):** Runs on every work PR to `integration` and every `integration` push (`cargo fmt`, `-D warnings --locked` tests, 5-feature extractor isolation matrix, `INV-04` crate isolation, release script & SemVer verification, and self-graph dogfooding), gated by `All Quality Gates Passed`.
2. **Tier 2 Production Hardening & Auto-Promote ([`hardening.yml`](../.github/workflows/hardening.yml)):** Triggers automatically on every push to `integration` (as well as `main` pushes and promotions), executing release-mode Linux tests, macOS tests/builds, and Windows tests/builds (`Production Hardening Certified`). Once all gates pass on `integration`, the workflow pushes a disposable `ci-bot/promote/integration-<short_sha>` branch, records certified checks, and automatically merge-commits the promotion PR into `main` so `integration` itself is never deleted or diverged.
3. **Automated Microreleases & 5-Platform Binaries ([`rc-autotag.yml`](../.github/workflows/rc-autotag.yml) + [`release.yml`](../.github/workflows/release.yml)):** Immediately after promotion lands on `main`, GitHub Actions computes the next RC tag (`v0.1.0-rc.1`, automatically advancing patch versions to `v0.1.1-rc.1`, `v0.1.2-rc.1`, etc. across stable promotions), compiles binaries across **5 targets** (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`), and publishes a GitHub Release with `SHA256SUMS.txt`, checksum-updated `lattice.rb`, and [`scripts/install.sh`](../scripts/install.sh) — retaining only the latest **4** RC pre-releases automatically while keeping all promoted `vX.Y.Z` releases permanently.
   - **Continuous vs. Manual Promotion:** Set repository variable `LATTICE_AUTO_PROMOTE=true` for zero-touch stable promotion on every hardened merge, or manually dispatch `release.yml` with `promote=true` when promoting a vetted RC candidate to `vX.Y.Z`.

---

## See Also

- [Getting Started](getting-started.md)
- [CLI Reference](cli-reference.md)
- [MCP Server & AI Agents](mcp-and-agents.md)
- [Extending Lattice](extending-lattice.md)
