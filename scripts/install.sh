#!/usr/bin/env bash
set -euo pipefail

REPO="${LATTICE_REPO:-Milestones-Media-Group-LLC/lattice}"
INSTALL_DIR="${LATTICE_INSTALL_DIR:-$HOME/.local/bin}"
VERSION=""
INCLUDE_PRERELEASE=0

usage() {
  cat <<'EOF'
Install prebuilt Lattice binary from GitHub Releases (with SHA-256 verification).

Usage:
  install.sh [--version vX.Y.Z|vX.Y.Z-rc.N] [--prerelease] [--dir <path>] [--repo <owner/repo>]

Options:
  --version <tag>   Install a specific release or RC tag (default: latest release)
  --prerelease      Allow resolving the latest pre-release / RC when --version is omitted
  --dir <path>      Destination bin directory (default: ~/.local/bin or $LATTICE_INSTALL_DIR)
  --repo <slug>     GitHub repository (default: Milestones-Media-Group-LLC/lattice)
  -h, --help        Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version)
      [[ $# -ge 2 ]] || { echo "error: --version requires an argument" >&2; exit 2; }
      VERSION="$2"
      shift 2
      ;;
    --prerelease)
      INCLUDE_PRERELEASE=1
      shift
      ;;
    --dir)
      [[ $# -ge 2 ]] || { echo "error: --dir requires an argument" >&2; exit 2; }
      INSTALL_DIR="$2"
      shift 2
      ;;
    --repo)
      [[ $# -ge 2 ]] || { echo "error: --repo requires an argument" >&2; exit 2; }
      REPO="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

OS_RAW="$(uname -s)"
ARCH_RAW="$(uname -m)"

case "$OS_RAW" in
  Linux)
    case "$ARCH_RAW" in
      x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
      aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
      *)
        echo "error: unsupported Linux architecture '$ARCH_RAW'" >&2
        exit 1
        ;;
    esac
    ;;
  Darwin)
    case "$ARCH_RAW" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      x86_64|amd64) TARGET="x86_64-apple-darwin" ;;
      *)
        echo "error: unsupported macOS architecture '$ARCH_RAW'" >&2
        exit 1
        ;;
    esac
    ;;
  MINGW*|MSYS*|CYGWIN*|Windows_NT)
    echo "error: download the Windows archive lattice-<tag>-x86_64-pc-windows-msvc.zip from GitHub Releases." >&2
    exit 1
    ;;
  *)
    echo "error: unsupported OS '$OS_RAW'" >&2
    exit 1
    ;;
esac

TOKEN="${GH_TOKEN:-${GITHUB_TOKEN:-}}"

api_get() {
  local path="$1"
  local url="https://api.github.com/repos/$REPO/$path"
  if [[ -n "$TOKEN" ]]; then
    curl -fsSL \
      -H "Authorization: Bearer $TOKEN" \
      -H "Accept: application/vnd.github+json" \
      "$url"
  else
    curl -fsSL \
      -H "Accept: application/vnd.github+json" \
      "$url"
  fi
}

resolve_version() {
  if [[ -n "$VERSION" ]]; then
    echo "$VERSION"
    return 0
  fi

  local resolved=""
  if command -v python3 >/dev/null 2>&1; then
    local json=""
    if [[ "$INCLUDE_PRERELEASE" -eq 0 ]]; then
      json="$(api_get "releases/latest" 2>/dev/null || true)"
    fi
    if [[ -z "$json" ]]; then
      json="$(api_get "releases?per_page=20" 2>/dev/null || true)"
    fi
    if [[ -n "$json" ]]; then
      resolved="$(
        INCLUDE_PRERELEASE="$INCLUDE_PRERELEASE" python3 -c '
import json, os, sys
raw = sys.stdin.read().strip()
if not raw:
    sys.exit(0)
data = json.loads(raw)
inc_pre = os.environ.get("INCLUDE_PRERELEASE") == "1"
if isinstance(data, dict) and data.get("tag_name"):
    print(data["tag_name"])
elif isinstance(data, list):
    for rel in data:
        if rel.get("draft"):
            continue
        if not inc_pre and rel.get("prerelease"):
            continue
        if rel.get("tag_name"):
            print(rel["tag_name"])
            break
' <<<"$json"
      )"
    fi
  fi

  if [[ -z "$resolved" ]] && command -v gh >/dev/null 2>&1; then
    if [[ "$INCLUDE_PRERELEASE" -eq 1 ]]; then
      resolved="$(gh release list -R "$REPO" --limit 1 --json tagName --jq '.[0].tagName' 2>/dev/null || true)"
    else
      resolved="$(gh release list -R "$REPO" --exclude-pre-releases --limit 1 --json tagName --jq '.[0].tagName' 2>/dev/null || true)"
    fi
  fi

  if [[ -z "$resolved" ]]; then
    echo "error: could not resolve release tag for $REPO (set --version or GH_TOKEN/gh auth, or pass --prerelease if only RC releases exist)." >&2
    exit 1
  fi
  echo "$resolved"
}

sha256_verify() {
  local archive="$1"
  local sums_file="$2"
  local expected actual
  expected="$(awk -v name="$archive" '$2 == name || $2 == ("*" name) {print $1; exit}' "$sums_file" | tr '[:upper:]' '[:lower:]')"
  if [[ -z "$expected" ]]; then
    echo "error: '$archive' not found in SHA256SUMS.txt" >&2
    exit 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$archive" | awk '{print $1}' | tr '[:upper:]' '[:lower:]')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$archive" | awk '{print $1}' | tr '[:upper:]' '[:lower:]')"
  else
    echo "error: neither sha256sum nor shasum found on PATH" >&2
    exit 1
  fi
  if [[ "$expected" != "$actual" ]]; then
    echo "error: SHA-256 mismatch for $archive (expected $expected, got $actual)" >&2
    exit 1
  fi
}

TAG="$(resolve_version)"
ARCHIVE="lattice-${TAG}-${TARGET}.tar.gz"
STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT

download_assets() {
  local base_url="https://github.com/$REPO/releases/download/$TAG"
  local curl_args=(-fsSL)
  if [[ -n "$TOKEN" ]]; then
    curl_args+=(-H "Authorization: Bearer $TOKEN")
  fi

  if (
    cd "$STAGING"
    curl "${curl_args[@]}" -o "$ARCHIVE" "$base_url/$ARCHIVE" &&
      curl "${curl_args[@]}" -o "SHA256SUMS.txt" "$base_url/SHA256SUMS.txt"
  ); then
    return 0
  fi

  if command -v gh >/dev/null 2>&1; then
    echo "Direct HTTPS download failed; retrying with authenticated gh CLI..." >&2
    gh release download "$TAG" -R "$REPO" -D "$STAGING" -p "$ARCHIVE" -p "SHA256SUMS.txt"
    return 0
  fi

  echo "error: failed to download $ARCHIVE and SHA256SUMS.txt for $REPO@$TAG" >&2
  return 1
}

download_assets

(
  cd "$STAGING"
  sha256_verify "$ARCHIVE" "SHA256SUMS.txt"
  tar -xzf "$ARCHIVE" lattice
)

mkdir -p "$INSTALL_DIR"
cp "$STAGING/lattice" "$INSTALL_DIR/lattice"
chmod +x "$INSTALL_DIR/lattice"

echo "Installed $("$INSTALL_DIR/lattice" --version) to $INSTALL_DIR/lattice"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    echo "Note: $INSTALL_DIR is not on PATH. Add it cleanly with:"
    echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
    ;;
esac
