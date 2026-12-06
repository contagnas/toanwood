{ pkgs, site, ops }:

let
  caddy = pkgs.pkgsStatic.caddy;
  release = builtins.fromJSON (builtins.readFile (ops + "/starter-tones.json"));
  tones = pkgs.linkFarm "toanwood-starter-tones" (pkgs.lib.mapAttrsToList (name: sha256: {
    inherit name;
    path = pkgs.fetchurl { inherit name sha256; url = "${release.url}/${name}"; };
  }) release.files);
in
pkgs.runCommand "toanwood-production-bundle" {
  nativeBuildInputs = [ pkgs.binutils ];
} ''
  mkdir -p "$out" bundle/runtime
  cp -RL ${site}/. bundle/
  ${site}/runtime/starter-catalog ${tones} bundle/starter-tones
  rm -- bundle/runtime/starter-catalog

  install -m 0755 ${caddy}/bin/caddy bundle/runtime/caddy
  install -m 0644 ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt bundle/runtime/ca-bundle.crt
  install -m 0644 ${ops}/{Caddyfile,activate.sh,bootstrap.sh,caddy-launch.sh,caddy.service} bundle/runtime/
  program_headers=$(readelf -l bundle/runtime/caddy)
  if grep -q 'Requesting program interpreter' <<< "$program_headers"; then
    echo 'The production Caddy executable must run without a Nix store.' >&2
    exit 1
  fi
  XDG_DATA_HOME="$TMPDIR/caddy-data" XDG_CONFIG_HOME="$TMPDIR/caddy-config" \
    bundle/runtime/caddy validate --config bundle/runtime/Caddyfile --adapter caddyfile

  tar --sort=name --mtime='UTC 1970-01-01' --numeric-owner --owner=0 --group=0 -cf - -C bundle . |
    gzip -n > "$out/production.tar.gz"
''
