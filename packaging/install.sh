#!/usr/bin/env bash
set -euo pipefail

install_toanwood() {
    local arch checksum portable_checksum directory received suffix=-system-audio
    if [[ $(uname -s) != Linux ]]; then
        printf '%s\n' 'This installer is for Linux. Visit https://toanwood.com/downloads/.' >&2
        return 1
    fi
    case "$(uname -m)" in
        x86_64) arch=x86_64; checksum='@SHA256_SYSTEM_X86_64@'; portable_checksum='@SHA256_X86_64@' ;;
        aarch64|arm64) arch=aarch64; checksum='@SHA256_SYSTEM_AARCH64@'; portable_checksum='@SHA256_AARCH64@' ;;
        *) printf '%s\n' 'ToanWood Local supports x86-64 and ARM64 on Linux.' >&2; return 1 ;;
    esac
    if [[ ${1:-} == --portable && $# == 1 ]]; then
        suffix=''
        checksum=$portable_checksum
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
    curl -fsSL --proto '=https' --retry 2 \
        "https://toanwood.com/downloads/toanwood-local-linux-$arch$suffix" -o "$toanwood_temp"
    received=$(sha256sum < "$toanwood_temp")
    if [[ ${received%% *} != "$checksum" ]]; then
        printf '%s\n' 'The download did not match this installer. Run the install command again.' >&2
        return 1
    fi
    chmod 755 -- "$toanwood_temp"
    if [[ -n $suffix ]] && { grep -qE '^ID="?nixos"?$' /etc/os-release 2>/dev/null ||
            ! "$toanwood_temp" backends >/dev/null 2>&1; }; then
        if ! command -v nix >/dev/null; then
            printf '%s\n' 'The system build needs glibc and libasound.so.2. For the static PulseAudio build, pass --portable to the installer.' >&2
            return 1
        fi
        nix --extra-experimental-features 'nix-command flakes' build --refresh \
            github:contagnas/toanwood#linux-audio-runtime --out-link "$directory/.nix-runtime"
        "$directory/.nix-runtime/bin/toanwood-patch-audio-runtime" "$toanwood_temp"
        "$toanwood_temp" backends >/dev/null
    fi
    mv -fT -- "$toanwood_temp" "$directory/toanwood"
    "$directory/toanwood" register-launch
    printf '%s\n' 'ToanWood Local is installed. Choose Connect local audio at https://toanwood.com/.'
}

install_toanwood "$@"
