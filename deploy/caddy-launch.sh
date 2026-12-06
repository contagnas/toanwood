#!/usr/bin/env bash
set -euo pipefail

runtime=/srv/toanwood/current/runtime
if [[ -x "$runtime/caddy" ]]; then
  export SSL_CERT_FILE="$runtime/ca-bundle.crt"
  exec "$runtime/caddy" "$@" --config "$runtime/Caddyfile" --adapter caddyfile
fi

exec /usr/bin/caddy "$@" --config /etc/caddy/Caddyfile --adapter caddyfile
