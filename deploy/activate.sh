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
previous_site=$(readlink -f -- "$root/current")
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
    ./|./downloads/|./starter-tones/|./starter-tones/files/|./runtime/) [[ $mode == d* ]] || fail 'Invalid archive directory.' ;;
    ./starter-tones/catalog.json) [[ $mode == -* ]] || fail 'Invalid starter tone catalog.' ;;
    ./starter-tones/files/*)
      [[ $mode == -* && $name =~ ^\./starter-tones/files/[0-9a-f]{64}\.(nam|wav)$ ]] || fail 'Invalid starter tone member.'
      ;;
    ./runtime/*)
      [[ $mode == -* && $name =~ ^\./runtime/[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || fail 'Invalid runtime member.'
      ;;
    *)
      [[ $mode == -* && $name =~ ^\./(downloads/)?[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || fail 'Invalid archive member.'
      ;;
  esac
  total=$((total + size))
  (( total <= 256 * 1024 * 1024 )) || fail 'Unpacked release is too large.'
done < "$stage/members"

mkdir -p -- "$stage/site/downloads" "$stage/site/starter-tones/files" "$stage/site/runtime"
tar --extract --no-same-owner --no-same-permissions --no-overwrite-dir --file "$archive" -C "$stage/site"
for file in index.html app.js style.css worklet.js browser_dsp.wasm install.sh downloads/index.html \
  runtime/caddy runtime/Caddyfile runtime/ca-bundle.crt starter-tones/catalog.json; do
  [[ -s "$stage/site/$file" ]] || fail "Release is missing $file."
done
runtime="$stage/site/runtime"
XDG_DATA_HOME="$stage/caddy-data" XDG_CONFIG_HOME="$stage/caddy-config" \
  "$runtime/caddy" validate --config "$runtime/Caddyfile" --adapter caddyfile

caddy_action=restart
if cmp -s -- "$previous_site/runtime/caddy" "$runtime/caddy" && \
    cmp -s -- "$previous_site/runtime/ca-bundle.crt" "$runtime/ca-bundle.crt"; then
  if cmp -s -- "$previous_site/runtime/Caddyfile" "$runtime/Caddyfile"; then
    caddy_action=none
  else
    caddy_action=reload
  fi
fi

tone_files="$root/../starter-tones/files"
shopt -s nullglob
tones=("$stage/site/starter-tones/files/"*)
[[ ${#tones[@]} -gt 0 ]] || fail 'Release is missing its starter tones.'
for tone in "${tones[@]}"; do
  checksum=$(sha256sum -- "$tone" | cut -d ' ' -f1)
  name=${tone##*/}
  [[ $checksum == "${name%.*}" ]] || fail 'A starter tone does not match its filename.'
  published="$tone_files/$name"
  if [[ -e $published ]]; then
    cmp -s -- "$tone" "$published" || fail 'An existing starter tone failed verification.'
    ln -f -- "$published" "$tone"
  else
    ln -- "$tone" "$published"
  fi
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
expected_catalog=$(sha256sum -- "$release/starter-tones/catalog.json" | cut -d ' ' -f1)
update_caddy() {
  [[ $1 == none ]] || sudo -n /usr/bin/systemctl "$1" caddy.service
}
if ! update_caddy "$caddy_action" \
  || ! served=$(curl --fail --silent --show-error --max-time 15 \
  --resolve toanwood.com:443:127.0.0.1 https://toanwood.com/app.js | sha256sum | cut -d ' ' -f1) \
  || [[ $served != "$expected" ]] \
  || ! served_catalog=$(curl --fail --silent --show-error --max-time 15 \
  --resolve toanwood.com:443:127.0.0.1 https://toanwood.com/starter-tones/catalog.json | sha256sum | cut -d ' ' -f1) \
  || [[ $served_catalog != "$expected_catalog" ]]; then
  activate "$previous"
  update_caddy "$caddy_action" || true
  fail 'Production verification failed. Restored the previous release.'
fi

echo "Deployed $revision to https://toanwood.com/"
