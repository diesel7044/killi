#!/bin/sh
# Installs a finished killi file from this repository's root: /opt/homebrew/libexec on a
# Mac, ~/.local/bin elsewhere.
#   scripts/install.sh                       # the file for this machine's system
#   scripts/install.sh killi-0.15.3.1-linux-x86_64
# On a Mac: killi-<version>-macos-arm64. On a Linux server: killi-<version>-linux-x86_64
# or killi-<version>-linux-arm64.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
case "$(uname -s)" in
  Darwin) dest="${KILLI_INSTALL_DIR:-/opt/homebrew/libexec}"; bindir=/opt/homebrew/bin ;;
  *) dest="${KILLI_INSTALL_DIR:-$HOME/.local/bin}"; bindir=$dest ;;
esac

if [ $# -gt 0 ]; then
  src=$1
else
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) pattern=killi-*-macos-arm64 ;;
    Linux-x86_64) pattern=killi-*-linux-x86_64 ;;
    Linux-aarch64|Linux-arm64) pattern=killi-*-linux-arm64 ;;
    *) echo "killi runs on macOS (arm64) and Linux (x64, arm64) only" >&2; exit 1 ;;
  esac
  # The newest finished file in the root, if several versions lie there.
  src=$(ls -1 "$root"/$pattern 2>/dev/null | sort -V | tail -1)
  [ -n "$src" ] || { echo "no $pattern in $root" >&2; exit 1; }
fi
[ -f "$src" ] || { echo "$src not found" >&2; exit 1; }

mkdir -p "$dest"
# Stage beside the target so the last step is a same-directory atomic rename.
tmp=$(mktemp "$dest/.killi.tmp.XXXXXX")
trap 'rm -f "$tmp"' EXIT
cp "$src" "$tmp"
chmod 755 "$tmp"
mv "$tmp" "$dest/killi"
trap - EXIT
echo "Installed $("$dest/killi" --version) to $dest/killi"

# Skill and MCP installers (npx skills, add-mcp) detect killi by this folder.
mkdir -p "$HOME/.killi"

case ":$PATH:" in
  *":$bindir:"*) ;;
  *) case "${SHELL:-}" in
    *zsh*) rc='~/.zshrc' ;;
    *) rc='~/.bashrc' ;;
  esac
  echo "Add it to your PATH: echo 'export PATH=\"$bindir:\$PATH\"' >> $rc" ;;
esac
[ -f "$HOME/.killi/config.toml" ] || echo "Next: run \`killi init\` to write ~/.killi/config.toml and add your API keys, or \`killi import\` to copy another agent's"
