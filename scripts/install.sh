#!/bin/bash
set -euo pipefail
install_agent_cargo() (
    umask 077
    export LC_ALL=C
    [[ $(uname -s) == Darwin ]] || { echo "macOS required" >&2; exit 1; }
    arch=$(uname -m)
    if [[ $(/usr/sbin/sysctl -n hw.optional.arm64 2>/dev/null || true) == 1 ]]; then arch=arm64; fi
    case "$arch" in arm64|x86_64) ;; *) echo "Unsupported architecture" >&2; exit 1;; esac
    export TMPDIR="$HOME/agents-tmp"
    mkdir -p "$TMPDIR" "$HOME/.local/bin"
    work=$(mktemp -d "$TMPDIR/ac-install.XXXXXXXX")
    trap 'rm -rf "$work"' EXIT
    cd "$work"
    base=https://github.com/Alonoril/ai-agent-cargo/releases/latest/download
    name="agent-cargo-$arch-apple-darwin"
    for item in SHA256SUMS "$name"; do
        curl -q -fsSL --proto '=https' --proto-redir '=https' --retry 2 --connect-timeout 10 --max-time 120 -o "$item" "$base/$item"
    done
    expected=$(awk -v file="$name" '$2 == file {print $1}' SHA256SUMS)
    [[ "$expected" =~ ^[0-9a-f]{64}$ ]] && [[ $(shasum -a 256 "$name" | cut -d' ' -f1) == "$expected" ]] || {
        echo "SHA256 verification failed. Previous installation preserved." >&2
        exit 1
    }
    chmod 755 "$name"
    "./$name" --version
    dest="$HOME/.local/bin/agent-cargo"
    [[ ! -d "$dest" ]] || exit 1
    if [[ -e "$dest" || -L "$dest" ]]; then cp -pP "$dest" "$work/previous"; fi
    mv -f "$name" "$dest"
    if ! "$dest" setup; then
        if [[ -e "$work/previous" || -L "$work/previous" ]]; then
            mv -f "$work/previous" "$dest"
        else
            rm -f "$dest"
        fi
        exit 1
    fi
    "$dest" doctor || echo 'See diagnostics above. The runner is installed.' >&2
)
install_agent_cargo
