#!/usr/bin/env python3
"""Measure raw and gzip-compressed sizes of `north_domain_wasm.wasm` with budgets."""
import gzip
import hashlib
import shutil
import subprocess
import sys
from pathlib import Path

# Regression ceilings for un-wasm-opt-ed release build (measured ~3.27 MB raw / ~761 KB gzip9).
RAW_BUDGET_BYTES = 3_600_000
GZIP_BUDGET_BYTES = 850_000


def main() -> int:
    root = Path(__file__).resolve().parents[1]
    wasm = root / "target/wasm32-unknown-unknown/release/north_domain_wasm.wasm"
    if not wasm.is_file():
        print(f"ERROR: missing {wasm}", file=sys.stderr)
        return 1
    raw = wasm.read_bytes()
    gz = gzip.compress(raw, compresslevel=9)
    digest = hashlib.sha256(raw).hexdigest()
    print(f"WASM_ARTIFACT path={wasm} raw_bytes={len(raw)} gzip9_bytes={len(gz)} sha256={digest}")
    if shutil.which("wasm-opt"):
        opt = wasm.with_suffix(".opt.wasm")
        subprocess.run(["wasm-opt", "-Oz", str(wasm), "-o", str(opt)], check=True)
        opt_raw = opt.read_bytes()
        opt_gz = gzip.compress(opt_raw, compresslevel=9)
        print(f"WASM_OPT raw_bytes={len(opt_raw)} gzip9_bytes={len(opt_gz)} sha256={hashlib.sha256(opt_raw).hexdigest()}")
        opt.unlink(missing_ok=True)
    else:
        print("WASM_OPT skipped (wasm-opt not installed)")
    if len(raw) > RAW_BUDGET_BYTES:
        print(f"ERROR: raw WASM exceeds budget ({len(raw)} > {RAW_BUDGET_BYTES})", file=sys.stderr)
        return 1
    if len(gz) > GZIP_BUDGET_BYTES:
        print(f"ERROR: gzip9 WASM exceeds budget ({len(gz)} > {GZIP_BUDGET_BYTES})", file=sys.stderr)
        return 1
    print(f"PASS: WASM sizes within budget (raw<={RAW_BUDGET_BYTES}, gzip9<={GZIP_BUDGET_BYTES})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
