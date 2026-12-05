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

install_toanwood() {
    local arch system_checksum portable_checksum directory variant=system
    if [[ $(uname -s) != Linux ]]; then
        printf '%s\n' 'This installer is for Linux. Visit https://toanwood.com/downloads/.' >&2
        return 1
    fi
    case "$(uname -m)" in
        x86_64) arch=x86_64; system_checksum='@SHA256_SYSTEM_X86_64@'; portable_checksum='@SHA256_X86_64@' ;;
        aarch64|arm64) arch=aarch64; system_checksum='@SHA256_SYSTEM_AARCH64@'; portable_checksum='@SHA256_AARCH64@' ;;
        *) printf '%s\n' 'ToanWood Local supports x86-64 and ARM64 on Linux.' >&2; return 1 ;;
    esac
    if [[ ${1:-} == --portable && $# == 1 ]]; then
        variant=portable
    elif (( $# > 0 )); then
        printf '%s\n' 'Usage: bash install.sh [--portable]' >&2
        return 1
    fi
    if (( EUID == 0 )); then
        printf '%s\n' 'Run the installer from your desktop account without sudo.' >&2
        return 1
    fi
    if ! command -v xdg-mime >/dev/null; then
        printf '%s\n' 'Install your distro’s xdg-utils package to enable browser launch.' >&2
        return 1
    fi
    directory="${XDG_DATA_HOME:-$HOME/.local/share}/toanwood/bin"
    mkdir -p -- "$directory"
    toanwood_temp=$(mktemp "$directory/.download.XXXXXXXX")
    trap 'rm -f -- "$toanwood_temp"' EXIT
    if [[ $variant == system ]]; then
        download_binary "$arch-system-audio" "$system_checksum" "$toanwood_temp"
        if ! run_from_desktop "$toanwood_temp" backends >/dev/null 2>&1; then
            printf '%s\n' 'The system audio build cannot start with the available libraries. Trying the static build.'
            variant=portable
        fi
    fi
    if [[ $variant == portable ]]; then
        download_binary "$arch" "$portable_checksum" "$toanwood_temp"
        if ! run_from_desktop "$toanwood_temp" backends >/dev/null; then
            printf '%s\n' 'The static ToanWood binary could not start. Check that your install directory allows executables.' >&2
            return 1
        fi
    fi

    mv -fT -- "$toanwood_temp" "$directory/toanwood"
    run_from_desktop "$directory/toanwood" register-launch
    printf 'Installed ToanWood Local (%s build). Choose Connect local audio at https://toanwood.com/.\n' "$variant"
}

install_toanwood "$@"
