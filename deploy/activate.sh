#!/usr/bin/env bash
set -euo pipefail
umask 022
export LC_ALL=C

fail() { echo "$*" >&2; exit 1; }

root=${1:-/srv/toanwood/ci}
[[ ${SSH_ORIGINAL_COMMAND:-} =~ ^deploy\ ([0-9a-f]{40})$ ]] || fail 'Expected a deployment commit SHA.'
revision=${BASH_REMATCH[1]}

exec 9>"$root/deploy.lock"
flock 9
previous=$(readlink -- "$root/current")
stage=$(mktemp -d "$root/.incoming.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
archive="$stage/site.tar.gz"
head -c $((96 * 1024 * 1024 + 1)) > "$archive"
[[ $(stat -c %s -- "$archive") -le $((96 * 1024 * 1024)) ]] || fail 'Release archive is too large.'

tar --list --verbose --numeric-owner --quoting-style=escape --file "$archive" > "$stage/members"
total=0
while read -r mode _owner size _date _time name; do
  [[ $size =~ ^[0-9]+$ && ${#size} -le 9 ]] || fail 'Invalid archive member size.'
  case "$name" in
    ./|./downloads/) [[ $mode == d* ]] || fail 'Invalid archive directory.' ;;
    *)
      [[ $mode == -* && $name =~ ^\./(downloads/)?[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || fail 'Invalid archive member.'
      ;;
  esac
  total=$((total + size))
  (( total <= 256 * 1024 * 1024 )) || fail 'Unpacked release is too large.'
done < "$stage/members"

mkdir -p -- "$stage/site/downloads"
tar --extract --no-same-owner --no-same-permissions --no-overwrite-dir --file "$archive" -C "$stage/site"
for file in index.html app.js style.css worklet.js browser_dsp.wasm install.sh downloads/index.html; do
  [[ -s "$stage/site/$file" ]] || fail "Release is missing $file."
done

release="$root/releases/$revision"
if [[ -d $release ]]; then
  diff -qr -- "$stage/site" "$release" || fail 'This commit already has a different release.'
else
  mv -T -- "$stage/site" "$release"
fi

activate() {
  ln -s -- "$1" "$stage/next"
  mv -Tf -- "$stage/next" "$root/current"
}

activate "releases/$revision"
expected=$(sha256sum -- "$release/app.js" | cut -d ' ' -f1)
if ! served=$(curl --fail --silent --show-error --max-time 15 \
  --resolve toanwood.com:443:127.0.0.1 https://toanwood.com/app.js | sha256sum | cut -d ' ' -f1) || [[ $served != "$expected" ]]; then
  activate "$previous"
  fail 'HTTPS verification failed. Restored the previous release.'
fi

echo "Deployed $revision to https://toanwood.com/"
