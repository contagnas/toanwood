#!/usr/bin/env bash
set -euo pipefail

repo=${1:?Expected a GitHub repository}
tag=${2:?Expected a starter tone release tag}
destination=${3:?Expected a destination directory}
release=$(gh api "repos/$repo/releases/tags/$tag" --jq '.id')
[[ $release =~ ^[0-9]+$ ]]

mkdir -p -- "$destination"
gh release download "$tag" --repo "$repo" --dir "$destination" --pattern '*.nam' --pattern '*.wav'
checksums=$(gh api --paginate --slurp "repos/$repo/releases/$release/assets?per_page=100" | jq -er '
  [.[][] | select(.name | test("\\.(nam|wav)$"))] |
  if length > 0 and all(.[];
    (.name | test("^[a-zA-Z0-9][a-zA-Z0-9._-]*\\.(nam|wav)$")) and
    (.digest // "" | test("^sha256:[a-f0-9]{64}$")) and
    .state == "uploaded")
  then .[] | "\(.digest | ltrimstr("sha256:"))  \(.name)"
  else error("Missing or invalid starter tone release assets") end
')
(cd -- "$destination" && sha256sum --strict --status -c - <<< "$checksums")
count=$(wc -l <<< "$checksums")
[[ $(find "$destination" -maxdepth 1 -type f -printf '.' | wc -c) -eq $count ]]
echo "Verified $count starter tones from $tag."
