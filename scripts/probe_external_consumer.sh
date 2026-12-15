#!/bin/sh
# Run the existing typed consumer outside the North workspace.
set -eu
root=$(cd "${1:-.}" && pwd)
fixture=${2:-"$root/crates/north-store-memory/tests/supervision/capability.rs"}
out=$(mktemp -d)
trap 'rm -f "$out/src/main.rs" "$out/src/capability.rs" "$out/Cargo.toml" "$out/Cargo.lock"; rmdir "$out/src" "$out"' EXIT
mkdir "$out/src"
cp "$fixture" "$out/src/capability.rs"
cp "$root/Cargo.lock" "$out/Cargo.lock"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$root/target"}
cd "$out"
cat > Cargo.toml <<EOF
[workspace]
[package]
name = "north-detached-consumer"
version = "0.0.0"
publish = false
edition = "2024"
[dependencies]
north-runtime = { path = "$root/crates/north-runtime", features = ["behavior-probe"] }
EOF
cat > src/main.rs <<'EOF'
mod capability;
use capability::{Denied, Grants, compose};
use north_runtime::{ExecutionId, supervisor::behavior::Report};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let grants = Grants::granted();
    let factory = compose(&grants).ok_or("missing B")?;
    let consumer = factory.bind(ExecutionId::new("detached")?);
    assert_eq!(consumer.run(), Ok(Report { score: 42 }));
    grants.revoke();
    assert_eq!(consumer.run(), Err(Denied));
    assert_eq!(grants.calls(), 1);
    println!("admitted=1 score=42 revoked=denied");
    Ok(())
}
EOF
# The isolated package has its own root and therefore its own lockfile.
cargo tree --offline --depth 1
cargo run --locked --offline --quiet
cargo test --locked --offline --quiet
