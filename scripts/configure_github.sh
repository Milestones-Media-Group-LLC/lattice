#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
REPO="Milestones-Media-Group-LLC/lattice"
[[ "${1:-}" == "" || "${1:-}" == "--apply" ]] || {
  echo "usage: $0 [--apply]" >&2
  exit 2
}

gh auth status

for branch in main integration; do
  gh api "repos/$REPO/branches/$branch" --jq '.name' >/dev/null
  for workflow in pr-policy.yml ci.yml hardening.yml rc-autotag.yml release.yml; do
    gh api "repos/$REPO/contents/.github/workflows/$workflow?ref=$branch" --jq '.name' >/dev/null
  done
done

echo "Current repository settings:"
gh api "repos/$REPO" --jq '{default_branch,allow_merge_commit,allow_rebase_merge,allow_squash_merge,allow_auto_merge,delete_branch_on_merge}'

echo "Current repository rulesets:"
gh api --paginate "repos/$REPO/rulesets?includes_parents=false" --jq '.[] | {id,name,enforcement}'

if [[ "${1:-}" != "--apply" ]]; then
  echo "Dry run complete. Re-run with --apply once all workflows exist on both integration and main."
  exit 0
fi

gh api --method PATCH "repos/$REPO" \
  -f default_branch=integration \
  -F allow_merge_commit=true \
  -F allow_rebase_merge=true \
  -F allow_squash_merge=false \
  -F allow_auto_merge=true \
  -F allow_update_branch=true \
  -F delete_branch_on_merge=false >/dev/null

for pair in 'Integration integration' 'Main main'; do
  read -r name file <<<"$pair"
  ids="$(gh api --paginate "repos/$REPO/rulesets?includes_parents=false" --jq ".[] | select(.name == \"$name\") | .id")"
  if [[ -z "$ids" ]]; then
    gh api --method POST "repos/$REPO/rulesets" --input ".github/rulesets/$file.json" --jq '{id,name,enforcement}'
  elif [[ "$ids" =~ ^[0-9]+$ ]]; then
    gh api --method PUT "repos/$REPO/rulesets/$ids" --input ".github/rulesets/$file.json" --jq '{id,name,enforcement}'
  else
    echo "error: ambiguous ruleset '$name'; refusing to modify" >&2
    exit 1
  fi
done
