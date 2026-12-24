#!/bin/bash
# build.sh [OUT_DIR] - builds killi for the Mac and for both Linux CPUs, and puts the
# finished files in OUT_DIR (default: the project root).
#
#   scripts/build.sh                 # the three files into the root
#   scripts/build.sh /tmp/out        # the same files somewhere else
#
# With one-build.sh (ONE_BUILD) both builds take one ticket in its line; without it they
# just run. Everything is built under tmp/target. The Linux targets need the rustup
# toolchain first in PATH (Homebrew's rust has no Linux targets), cargo-zigbuild and zig.
# The home folder's name is kept out of the files (RUSTFLAGS).
# The last step copies the files to OUT_DIR and moves the previous versions to tmp/left/;
# when a build fails, OUT_DIR stays as it was.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root}
one_build=${ONE_BUILD:-$HOME/Documents/agent-tools/scripts/one-build.sh}
rustup_bin=${RUSTUP_HOME:-$HOME/.rustup}/toolchains/stable-aarch64-apple-darwin/bin
limit=${BUILD_SECONDS:-2400}

mkdir -p "$out"

cd "$root"
cargo_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ -n "$cargo_version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
version=${cargo_version//+/.}
printf 'Building killi %s\n' "$version"

export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home"
builds='cargo build --release --offline && PATH="$0:$PATH" CARGO_TARGET_DIR=tmp/target/linux \
    cargo zigbuild --release --offline \
    --target x86_64-unknown-linux-gnu.2.35 --target aarch64-unknown-linux-gnu.2.35'
if [ -x "$one_build" ]; then
    "$one_build" -t "$limit" bash -c "$builds" "$rustup_bin"
else
    bash -c "$builds" "$rustup_bin"
fi

mac=tmp/target/release/killi
linux_x64=tmp/target/linux/x86_64-unknown-linux-gnu/release/killi
linux_arm=tmp/target/linux/aarch64-unknown-linux-gnu/release/killi
for bin in "$mac" "$linux_x64" "$linux_arm"; do
    [ -x "$bin" ] || { echo "missing built binary: $bin" >&2; exit 1; }
done

# The files must be what their names say.
case "$(file -b "$mac")" in
    *Mach-O*arm64*) ;;
    *) echo "not a Mac arm64 binary: $(file -b "$mac")" >&2; exit 1 ;;
esac
case "$(file -b "$linux_x64")" in
    *ELF*64-bit*x86-64*) ;;
    *) echo "not a Linux x86_64 binary: $(file -b "$linux_x64")" >&2; exit 1 ;;
esac
case "$(file -b "$linux_arm")" in
    *ELF*64-bit*ARM\ aarch64*) ;;
    *) echo "not a Linux arm64 binary: $(file -b "$linux_arm")" >&2; exit 1 ;;
esac
actual=$("$mac" --version)
[ "$actual" = "killi $version" ] || { echo "version mismatch: $actual" >&2; exit 1; }

# Put the new files in place and move the previous versions to tmp/left/.
left=$root/tmp/left
mkdir -p "$left"
move_left() {
    local src=$1 base dest n=1
    base=$(basename "$src")
    dest=$left/$base
    while [ -e "$dest" ]; do
        dest=$left/$base.$n
        n=$((n + 1))
    done
    mv "$src" "$dest"
}
put() {
    local bin=$1 name=$2
    [ -e "$out/$name" ] && move_left "$out/$name"
    install -m 755 "$bin" "$out/$name"
}
put "$mac" "killi-$version-macos-arm64"
put "$linux_x64" "killi-$version-linux-x86_64"
put "$linux_arm" "killi-$version-linux-arm64"

# Old versions of the same three files in OUT_DIR go to tmp/left/.
for old in "$out"/killi-*-macos-arm64 "$out"/killi-*-linux-x86_64 "$out"/killi-*-linux-arm64; do
    [ -e "$old" ] || continue
    case "$(basename "$old")" in
        "killi-$version-macos-arm64"|"killi-$version-linux-x86_64"|"killi-$version-linux-arm64") continue ;;
    esac
    move_left "$old"
done

printf 'Done:\n'
for name in "killi-$version-macos-arm64" "killi-$version-linux-x86_64" "killi-$version-linux-arm64"; do
    printf '  %s  %s bytes  sha256 %s\n' "$out/$name" "$(wc -c < "$out/$name" | tr -d ' ')" \
        "$(shasum -a 256 "$out/$name" | cut -d' ' -f1)"
done
