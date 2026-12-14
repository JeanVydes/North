#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 scripts/check_architecture_docs.py
if [ -n "${NORTH_CHECK_HEAD:-}" ]; then
    python3 scripts/check_attribution.py range "$NORTH_CHECK_HEAD" "${NORTH_CHECK_BASE:-}"
fi
case "${1:-all}" in
  architecture) exit 0 ;;
  all) ;;
  *) echo "Usage: scripts/verify.sh [all|architecture]" >&2; exit 2 ;;
esac
test -f Cargo.toml || { echo "Architecture only: Rust verification not yet available" >&2; exit 2; }
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --workspace --doc --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --locked --no-deps
cargo deny check
cargo machete
