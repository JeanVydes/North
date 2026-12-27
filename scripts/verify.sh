#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 scripts/check_architecture_docs.py
if [ -n "${NORTH_CHECK_HEAD:-}" ]; then
    python3 scripts/check_attribution.py range "$NORTH_CHECK_HEAD" "${NORTH_CHECK_BASE:-}"
fi
case "${1:-all}" in
  architecture) exit 0 ;;
  memory)
    python3 scripts/test_check_cargo_graph.py
    python3 scripts/check_cargo_graph.py
    python3 scripts/check_cargo_graph.py --no-default-features
    cargo +1.94.0 build --locked -p north-daemon -p north-cli
    python3 tests/first_inference.py --memory-no-sql
    exit 0 ;;
  all) ;;
  *) echo "Usage: scripts/verify.sh [all|architecture|memory]" >&2; exit 2 ;;
esac
test -f Cargo.toml || { echo "Architecture only: Rust verification not yet available" >&2; exit 2; }
python3 scripts/test_check_cargo_graph.py
python3 scripts/check_cargo_graph.py
python3 scripts/check_cargo_graph.py --no-default-features
python3 scripts/check_cargo_graph.py --all-features
python3 - <<'CHECK_SOURCE'
from pathlib import Path
import re

errors = []
for path in (*Path("crates").rglob("*.rs"), *Path("tests").rglob("*.rs")):
    count = len(path.read_bytes().splitlines())
    if count > 300:
        errors.append(f"{path}: {count} physical lines (max 300)")
domain = Path("crates/north-runtime/src")
for path in (domain / "identity.rs", domain / "lifecycle.rs", domain / "store/mod.rs", domain / "store/types.rs"):
    if re.search(r"\b(?:tokio(?:_util)?|rusqlite|serde(?:_json)?|raep_[a-z_]+)\b", path.read_text()):
        errors.append(f"{path}: concrete orchestration or adapter dependency in pure domain")
if errors:
    raise SystemExit("\n".join(errors))
CHECK_SOURCE
cargo +1.94.0 check --workspace --all-targets --all-features --locked
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --workspace --doc --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --locked --no-deps
cargo deny --all-features --locked check
cargo machete
cargo build --workspace --locked
if [ "$(uname -s)" = Linux ]; then
    python3 tests/first_inference.py --memory-no-sql
    cargo build --workspace --features north-daemon/stock-sqlite --locked
    python3 tests/first_inference.py --memory
    python3 tests/first_inference.py --binding-selection
    python3 tests/first_inference.py
    python3 tests/first_inference.py --live-reconnect
    python3 tests/first_inference.py --ready-shutdown
    python3 tests/first_inference.py --usage-recovery
    python3 tests/first_inference.py --fault-then-ok
fi
