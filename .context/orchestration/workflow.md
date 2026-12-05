# Branch, CI/CD, and Microrelease Workflow

Lattice follows Milestones Media Group's **Two-Trunk Modified Git Flow** for continuous integration, cross-platform production hardening, automatic microreleases, and published binaries.

## Branches & Promotion Model

- **`integration`** (default development trunk): Rebase-only PRs, linear history. Accepts `{user}/{feature|fix|chore|docs|refactor|test|perf|ci|build|hotfix|spike}/{slug}` branches (plus same-repo automation branches such as `dependabot/*`, `renovate/*`, `github-actions/*`, or `ci-bot/*`).
- **`main`** (production release trunk): Merge-commit promotion PRs from same-repository `integration`, `{user}/promote/{slug}`, or `{user}/hotfix/{slug}`.
- **No backmerges:** Never merge `main` back into `integration`. Always rebase feature branches on `integration`, and bring any hotfix changes back into `integration` through a normal work-branch PR (e.g., cherry-pick). Never force-push protected trunks (`integration` or `main`).

## Automated Pipeline Stages

1. **PR Branch Policy ([`pr-policy.yml`](../../.github/workflows/pr-policy.yml)):** Guards PRs targeting `integration` and `main` against invalid source branches or cross-fork promotions to `main`.
2. **Tier 1 CI ([`ci.yml`](../../.github/workflows/ci.yml)):** Runs on `integration` PRs and pushes: `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, 5-feature `lattice-extract` isolation matrix, `INV-04` L1 crate isolation (`cargo tree`), release tooling self-tests & SemVer alignment (`scripts/release_version.py`, `scripts/update_homebrew_formula.py`, shell syntax, ruleset JSONs), and release binary dogfooding (`verify-context` + `lattice build`), gated by `All Quality Gates Passed`.
3. **Tier 2 Production Hardening & Auto-Promote ([`hardening.yml`](../../.github/workflows/hardening.yml)):** Runs on every push to `integration` or `main` (and promotion PRs to `main`): promotion origin guard, contracts/version/context invariants, release-mode Linux tests + feature matrix + dogfood smoke, macOS test + release binary smoke, and Windows test + release binary smoke, gated by `Production Hardening Certified`. When a push on `integration` passes all hardening gates ahead of `main`, `gate` automatically pushes an ephemeral promotion branch `ci-bot/promote/integration-<short_sha>`, records the 7 certified check runs, opens & merge-commits the promotion PR into `main` (falling back to GraphQL auto-merge if rules require it), deletes the ephemeral branch, and proceeds directly to RC tagging + release dispatch.
4. **RC Auto-Tag & Microrelease Dispatch ([`hardening.yml`](../../.github/workflows/hardening.yml) + [`rc-autotag.yml`](../../.github/workflows/rc-autotag.yml)):** Runs automatically after hardened promotion to `main` (with [`rc-autotag.yml`](../../.github/workflows/rc-autotag.yml) serving as an idempotent backup for direct/manual `main` hardening runs). Computes the next candidate via `scripts/release_version.py next-rc` (`v0.1.0-rc.1` initially, bumping automatically to `v0.1.1-rc.1` → `v0.1.2-rc.1` after each stable promotion, or jumping immediately when `VERSION` is bumped), pushes an annotated tag `vX.Y.Z-rc.N`, and dispatches [`release.yml`](../../.github/workflows/release.yml) on `main` (respecting optional repository variable `LATTICE_AUTO_PROMOTE=true`).
5. **5-Platform Binary Release Publishing ([`release.yml`](../../.github/workflows/release.yml)):** Verifies the hardened commit SHA (either via a direct `hardening.yml` `main`/`integration` push run or a tree-equivalent merge commit from an already-hardened `integration` parent), embeds `LATTICE_VERSION` at compile time, builds and packages archives for:
   - `x86_64-unknown-linux-gnu` (`.tar.gz`)
   - `aarch64-unknown-linux-gnu` (`.tar.gz`)
   - `aarch64-apple-darwin` (`.tar.gz`)
   - `x86_64-apple-darwin` (`.tar.gz`)
   - `x86_64-pc-windows-msvc` (`.zip`)
   Then publishes `SHA256SUMS.txt`, checksum-updated `lattice.rb` Homebrew formula, `install.sh`, and all 5 archives to GitHub Releases. Only the latest **4** RC pre-releases (`vX.Y.Z-rc.N`) are retained at a time (older RC releases & tags are automatically pruned while all stable `vX.Y.Z` releases are kept permanently). Set `promote=true` (manual dispatch or `LATTICE_AUTO_PROMOTE=true`) to promote any hardened RC commit to stable `vX.Y.Z`.

## Versioning & Version Bumps

- Root [`VERSION`](../../VERSION) is the single source of truth alongside root [`Cargo.toml`](../../Cargo.toml) (`[workspace.package].version`) and [`Cargo.lock`](../../Cargo.lock).
- Run `task version:check` to verify synchronization, or `task version:sync -- X.Y.Z` on a work branch PR before intentionally starting a new minor or major release series (`0.2.0`, `1.0.0`). Patch microreleases progress automatically without requiring manual version-bump commits.

## Administrative Ruleset Bootstrap

Ruleset definitions live in [`.github/rulesets/integration.json`](../../.github/rulesets/integration.json) and [`.github/rulesets/main.json`](../../.github/rulesets/main.json). After the workflows exist on both `integration` and `main`, apply them via [`scripts/configure_github.sh`](../../scripts/configure_github.sh):

```bash
bash scripts/configure_github.sh
bash scripts/configure_github.sh --apply
```
