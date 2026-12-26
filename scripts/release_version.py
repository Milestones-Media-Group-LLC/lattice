#!/usr/bin/env python3
"""Release versioning, SemVer sync, and microrelease tag helper for Lattice."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
from typing import Iterable, Optional
import unittest

BASE_SEMVER_RE = re.compile(r"^([0-9]+)\.([0-9]+)\.([0-9]+)$")
WORKSPACE_SEMVER_RE = re.compile(r"^([0-9]+)\.([0-9]+)\.([0-9]+)(?:-dev)?$")
TAG_SEMVER_RE = re.compile(r"^v([0-9]+)\.([0-9]+)\.([0-9]+)(?:-rc\.([1-9][0-9]*))?$")


@dataclass(frozen=True, order=True)
class ParsedTag:
    major: int
    minor: int
    patch: int
    rc: Optional[int]
    raw: str

    @property
    def base_tuple(self) -> tuple[int, int, int]:
        return (self.major, self.minor, self.patch)

    @property
    def base_str(self) -> str:
        return f"{self.major}.{self.minor}.{self.patch}"


def parse_base_semver(raw: str) -> tuple[int, int, int]:
    cleaned = raw.strip()
    m = BASE_SEMVER_RE.match(cleaned)
    if not m:
        raise ValueError(f"Invalid SemVer '{cleaned}' (expected strict X.Y.Z)")
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)))


def parse_workspace_semver(raw: str) -> tuple[int, int, int]:
    cleaned = raw.strip()
    m = WORKSPACE_SEMVER_RE.match(cleaned)
    if not m:
        raise ValueError(f"Invalid workspace SemVer '{cleaned}' (expected X.Y.Z or X.Y.Z-dev)")
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)))


def parse_tag(raw: str) -> Optional[ParsedTag]:
    cleaned = raw.strip()
    m = TAG_SEMVER_RE.match(cleaned)
    if not m:
        return None
    major, minor, patch, rc = m.groups()
    return ParsedTag(
        major=int(major),
        minor=int(minor),
        patch=int(patch),
        rc=int(rc) if rc is not None else None,
        raw=cleaned,
    )


def run_git(root: Path, args: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-C", str(root), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def git_stdout(root: Path, args: list[str]) -> str:
    proc = run_git(root, args)
    if proc.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} failed ({proc.returncode}): {proc.stderr.strip()}"
        )
    return proc.stdout.strip()


def _rewrite_toml_section_key(
    content: str, target_section: str, key: str, new_value: str
) -> tuple[str, bool]:
    lines = content.splitlines(keepends=True)
    section = ""
    changed = False
    sec_re = re.compile(r"^\s*\[([^\[\]]+)\]\s*(?:#.*)?$")
    key_re = re.compile(rf'^(\s*{re.escape(key)}\s*=\s*")([^"]*)(".*)$')
    out: list[str] = []

    for line in lines:
        stripped = line.rstrip("\r\n")
        sm = sec_re.match(stripped)
        if sm:
            section = sm.group(1).strip()
            out.append(line)
            continue
        if section == target_section:
            km = key_re.match(stripped)
            if km:
                ending = line[len(stripped) :]
                out.append(f"{km.group(1)}{new_value}{km.group(3)}{ending}")
                changed = True
                continue
        out.append(line)

    return "".join(out), changed


def _rewrite_cargo_lock_local_packages(
    lock_path: Path, local_pkg_names: set[str], new_ver: str
) -> bool:
    if not lock_path.exists():
        return False
    content = lock_path.read_text(encoding="utf-8")
    lines = content.splitlines(keepends=True)

    pkg_header_re = re.compile(r"^\s*\[\[package\]\]\s*(?:#.*)?$")
    other_table_re = re.compile(r"^\s*\[(?:\[[^\[\]]+\]|[^\[\]]+)\]\s*(?:#.*)?$")
    name_re = re.compile(r'^(\s*name\s*=\s*")([^"]+)(".*)$')
    ver_re = re.compile(r'^(\s*version\s*=\s*")([^"]+)(".*)$')
    source_re = re.compile(r"^\s*source\s*=")

    out_lines: list[str] = []
    block: list[str] = []
    in_pkg = False
    old_versions: dict[str, str] = {}
    changed = False

    def flush_block() -> None:
        nonlocal changed
        if not block:
            return
        pkg_name: Optional[str] = None
        has_source = False
        ver_idx: Optional[int] = None
        ver_prefix = ""
        ver_old = ""
        ver_suffix = ""
        for idx, bline in enumerate(block):
            stripped = bline.rstrip("\r\n")
            if source_re.match(stripped):
                has_source = True
            nm = name_re.match(stripped)
            if nm:
                pkg_name = nm.group(2).strip()
            vm = ver_re.match(stripped)
            if vm:
                ver_idx = idx
                ver_prefix = vm.group(1)
                ver_old = vm.group(2)
                ver_suffix = vm.group(3) + bline[len(stripped) :]
        if (
            not has_source
            and pkg_name in local_pkg_names
            and ver_idx is not None
            and ver_old != new_ver
        ):
            block[ver_idx] = f"{ver_prefix}{new_ver}{ver_suffix}"
            old_versions[pkg_name] = ver_old
            changed = True
        out_lines.extend(block)
        block.clear()

    for line in lines:
        stripped = line.rstrip("\r\n")
        if pkg_header_re.match(stripped):
            if in_pkg:
                flush_block()
            in_pkg = True
            block.append(line)
        elif in_pkg and other_table_re.match(stripped):
            flush_block()
            in_pkg = False
            out_lines.append(line)
        elif in_pkg:
            block.append(line)
        else:
            out_lines.append(line)

    if in_pkg:
        flush_block()

    if old_versions:
        for idx, line in enumerate(out_lines):
            updated = line
            for pkg_name, old_ver in old_versions.items():
                needle = f'"{pkg_name} {old_ver}"'
                if needle in updated:
                    updated = updated.replace(needle, f'"{pkg_name} {new_ver}"')
                    changed = True
            out_lines[idx] = updated

    new_content = "".join(out_lines)
    if changed and new_content != content:
        lock_path.write_text(new_content, encoding="utf-8")
        return True
    return False


def verify_workspace(root: Path, expected: Optional[str] = None) -> tuple[str, dict[str, str]]:
    errors: list[str] = []
    discovered: dict[str, str] = {}

    version_path = root / "VERSION"
    if not version_path.is_file():
        raise ValueError(f"Missing VERSION file at {version_path}")
    version_str = version_path.read_text(encoding="utf-8").strip()
    parse_workspace_semver(version_str)
    discovered["VERSION"] = version_str

    target_version = version_str
    if expected is not None:
        parse_workspace_semver(expected)
        target_version = expected.strip()
        if version_str != target_version:
            errors.append(f"VERSION is '{version_str}', expected '{target_version}'")

    cargo_path = root / "Cargo.toml"
    if not cargo_path.is_file():
        raise ValueError(f"Missing workspace Cargo.toml at {cargo_path}")
    cargo_data = tomllib.loads(cargo_path.read_text(encoding="utf-8"))
    ws_ver = cargo_data.get("workspace", {}).get("package", {}).get("version")
    if not isinstance(ws_ver, str):
        errors.append("Cargo.toml missing [workspace.package].version string")
    else:
        ws_ver = ws_ver.strip()
        discovered["Cargo.toml:[workspace.package].version"] = ws_ver
        if ws_ver != target_version:
            errors.append(
                f"Cargo.toml [workspace.package].version is '{ws_ver}', expected '{target_version}'"
            )

    local_pkgs: set[str] = set()
    crates_dir = root / "crates"
    member_cargos = sorted(crates_dir.glob("*/Cargo.toml")) if crates_dir.is_dir() else []
    if not member_cargos:
        errors.append(f"No member crates found under {crates_dir}")

    for member in member_cargos:
        rel = str(member.relative_to(root))
        mdata = tomllib.loads(member.read_text(encoding="utf-8"))
        pkg = mdata.get("package", {})
        name = pkg.get("name")
        if not isinstance(name, str) or not name.strip():
            errors.append(f"{rel} missing [package].name")
            continue
        local_pkgs.add(name.strip())
        ver = pkg.get("version")
        if isinstance(ver, dict) and ver.get("workspace") is True:
            resolved = ws_ver if isinstance(ws_ver, str) else "__MISSING_WORKSPACE_VERSION__"
        elif isinstance(ver, str):
            resolved = ver.strip()
        else:
            resolved = "__MISSING_VERSION__"
        discovered[rel] = resolved
        if resolved != target_version:
            errors.append(f"{rel} resolves to '{resolved}', expected '{target_version}'")

    lock_path = root / "Cargo.lock"
    if not lock_path.is_file():
        errors.append(f"Missing Cargo.lock at {lock_path}")
    else:
        ldata = tomllib.loads(lock_path.read_text(encoding="utf-8"))
        packages = ldata.get("package", [])
        seen_local: set[str] = set()
        for pkg in packages:
            if not isinstance(pkg, dict) or "source" in pkg:
                continue
            name = pkg.get("name")
            if isinstance(name, str) and name.strip() in local_pkgs:
                cname = name.strip()
                seen_local.add(cname)
                lver = str(pkg.get("version", "")).strip()
                discovered[f"Cargo.lock:{cname}"] = lver
                if lver != target_version:
                    errors.append(
                        f"Cargo.lock package '{cname}' is '{lver}', expected '{target_version}'"
                    )
        missing_from_lock = sorted(local_pkgs - seen_local)
        if missing_from_lock:
            errors.append(
                f"Cargo.lock missing local workspace package(s): {', '.join(missing_from_lock)}"
            )

    if errors:
        raise ValueError("; ".join(errors))
    return target_version, discovered


def sync_workspace(root: Path, new_version: str) -> str:
    parse_workspace_semver(new_version)
    clean_ver = new_version.strip()

    (root / "VERSION").write_text(f"{clean_ver}\n", encoding="utf-8")

    ws_cargo = root / "Cargo.toml"
    ws_content = ws_cargo.read_text(encoding="utf-8")
    new_ws_content, changed = _rewrite_toml_section_key(
        ws_content, "workspace.package", "version", clean_ver
    )
    if not changed:
        raise ValueError("Failed to locate [workspace.package].version in Cargo.toml")
    ws_cargo.write_text(new_ws_content, encoding="utf-8")

    local_pkgs: set[str] = set()
    crates_dir = root / "crates"
    for member in sorted(crates_dir.glob("*/Cargo.toml")):
        mcontent = member.read_text(encoding="utf-8")
        mdata = tomllib.loads(mcontent)
        pkg = mdata.get("package", {})
        if isinstance(pkg.get("name"), str):
            local_pkgs.add(pkg["name"].strip())
        if isinstance(pkg.get("version"), str):
            updated_member, mchanged = _rewrite_toml_section_key(
                mcontent, "package", "version", clean_ver
            )
            if not mchanged:
                raise ValueError(f"Failed to update [package].version in {member}")
            member.write_text(updated_member, encoding="utf-8")

    _rewrite_cargo_lock_local_packages(root / "Cargo.lock", local_pkgs, clean_ver)
    verify_workspace(root, expected=clean_ver)
    return clean_ver


def compute_next_rc(
    base_version: str,
    all_tags: Iterable[str],
    point_tags: Iterable[str],
) -> tuple[Optional[str], bool]:
    """Determines the next RC tag (or reuses existing RC on HEAD, or returns None if released)."""
    base_tuple = parse_workspace_semver(base_version)
    parsed_point = [p for p in (parse_tag(t) for t in point_tags) if p is not None]

    if any(p.rc is None for p in parsed_point):
        return (None, False)

    point_rcs = [p for p in parsed_point if p.rc is not None]
    if point_rcs:
        best = max(point_rcs, key=lambda p: (p.major, p.minor, p.patch, p.rc or 0))
        return (best.raw, True)

    parsed_all = [p for p in (parse_tag(t) for t in all_tags) if p is not None]
    ge_stable = [p for p in parsed_all if p.rc is None and p.base_tuple >= base_tuple]

    if ge_stable:
        highest = max(ge_stable, key=lambda p: p.base_tuple)
        target_base = (highest.major, highest.minor, highest.patch + 1)
    else:
        target_base = base_tuple

    matching_rcs = [
        p.rc
        for p in parsed_all
        if p.base_tuple == target_base and p.rc is not None
    ]
    next_num = (max(matching_rcs) + 1) if matching_rcs else 1
    return (f"v{target_base[0]}.{target_base[1]}.{target_base[2]}-rc.{next_num}", False)


def _flatten_release_payload(payload: object) -> list[dict]:
    if not isinstance(payload, list):
        raise ValueError("Expected JSON array of GitHub release objects")
    out: list[dict] = []
    for item in payload:
        if isinstance(item, dict):
            out.append(item)
        elif isinstance(item, list):
            for nested in item:
                if isinstance(nested, dict):
                    out.append(nested)
    return out


def select_stale_rc_releases(
    releases: Iterable[dict],
    keep: int = 4,
    protect_tag: Optional[str] = None,
) -> list[str]:
    """Returns stale RC release tags older than the newest `keep` non-draft RC prereleases."""
    if keep < 1:
        raise ValueError("keep must be >= 1")

    by_tag: dict[str, ParsedTag] = {}
    for rel in releases:
        if not isinstance(rel, dict):
            continue
        if rel.get("draft") or not rel.get("prerelease"):
            continue
        raw_tag = rel.get("tag_name")
        if not isinstance(raw_tag, str):
            continue
        parsed = parse_tag(raw_tag)
        if parsed is None or parsed.rc is None:
            continue
        by_tag[parsed.raw] = parsed

    ordered_desc = sorted(
        by_tag.values(),
        key=lambda p: (p.major, p.minor, p.patch, p.rc or 0),
        reverse=True,
    )
    kept = {p.raw for p in ordered_desc[:keep]}
    if protect_tag:
        cleaned = protect_tag.strip()
        if cleaned:
            kept.add(cleaned)

    stale_desc = [p.raw for p in ordered_desc if p.raw not in kept]
    stale_desc.reverse()
    return stale_desc


def resolve_rc_from_git(root: Path, rc_input: str, main_ref: str) -> tuple[str, str, str]:
    main_sha = git_stdout(root, ["rev-parse", f"{main_ref}^{{commit}}"])
    all_raw_tags = [t.strip() for t in git_stdout(root, ["tag", "-l", "v*"]).splitlines() if t.strip()]

    target_tag: str
    if rc_input.strip() == "latest":
        candidates: list[ParsedTag] = []
        for raw in all_raw_tags:
            parsed = parse_tag(raw)
            if parsed is None or parsed.rc is None:
                continue
            sha = git_stdout(root, ["rev-parse", f"refs/tags/{parsed.raw}^{{commit}}"])
            anc = run_git(root, ["merge-base", "--is-ancestor", sha, main_sha])
            if anc.returncode == 0:
                candidates.append(parsed)
        if not candidates:
            raise ValueError(f"No RC tags (vX.Y.Z-rc.N) found as ancestors of {main_ref}")
        best = max(candidates, key=lambda p: (p.major, p.minor, p.patch, p.rc or 0))
        target_tag = best.raw
    else:
        parsed = parse_tag(rc_input)
        if parsed is None or parsed.rc is None:
            raise ValueError(
                f"Invalid RC tag '{rc_input}' (expected vX.Y.Z-rc.N or 'latest')"
            )
        target_tag = parsed.raw

    parsed_target = parse_tag(target_tag)
    assert parsed_target is not None
    sha = git_stdout(root, ["rev-parse", f"refs/tags/{target_tag}^{{commit}}"])
    anc = run_git(root, ["merge-base", "--is-ancestor", sha, main_sha])
    if anc.returncode != 0:
        raise ValueError(
            f"Tag '{target_tag}' ({sha}) is not an ancestor of {main_ref} ({main_sha})"
        )

    sha_version_raw = git_stdout(root, ["show", f"{sha}:VERSION"])
    sha_version_tuple = parse_workspace_semver(sha_version_raw)
    if parsed_target.base_tuple < sha_version_tuple:
        raise ValueError(
            f"RC tag '{target_tag}' base version {parsed_target.base_str} is older than "
            f"{sha}:VERSION ({sha_version_raw.strip()})"
        )

    return (target_tag, parsed_target.base_str, sha)


class ReleaseVersionTests(unittest.TestCase):
    def _write_synthetic_workspace(self, root: Path, ver: str = "0.1.0") -> None:
        (root / "VERSION").write_text(f"{ver}\n", encoding="utf-8")
        (root / "Cargo.toml").write_text(
            f'[workspace]\nmembers = ["crates/lattice-core", "crates/lattice-cli"]\n\n'
            f'[workspace.package]\nversion = "{ver}"\nedition = "2021"\n\n'
            f'[workspace.dependencies]\nanyhow = "1.0"\n',
            encoding="utf-8",
        )
        for name in ("lattice-core", "lattice-cli"):
            cdir = root / "crates" / name
            cdir.mkdir(parents=True, exist_ok=True)
            (cdir / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion.workspace = true\n',
                encoding="utf-8",
            )
        (root / "Cargo.lock").write_text(
            f'version = 3\n\n'
            f'[[package]]\nname = "anyhow"\nversion = "1.0.105"\n'
            f'source = "registry+https://github.com/rust-lang/crates.io-index"\n\n'
            f'[[package]]\nname = "lattice-core"\nversion = "{ver}"\n\n'
            f'[[package]]\nname = "lattice-cli"\nversion = "{ver}"\n'
            f'dependencies = [\n  "anyhow",\n  "lattice-core {ver}",\n]\n',
            encoding="utf-8",
        )

    def test_verify_and_sync_workspace(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_synthetic_workspace(root, "0.1.0")
            verified, _ = verify_workspace(root)
            self.assertEqual(verified, "0.1.0")

            # Introduce drift in VERSION vs Cargo.toml and assert failure.
            (root / "VERSION").write_text("0.2.0\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                verify_workspace(root)

            # Sync should align VERSION, Cargo.toml, and local Cargo.lock entries only.
            synced = sync_workspace(root, "0.2.0")
            self.assertEqual(synced, "0.2.0")
            verified_after, _ = verify_workspace(root, expected="0.2.0")
            self.assertEqual(verified_after, "0.2.0")
            lock_text = (root / "Cargo.lock").read_text(encoding="utf-8")
            self.assertIn('name = "anyhow"\nversion = "1.0.105"', lock_text)
            self.assertIn('lattice-core 0.2.0', lock_text)

    def test_next_rc_microrelease_progression(self) -> None:
        self.assertEqual(compute_next_rc("0.1.0", [], []), ("v0.1.0-rc.1", False))
        self.assertEqual(
            compute_next_rc("0.1.0", ["v0.1.0-rc.1"], []),
            ("v0.1.0-rc.2", False),
        )
        self.assertEqual(
            compute_next_rc("0.1.0", ["v0.1.0-rc.1", "v0.1.0"], []),
            ("v0.1.1-rc.1", False),
        )
        self.assertEqual(
            compute_next_rc("0.1.0", ["v0.1.0", "v0.1.1", "v0.1.1-rc.2"], []),
            ("v0.1.2-rc.1", False),
        )
        self.assertEqual(
            compute_next_rc("0.2.0", ["v0.1.0", "v0.1.2"], []),
            ("v0.2.0-rc.1", False),
        )
        self.assertEqual(
            compute_next_rc("0.1.0", ["v0.1.0-rc.1"], ["v0.1.0-rc.1"]),
            ("v0.1.0-rc.1", True),
        )
        self.assertEqual(
            compute_next_rc("0.1.0", ["v0.1.0"], ["v0.1.0"]),
            (None, False),
        )

    def test_resolve_rc_on_synthetic_git_repo(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_synthetic_workspace(root, "0.1.0")
            git_stdout(root, ["init", "-b", "main"])
            git_stdout(root, ["config", "user.name", "Lattice Test"])
            git_stdout(root, ["config", "user.email", "test@lattice.local"])
            git_stdout(root, ["config", "commit.gpgsign", "false"])
            git_stdout(root, ["add", "."])
            git_stdout(root, ["commit", "-m", "init 0.1.0"])
            sha1 = git_stdout(root, ["rev-parse", "HEAD"])
            git_stdout(root, ["tag", "-a", "v0.1.0-rc.1", "-m", "rc1", sha1])

            (root / "README.md").write_text("second commit\n", encoding="utf-8")
            git_stdout(root, ["add", "README.md"])
            git_stdout(root, ["commit", "-m", "microrelease 2"])
            sha2 = git_stdout(root, ["rev-parse", "HEAD"])
            git_stdout(root, ["tag", "-a", "v0.1.1-rc.1", "-m", "rc2", sha2])

            tag, ver, sha = resolve_rc_from_git(root, "latest", "main")
            self.assertEqual((tag, ver, sha), ("v0.1.1-rc.1", "0.1.1", sha2))

            tag1, ver1, rsha1 = resolve_rc_from_git(root, "v0.1.0-rc.1", "main")
            self.assertEqual((tag1, ver1, rsha1), ("v0.1.0-rc.1", "0.1.0", sha1))

            # Non-ancestor tag must be rejected.
            git_stdout(root, ["checkout", "-b", "side", sha1])
            (root / "SIDE.md").write_text("side branch\n", encoding="utf-8")
            git_stdout(root, ["add", "SIDE.md"])
            git_stdout(root, ["commit", "-m", "side commit"])
            side_sha = git_stdout(root, ["rev-parse", "HEAD"])
            git_stdout(root, ["tag", "-a", "v0.1.2-rc.1", "-m", "side rc", side_sha])
            git_stdout(root, ["checkout", "main"])
            with self.assertRaises(ValueError):
                resolve_rc_from_git(root, "v0.1.2-rc.1", "main")

            # Backwards tag against VERSION must be rejected.
            sync_workspace(root, "0.2.0")
            git_stdout(root, ["add", "."])
            git_stdout(root, ["commit", "-m", "bump to 0.2.0"])
            sha3 = git_stdout(root, ["rev-parse", "HEAD"])
            git_stdout(root, ["tag", "-a", "v0.1.9-rc.1", "-m", "stale", sha3])
            with self.assertRaises(ValueError):
                resolve_rc_from_git(root, "v0.1.9-rc.1", "main")

    def test_select_stale_rc_releases_retention(self) -> None:
        def rel(tag: str, prerelease: bool = True, draft: bool = False) -> dict:
            return {"tag_name": tag, "prerelease": prerelease, "draft": draft}

        # <= 4 RCs keeps everything.
        self.assertEqual(
            select_stale_rc_releases(
                [rel("v0.1.0-rc.1"), rel("v0.1.0-rc.2"), rel("v0.1.0-rc.3"), rel("v0.1.0-rc.4")],
                keep=4,
            ),
            [],
        )

        # Keeps newest 4 RCs across versions; never touches stable, draft, or non-RC releases.
        mixed = [
            rel("v0.1.0", prerelease=False),
            rel("v0.1.0-rc.1"),
            rel("v0.1.0-rc.2"),
            rel("v0.1.0-rc.3"),
            rel("v0.1.1-rc.1"),
            rel("v0.1.1-rc.2"),
            rel("v0.1.1-rc.3"),
            rel("v0.1.1-rc.4", draft=True),
            rel("v0.1.0-custom"),
        ]
        self.assertEqual(
            select_stale_rc_releases(mixed, keep=4),
            ["v0.1.0-rc.1", "v0.1.0-rc.2"],
        )

        # protect_tag preserves an explicit tag even if older than the top N.
        self.assertEqual(
            select_stale_rc_releases(mixed, keep=4, protect_tag="v0.1.0-rc.1"),
            ["v0.1.0-rc.2"],
        )

        # Flattening supports both flat arrays and `gh api --paginate --slurp` nested arrays.
        nested = [[rel("v0.1.0-rc.1"), rel("v0.1.0-rc.2")], [rel("v0.1.0-rc.3"), rel("v0.1.0-rc.4"), rel("v0.1.0-rc.5")]]
        self.assertEqual(
            select_stale_rc_releases(_flatten_release_payload(nested), keep=4),
            ["v0.1.0-rc.1"],
        )

    def test_dev_workspace_semver(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self._write_synthetic_workspace(root, ver="0.1.0")
            self.assertEqual(sync_workspace(root, "0.2.0-dev"), "0.2.0-dev")
            ver, _ = verify_workspace(root, expected="0.2.0-dev")
            self.assertEqual(ver, "0.2.0-dev")
            self.assertEqual(
                compute_next_rc("0.2.0-dev", ["v0.1.0", "v0.2.0-dev.1"], ["v0.2.0-dev.1"]),
                ("v0.2.0-rc.1", False),
            )
            with self.assertRaises(ValueError):
                parse_workspace_semver("0.2.0-beta")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Lattice release versioning and microrelease RC utility"
    )
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_verify = sub.add_parser("verify", help="Verify VERSION, Cargo.toml, and Cargo.lock sync")
    p_verify.add_argument("--root", type=Path, default=Path("."))
    p_verify.add_argument("--expected", type=str, default=None)

    p_sync = sub.add_parser("sync", help="Sync VERSION, Cargo.toml, and Cargo.lock to X.Y.Z")
    p_sync.add_argument("version", type=str)
    p_sync.add_argument("--root", type=Path, default=Path("."))

    p_next = sub.add_parser("next-rc", help="Compute next RC tag for a commit")
    p_next.add_argument("--root", type=Path, default=Path("."))
    p_next.add_argument("--sha", type=str, default="HEAD")
    p_next.add_argument("--format", choices=("text", "kv"), default="text")

    p_prune = sub.add_parser(
        "prune-rc-candidates",
        help="Read GitHub Releases JSON from stdin and list stale RC tags beyond --keep",
    )
    p_prune.add_argument("--keep", type=int, default=4)
    p_prune.add_argument("--protect", type=str, default=None)

    p_resolve = sub.add_parser("resolve-rc", help="Resolve and verify RC tag on main")
    p_resolve.add_argument("rc_tag", type=str)
    p_resolve.add_argument("--root", type=Path, default=Path("."))
    p_resolve.add_argument("--main-ref", type=str, default="origin/main")

    sub.add_parser("self-test", help="Run built-in unit tests")

    args = parser.parse_args(argv)

    if args.cmd == "verify":
        ver, discovered = verify_workspace(args.root.resolve(), args.expected)
        print(f"Verified workspace version {ver} ({len(discovered)} entries matched).")
        return 0

    if args.cmd == "sync":
        ver = sync_workspace(args.root.resolve(), args.version)
        print(f"Synchronized VERSION, Cargo.toml, and Cargo.lock to {ver}.")
        return 0

    if args.cmd == "next-rc":
        root = args.root.resolve()
        full_sha = git_stdout(root, ["rev-parse", f"{args.sha}^{{commit}}"])
        base_ver = (root / "VERSION").read_text(encoding="utf-8").strip()
        raw_all = git_stdout(root, ["tag", "-l", "v*"]).splitlines()
        raw_point = git_stdout(root, ["tag", "--points-at", full_sha]).splitlines()
        next_tag, existing = compute_next_rc(base_ver, raw_all, raw_point)
        if next_tag is None:
            return 0
        if args.format == "kv":
            print(f"tag={next_tag}")
            print(f"existing={'true' if existing else 'false'}")
        else:
            print(next_tag)
        return 0

    if args.cmd == "prune-rc-candidates":
        raw_stdin = sys.stdin.read().strip()
        releases = _flatten_release_payload(json.loads(raw_stdin)) if raw_stdin else []
        for stale in select_stale_rc_releases(
            releases, keep=args.keep, protect_tag=args.protect
        ):
            print(stale)
        return 0

    if args.cmd == "resolve-rc":
        root = args.root.resolve()
        tag, version, sha = resolve_rc_from_git(root, args.rc_tag, args.main_ref)
        print(f"tag={tag}")
        print(f"version={version}")
        print(f"sha={sha}")
        return 0

    if args.cmd == "self-test":
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReleaseVersionTests)
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        return 0 if result.wasSuccessful() else 1

    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
