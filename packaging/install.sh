#!/usr/bin/env bash
set -euo pipefail

download_binary() {
    local name=$1 checksum=$2 destination=$3 received
    curl -fsSL --proto '=https' --retry 2 \
        "https://toanwood.com/downloads/toanwood-local-linux-$name" -o "$destination"
    received=$(sha256sum < "$destination")
    if [[ ${received%% *} != "$checksum" ]]; then
        printf '%s\n' 'The download did not match this installer. Run the install command again.' >&2
        return 1
    fi
    chmod 755 -- "$destination"
}

run_from_desktop() {
    # The browser may launch with none of the terminal's library overrides.
    env -u LD_LIBRARY_PATH -u LD_PRELOAD -u LD_AUDIT -u NIX_LD -u NIX_LD_LIBRARY_PATH "$@"
}

can_link_system_build() {
    local linker=$1 minimum_glibc=$2 libraries=$3 getconf version resolved library
    local -a required
    [[ -x $linker ]] || return 1
    getconf=$(type -P getconf) || return 1
    version=$(run_from_desktop "$linker" "$getconf" GNU_LIBC_VERSION 2>/dev/null) || return 1
    [[ $version =~ ^glibc[[:blank:]]+([0-9]+\.[0-9]+)(\.([0-9]+))?$ ]] || return 1
    version="${BASH_REMATCH[1]}.${BASH_REMATCH[3]:-0}"
    printf '%s\n' "$minimum_glibc" "$version" | LC_ALL=C sort -V -C || return 1

    # Ask the system loader to resolve the release's libraries using a program
    # already on the machine. --list stops before running it or its libraries.
    resolved=$(run_from_desktop env LC_ALL=C LD_PRELOAD="$libraries" "$linker" --list "$getconf" 2>/dev/null) || return 1
    read -r -a required <<< "$libraries"
    for library in "${required[@]}"; do
        grep -Fq -- "$library => /" <<< "$resolved" || return 1
    done
}

if (( $# != 0 )); then
    printf '%s\n' 'Usage: bash install.sh' >&2
    exit 1
fi
if [[ $(uname -s) != Linux ]]; then
    printf '%s\n' 'This installer is for Linux. Visit https://toanwood.com/downloads/.' >&2
    exit 1
fi
if (( EUID == 0 )); then
    printf '%s\n' 'Run the installer from your desktop account without sudo.' >&2
    exit 1
fi
if ! command -v xdg-mime >/dev/null; then
    printf '%s\n' 'Install your distro’s xdg-utils package to enable browser launch.' >&2
    exit 1
fi

case "$(uname -m)" in
    x86_64)
        arch=x86_64
        @X86_64_SYSTEM@
        @X86_64_STATIC@
        ;;
    aarch64|arm64)
        arch=aarch64
        @AARCH64_SYSTEM@
        @AARCH64_STATIC@
        ;;
    *)
        printf '%s\n' 'ToanWood Local supports x86-64 and ARM64 on Linux.' >&2
        exit 1
        ;;
esac
if can_link_system_build "$linker" "$minimum_glibc" "$libraries"; then
    variant=system
    checksum=$system_checksum
else
    variant=static
    checksum=$static_checksum
fi

directory="${XDG_DATA_HOME:-$HOME/.local/share}/toanwood/bin"
mkdir -p -- "$directory"
download=$(mktemp "$directory/.download.XXXXXXXX")
trap 'rm -f -- "$download"' EXIT
download_binary "$arch-$variant" "$checksum" "$download"
mv -fT -- "$download" "$directory/toanwood"
run_from_desktop "$directory/toanwood" register-launch
printf 'Installed ToanWood Local (%s build). Choose Connect local audio at https://toanwood.com/.\n' "$variant"
