#!/bin/sh
# Verify a source-only, unpublished install. Never use the working tree.
set -eu
cd "$(dirname "$0")/.."
test "$#" -le 1 || { echo 'Usage: scripts/check_install.sh [revision]' >&2; exit 2; }
revision=$(git rev-parse --verify --end-of-options "${1:-HEAD}^{commit}")
scratch=$(mktemp -d -t north-install.XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/source" "$scratch/install" "$scratch/target"
git archive --format=tar "$revision" | tar -x -f - -C "$scratch/source"
cd "$scratch/source"
test -f Cargo.lock

# Reuse the installed toolchain and local dependency cache. env -i removes
# tokens (not the contents of HOME/CARGO_HOME); Cargo must stay offline.
run() {
    env -i PATH="$PATH" HOME="$HOME"         CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"         RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"         CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$scratch/target"         CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=2         "$@"
}

run cargo install --debug --locked --offline --path crates/north-cli --root "$scratch/install"
run cargo install --debug --locked --offline --path crates/north-daemon --root "$scratch/install"
test -x "$scratch/install/bin/north" && test -x "$scratch/install/bin/northd"
test "$(find "$scratch/install/bin" -mindepth 1 -maxdepth 1 -type f | wc -l)" -eq 2
run python3 tests/first_inference.py --target "$scratch/install/bin"
run python3 tests/first_inference.py --icr --target "$scratch/install/bin"
run python3 tests/local_service.py --target "$scratch/install/bin"
printf 'PASS: installed only north and northd from source revision %s\n' "$revision"
