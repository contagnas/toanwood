#!/usr/bin/env bash
set -euo pipefail
umask 022

[[ $EUID == 0 && $# == 1 ]] || { echo 'Run as root with the CI public key file.' >&2; exit 1; }
scripts=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
site=/srv/toanwood
ci_user=toanwood-deploy
ci_home=/var/lib/$ci_user
read -r key_type key_data _ < "$1"
[[ $key_type == ssh-ed25519 && $key_data =~ ^[A-Za-z0-9+/=]+$ ]]
ssh-keygen -lf "$1" >/dev/null
caddy validate --config "$scripts/Caddyfile" --adapter caddyfile

previous=$(readlink -f -- "$site/current")
test -s "$previous/app.js"
if ! id "$ci_user" >/dev/null 2>&1; then
  useradd --system --user-group --home-dir "$ci_home" --shell /bin/bash "$ci_user"
fi
install -d -m 0755 -o root -g root "$ci_home" "$ci_home/.ssh" "$site/starter-tones"
install -d -m 0755 -o "$ci_user" -g "$ci_user" "$site/ci" "$site/ci/releases"
install -m 0755 -o root -g root "$scripts/activate.sh" /usr/local/bin/toanwood-deploy
printf 'restrict,command="/usr/local/bin/toanwood-deploy" %s %s\n' "$key_type" "$key_data" > "$ci_home/.ssh/authorized_keys"
chmod 0644 "$ci_home/.ssh/authorized_keys"

stage=$(mktemp -d "$site/.setup.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
if [[ ! -L "$site/ci/current" ]]; then
  ln -s -- "$previous" "$site/ci/current"
fi
if [[ $(readlink -- "$site/current") != ci/current ]]; then
  ln -s ci/current "$stage/current"
  mv -Tf -- "$stage/current" "$site/current"
fi
if [[ ! -e "$site/starter-tones/catalog.json" ]]; then
  printf '%s\n' '{"tones":[]}' > "$site/starter-tones/catalog.json"
fi

if ! cmp -s -- "$scripts/Caddyfile" /etc/caddy/Caddyfile; then
  cp -- /etc/caddy/Caddyfile "$stage/Caddyfile.previous"
  install -m 0644 "$scripts/Caddyfile" /etc/caddy/Caddyfile
  if ! systemctl reload caddy; then
    install -m 0644 "$stage/Caddyfile.previous" /etc/caddy/Caddyfile
    exit 1
  fi
fi
