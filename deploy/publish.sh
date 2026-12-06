#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || ! $2 =~ ^[0-9a-f]{40}$ ]]; then
  echo 'Usage: deploy-toanwood-production BAZEL_ARCHIVE COMMIT_SHA' >&2
  exit 2
fi
revision=$2
deploy_key=${TOANWOOD_DEPLOY_KEY-}
unset TOANWOOD_DEPLOY_KEY

umask 077
work=$(mktemp -d)
# The Bazel archive contains read-only output directories.
trap 'chmod -R u+w -- "$work" && rm -rf -- "$work"' EXIT
mkdir -- "$work/site"
tar --no-overwrite-dir -xzf "$1" -C "$work/site"
package-toanwood-production "$work/site" "$work/production.tar.gz"

main_ref=$(git ls-remote --exit-code https://github.com/contagnas/toanwood.git refs/heads/main)
read -r latest _ <<< "$main_ref"
[[ $latest =~ ^[0-9a-f]{40}$ ]]
if [[ $latest != "$revision" ]]; then
  echo 'A newer commit is on main. Skipping this build.'
  exit 0
fi

: "${deploy_key:?Configure the production environment secret TOANWOOD_DEPLOY_KEY}"
printf '%s\n' "$deploy_key" > "$work/key"
unset deploy_key
printf '%s\n' 'toanwood.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIG4iK1llKdWxTBf2ITEIbpFWGFuULrM0A7NGJx6cZyAx' > "$work/known_hosts"
ssh -T -i "$work/key" -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes \
  -o UserKnownHostsFile="$work/known_hosts" -o ConnectTimeout=15 \
  toanwood-deploy@toanwood.com "deploy $revision" < "$work/production.tar.gz"
