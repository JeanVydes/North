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
python3 scripts/test_check_cargo_graph.py
python3 scripts/check_cargo_graph.py
python3 scripts/check_cargo_graph.py --all-features
python3 - <<'CHECK_SOURCE'
from pathlib import Path
errors = []
for path in Path("crates").rglob("*.rs"):
    count = len(path.read_bytes().splitlines())
    if count > 300:
        errors.append(f"{path}: {count} physical lines (max 300)")
if errors:
    raise SystemExit("\n".join(errors))
CHECK_SOURCE
cargo +1.89.0 check --workspace --all-targets --locked
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --workspace --doc --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --locked --no-deps
cargo deny check
cargo machete
cargo build --workspace --locked
python3 tests/first_inference.py --status-peer --recovery-peer
python3 tests/first_inference.py --icr
python3 tests/local_service.py
python3 tests/discovery_foreground.py
python3 tests/saturation_foreground.py
