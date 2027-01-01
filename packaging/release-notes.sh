#!/usr/bin/env bash
# The notes of a GitHub release: RELEASE_NOTES.md, then the version's section of CHANGELOG.md.
#   packaging/release-notes.sh 0.2.0
set -euo pipefail
cd "$(dirname "$0")/.."
version="${1:?usage: release-notes.sh <version>}"
changes="$(awk -v v="$version" '/^## /{on = ($2 == v); next} on' CHANGELOG.md)"
[ -n "${changes//[[:space:]]/}" ] || { echo "CHANGELOG.md says nothing about $version" >&2; exit 1; }
cat packaging/RELEASE_NOTES.md
printf '\n## What changed in %s\n%s\n' "$version" "$changes"
