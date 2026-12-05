#!/usr/bin/env python3
"""Updates packaging/homebrew/lattice.rb with version and verified SHA256SUMS."""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import sys
import tempfile
import unittest

REQUIRED_TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)
TAG_RE = re.compile(r"^v([0-9]+\.[0-9]+\.[0-9]+(?:-rc\.[1-9][0-9]*)?)$")
SUM_LINE_RE = re.compile(r"^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$")


def parse_checksums(checksums_text: str, tag: str) -> dict[str, str]:
    by_filename: dict[str, str] = {}
    for line in checksums_text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        m = SUM_LINE_RE.match(stripped)
        if not m:
            continue
        digest, fname = m.group(1).lower(), Path(m.group(2)).name
        by_filename[fname] = digest

    resolved: dict[str, str] = {}
    for target in REQUIRED_TARGETS:
        expected_archive = f"lattice-{tag}-{target}.tar.gz"
        if expected_archive not in by_filename:
            raise ValueError(
                f"Missing SHA-256 entry for required archive '{expected_archive}'"
            )
        resolved[target] = by_filename[expected_archive]
    return resolved


def render_formula(template: str, tag: str, target_sums: dict[str, str]) -> str:
    m = TAG_RE.match(tag.strip())
    if not m:
        raise ValueError(f"Invalid tag '{tag}' (expected vX.Y.Z or vX.Y.Z-rc.N)")
    clean_version = m.group(1)

    out_lines: list[str] = []
    pending_target: str | None = None
    seen_targets: set[str] = set()
    version_updated = False

    for line in template.splitlines(keepends=True):
        if re.match(r'^\s*version\s+"[^"]*"', line):
            line = re.sub(
                r'(^\s*version\s+")[^"]*(")',
                rf"\g<1>{clean_version}\g<2>",
                line,
                count=1,
            )
            version_updated = True
            out_lines.append(line)
            continue

        matched_target = None
        if "url " in line:
            for target in REQUIRED_TARGETS:
                if f"-{target}.tar.gz" in line:
                    matched_target = target
                    break
        if matched_target is not None:
            pending_target = matched_target
            out_lines.append(line)
            continue

        if pending_target is not None and re.match(r'^\s*sha256\s+"[^"]*"', line):
            digest = target_sums[pending_target]
            line = re.sub(
                r'(^\s*sha256\s+")[^"]*(")',
                rf"\g<1>{digest}\g<2>",
                line,
                count=1,
            )
            seen_targets.add(pending_target)
            pending_target = None
            out_lines.append(line)
            continue

        out_lines.append(line)

    if not version_updated:
        raise ValueError("Formula missing top-level `version` field")
    missing = set(REQUIRED_TARGETS) - seen_targets
    if missing:
        raise ValueError(f"Formula did not update sha256 for targets: {sorted(missing)}")

    rendered = "".join(out_lines)
    if "REPLACE_WITH_" in rendered:
        raise ValueError("Rendered formula still contains REPLACE_WITH_ placeholder(s)")
    return rendered


class HomebrewUpdaterTests(unittest.TestCase):
    TEMPLATE = """class Lattice < Formula
  desc "Lattice"
  homepage "https://github.com/Milestones-Media-Group-LLC/lattice"
  version "0.1.0"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_APPLE_DARWIN_SHA256"
    else
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_X86_64_APPLE_DARWIN_SHA256"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_UNKNOWN_LINUX_GNU_SHA256"
    else
      url "https://github.com/Milestones-Media-Group-LLC/lattice/releases/download/v#{version}/lattice-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_X86_64_UNKNOWN_LINUX_GNU_SHA256"
    end
  end
end
"""

    def test_round_trip_and_fail_closed(self) -> None:
        sums_lines = [
            f"{str(i) * 64}  lattice-v0.1.1-rc.2-{t}.tar.gz"
            for i, t in enumerate(REQUIRED_TARGETS, start=1)
        ]
        parsed = parse_checksums("\n".join(sums_lines), "v0.1.1-rc.2")
        rendered = render_formula(self.TEMPLATE, "v0.1.1-rc.2", parsed)
        self.assertIn('version "0.1.1-rc.2"', rendered)
        for i, target in enumerate(REQUIRED_TARGETS, start=1):
            self.assertIn(f'sha256 "{str(i) * 64}"', rendered)
            self.assertIn(target, rendered)
        self.assertNotIn("REPLACE_WITH_", rendered)

        # Missing target must fail closed.
        incomplete = "\n".join(sums_lines[:-1])
        with self.assertRaises(ValueError):
            parse_checksums(incomplete, "v0.1.1-rc.2")

        # File write integration check.
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "lattice.rb"
            p.write_text(rendered, encoding="utf-8")
            self.assertEqual(p.read_text(encoding="utf-8"), rendered)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Update Homebrew formula from SHA256SUMS.txt")
    parser.add_argument("--version", help="Release tag (vX.Y.Z or vX.Y.Z-rc.N)")
    parser.add_argument("--checksums", type=Path, help="Path to SHA256SUMS.txt")
    parser.add_argument("--formula", type=Path, help="Path to Homebrew formula file")
    parser.add_argument("--self-test", action="store_true", help="Run built-in unit tests")
    args = parser.parse_args(argv)

    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(HomebrewUpdaterTests)
        res = unittest.TextTestRunner(verbosity=2).run(suite)
        return 0 if res.wasSuccessful() else 1

    if not (args.version and args.checksums and args.formula):
        parser.error("--version, --checksums, and --formula are required unless --self-test")

    checksums = parse_checksums(args.checksums.read_text(encoding="utf-8"), args.version)
    rendered = render_formula(
        args.formula.read_text(encoding="utf-8"), args.version, checksums
    )
    args.formula.write_text(rendered, encoding="utf-8")
    print(f"Updated {args.formula} for {args.version}.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
