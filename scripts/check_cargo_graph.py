"""Check source and architectural boundaries in Cargo's actual resolved graph."""
import collections
import json
from pathlib import Path
import subprocess
import sys
import tomllib

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
NORTE_REV = "0.1.0"
RAEP_REV = "b086a9bd4074fc854b6373781d1b818ea224f4bb"
ICR_REV = "5d4c7980015c3b5730c408bcea0feebfc9ebddf2"
RAEP_SOURCE = f"git+https://github.com/JeanVydes/RAEP?rev={RAEP_REV}#{RAEP_REV}"
ICR_SOURCE = f"git+https://github.com/JeanVydes/ICR?rev={ICR_REV}#{ICR_REV}"
REQUIRED_MEMBERS = {"north-runtime", "north-cli", "north-daemon"}


def storage_implementation(name):
    """Match resolved implementation packages, regardless of dependency aliases."""
    return (
        name in {"rusqlite", "libsqlite3-sys"}
        or name.startswith(("north-store-", "sea-orm", "sqlx"))
    )


def lint_inheritance(manifest):
    """Cargo doesn't include the lint inheritance flag in its resolved graph."""
    with Path(manifest).open("rb") as stream:
        policy = tomllib.load(stream).get("lints")
    if policy == {"workspace": True}:
        return []
    return [f"{manifest}: expected [lints] with workspace = true"]


def check(graph):
    errors = []
    packages = {pkg["id"]: pkg for pkg in graph["packages"]}
    members = {packages[key]["name"]: key for key in graph["workspace_members"]}
    if missing_members := sorted(REQUIRED_MEMBERS - members.keys()):
        errors.append(f"Missing required workspace members: {', '.join(missing_members)}")
    nodes = {node["id"]: node for node in graph["resolve"]["nodes"]}

    # The source checks below must not pass vacuously when a dependency is
    # removed, moved to tests or builds, or hidden behind a target selector.
    for member, required in {
        "north-cli": {"raep-client", "raep-net"},
        "north-runtime": {"norte-core"},
        "north-daemon": {"icr", "norte", "raep-http", "raep-server"},
    }.items():
        node = nodes.get(members.get(member), {})
        linked = {
            packages[edge["pkg"]]["name"]
            for edge in node.get("deps", [])
            if any(kind["kind"] is None and kind["target"] is None for kind in edge["dep_kinds"])
        }
        if missing := sorted(required - linked):
            errors.append(f"{member}: missing normal production dependencies: {', '.join(missing)}")

    def closure(start):
        visited = set()
        todo = [start] if start else []
        while todo:
            current = todo.pop()
            if current in visited:
                continue
            visited.add(current)
            todo.extend(edge["pkg"] for edge in nodes[current]["deps"]
                        if any(kind["kind"] != "dev" or current == start
                               for kind in edge["dep_kinds"]))
        return [packages[key]["name"] for key in visited]

    families = collections.Counter()
    for package in packages.values():
        name, source = package["name"], package["source"]
        if name == "norte" or name.startswith("norte-"):
            families[name] += 1
            if source != REGISTRY or package["version"] != NORTE_REV:
                errors.append(f"{name}: must resolve once to crates.io {NORTE_REV}")
        if name.startswith("raep-") and source != RAEP_SOURCE:
            errors.append(f"{name}: unexpected published/working RAEP source")
        if name == "icr" and source != ICR_SOURCE:
            errors.append("ICR source must match the verified registry contract")
    if not families["norte"] or any(count != 1 for count in families.values()):
        errors.append("Missing or duplicate SDK package identity")

    runtime_id = members.get("north-runtime")
    runtime = closure(runtime_id)
    # The SDK may carry its own opaque data and Serde implementation; North's
    # runtime must not declare a direct codec, database or transport dependency.
    allowed_direct = {"norte-core", "thiserror", "tokio", "tokio-util", "futures-util"}
    for edge in nodes.get(runtime_id, {}).get("deps", []):
        name = packages[edge["pkg"]]["name"]
        if name in allowed_direct:
            continue
        if name == "async-trait" and all(kind["kind"] == "dev" for kind in edge["dep_kinds"]):
            continue
        errors.append(f"Unexpected direct runtime dependency: {name}")
    contracts = {"norte-core", "norte-types", "norte-macros"}
    concrete = {
        "north-cli", "north-daemon", "icr", "rusqlite", "sqlx", "axum",
        "reqwest", "hyper", "tokio-tungstenite",
    }
    for name in runtime:
        if (name in concrete or storage_implementation(name) or name.startswith("raep-") or name == "norte"
                or (name.startswith("norte-") and name not in contracts)):
            errors.append(f"Concrete dependency reached runtime: {name}")
    runtime_pkg = packages.get(runtime_id, {})
    for declared in runtime_pkg.get("dependencies", []):
        if declared["name"] == "norte-core" and (
                declared["uses_default_features"] or declared["features"]):
            errors.append("Runtime must use norte-core without optional/default features")
    if memory_id := members.get("north-store-memory"):
        for name in sorted(set(closure(memory_id))):
            if name != "north-store-memory" and (
                storage_implementation(name) or name in {"north-daemon", "north-cli"}
            ):
                errors.append(f"Concrete dependency reached Memory: {name}")
    cli = closure(members.get("north-cli"))
    for forbidden in {"north-runtime", "north-daemon", "raep-server", "raep-http", "icr", "rusqlite"}:
        if forbidden in cli:
            errors.append(f"Communication closure reached {forbidden}")
    for name in sorted(set(cli)):
        if storage_implementation(name):
            errors.append(f"Concrete storage reached CLI: {name}")
    if any(name == "norte" or name.startswith("norte-") for name in cli):
        errors.append("CLI directly or transitively links SDK")
    return errors


if __name__ == "__main__":
    cmd = ["cargo", "metadata", "--locked", "--format-version", "1", *sys.argv[1:]]
    resolved = json.loads(subprocess.check_output(cmd))
    problems = check(resolved)
    members = set(resolved["workspace_members"])
    for package in resolved["packages"]:
        if package["id"] in members:
            problems.extend(lint_inheritance(package["manifest_path"]))
    if problems:
        sys.exit("\n".join(problems))
    print("PASS: one registral Norte SDK, reviewed RAEP/ICR identities, isolated CLI/runtime")
