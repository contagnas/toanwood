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
caddy=/usr/bin/caddy
if [[ -x "$scripts/caddy" ]]; then caddy="$scripts/caddy"; fi
"$caddy" validate --config "$scripts/Caddyfile" --adapter caddyfile

previous=$(readlink -f -- "$site/current")
test -s "$previous/app.js"
if ! id "$ci_user" >/dev/null 2>&1; then
  useradd --system --user-group --home-dir "$ci_home" --shell /bin/bash "$ci_user"
fi
install -d -m 0755 -o root -g root "$ci_home" "$ci_home/.ssh" "$site/starter-tones"
install -d -m 0755 -o "$ci_user" -g "$ci_user" "$site/ci" "$site/ci/releases" "$site/starter-tones/files"
find "$site/starter-tones/files" -maxdepth 1 -type f ! -user "$ci_user" -exec chown -- "$ci_user:$ci_user" {} +
install -m 0755 -o root -g root "$scripts/activate.sh" /usr/local/bin/toanwood-deploy
install -m 0755 -o root -g root "$scripts/caddy-launch.sh" /usr/local/bin/toanwood-caddy
install -m 0644 -o root -g root "$scripts/caddy.service" /etc/systemd/system/caddy.service
install -m 0644 -o root -g root "$scripts/toanwood-catalog.service" /etc/systemd/system/toanwood-catalog.service
printf 'restrict,command="/usr/local/bin/toanwood-deploy" %s %s\n' "$key_type" "$key_data" > "$ci_home/.ssh/authorized_keys"
chmod 0644 "$ci_home/.ssh/authorized_keys"

stage=$(mktemp -d "$site/.setup.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
cat > "$stage/sudoers" <<EOF
$ci_user ALL=(root) NOPASSWD: /usr/bin/systemctl restart toanwood-catalog.service, /usr/bin/systemctl restart caddy.service, /usr/bin/systemctl reload caddy.service
EOF
visudo -cf "$stage/sudoers"
install -m 0440 -o root -g root "$stage/sudoers" /etc/sudoers.d/toanwood-catalog
systemctl daemon-reload
systemctl enable --force caddy.service toanwood-catalog.service
if [[ ! -L "$site/ci/current" ]]; then
  ln -s -- "$previous" "$site/ci/current"
fi
if [[ $(readlink -- "$site/current") != ci/current ]]; then
  ln -s ci/current "$stage/current"
  mv -Tf -- "$stage/current" "$site/current"
fi
if [[ ! -d "$site/current/starter-tones" ]]; then
  echo 'Deploy a release with starter tones before enabling the Caddy catalog route.'
  exit 0
fi
systemctl start toanwood-catalog.service
curl --fail --silent --show-error --max-time 3 --retry 10 --retry-connrefused --retry-delay 1 \
  http://127.0.0.1:44101/starter-tones/catalog.json > /dev/null

if ! cmp -s -- "$scripts/Caddyfile" /etc/caddy/Caddyfile; then
  cp -- /etc/caddy/Caddyfile "$stage/Caddyfile.previous"
  install -m 0644 "$scripts/Caddyfile" /etc/caddy/Caddyfile
  if ! systemctl reload caddy; then
    install -m 0644 "$stage/Caddyfile.previous" /etc/caddy/Caddyfile
    exit 1
  fi
fi
