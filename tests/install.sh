#!/bin/bash
set -euo pipefail
binary=$1
sandbox=$(mktemp -d "${TMPDIR:?}/ac-test.XXXXXXXX")
trap 'rm -rf "$sandbox"' EXIT
export HOME="$sandbox/home" PATH="$sandbox/bin:$PATH" FIXTURE="$sandbox"
mkdir -p "$HOME/.codex" "$sandbox/bin"
echo 'Keep me' > "$HOME/.codex/AGENTS.md"
cp "$binary" "$sandbox/agent-cargo-$(uname -m)-apple-darwin"
(cd "$sandbox"; shasum -a 256 agent-cargo-* > SHA256SUMS)
cat > "$sandbox/bin/curl" <<'SH'
#!/bin/bash
set -eu
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) output=$2; shift;;
        https://github.com/Alonoril/ai-agent-cargo/releases/latest/download/*) file=${1##*/};;
    esac
    shift
done
cp "$FIXTURE/$file" "$output"
SH
chmod +x "$sandbox/bin/curl"
bash scripts/install.sh
ac="$HOME/.local/bin/agent-cargo"
"$ac" --version
test -x "$HOME/.local/share/agent-cargo/bin/cargo"
grep -q 'Keep me' "$HOME/.codex/AGENTS.md"
grep -q 'agent-cargo:start' "$HOME/.codex/AGENTS.md"
cfg="$HOME/.local/share/agent-cargo/config.toml"
echo '# local settings' >> "$cfg"
"$ac" setup
test "$(grep -c agent-cargo:start "$HOME/.codex/AGENTS.md")" = 1
test "$(find "$HOME/.codex" -name '*.bak' | wc -l | tr -d ' ')" = 1
"$ac" update
grep -q 'local settings' "$cfg"
echo 'corrupt' > "$sandbox/SHA256SUMS"
if "$ac" update; then exit 1; fi
"$ac" --version
"$ac" uninstall
test ! -e "$ac"
test ! -L "$HOME/.local/share/agent-cargo/bin/cargo"
grep -q 'local settings' "$cfg"
test "$(cat "$HOME/.codex/AGENTS.md")" = "Keep me"
mkdir -p "$HOME/.gemini"
echo '<!-- agent-cargo:start -->' > "$HOME/.gemini/GEMINI.md"
(cd "$sandbox"; shasum -a 256 agent-cargo-* > SHA256SUMS)
if bash scripts/install.sh; then exit 1; fi
test ! -e "$ac"
test ! -L "$HOME/.local/share/agent-cargo/bin/cargo"
test "$(cat "$HOME/.codex/AGENTS.md")" = "Keep me"
rm "$HOME/.gemini/GEMINI.md"
ln "$HOME/.codex/AGENTS.md" "$HOME/.gemini/GEMINI.md"
if bash scripts/install.sh; then exit 1; fi
test "$(cat "$HOME/.codex/AGENTS.md")" = "Keep me"
