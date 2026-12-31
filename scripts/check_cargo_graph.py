"""Check source and architectural boundaries in Cargo's actual resolved graph."""
import collections
import json
from pathlib import Path
import subprocess
import sys
import tomllib

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
NORTE_VERSION = "0.1.0"
NORTE_REV = "95bfe9b5372b59f4d1dd6dadec898fbe987f56bd"
NORTE_SOURCE = f"git+https://github.com/JeanVydes/Norte?rev={NORTE_REV}#{NORTE_REV}"
REQUIRED_SDK = {"norte", "norte-core", "norte-http", "norte-macros", "norte-openai", "norte-otel", "norte-types"}
RAEP_REV = "431789e63a08ce81c03c59f4d57a1fb0addc1c8f"
ICR_REV = "76ddc5d3b00b5104485d37567eaef8adf52c8ae5"
RAEP_SOURCE = f"git+https://github.com/JeanVydes/RAEP?rev={RAEP_REV}#{RAEP_REV}"
ICR_SOURCE = f"git+https://github.com/JeanVydes/ICR?rev={ICR_REV}#{ICR_REV}"
REQUIRED_MEMBERS = {
    "north-runtime", "north-domain", "north-record-codec", "north-cli", "north-client",
    "north-daemon", "north-store-memory", "north-store-sql", "north-selection",
    "north-extension-api", "north-extension-host", "north-inference-api",
    "north-operation-api", "north-conversations",
    "north-agents", "north-tools",
}
LINUX = 'cfg(target_os = "linux")'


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


def check(graph, stock_sqlite=True):
    errors = []
    packages = {pkg["id"]: pkg for pkg in graph["packages"]}
    members = {packages[key]["name"]: key for key in graph["workspace_members"]}
    if missing_members := sorted(REQUIRED_MEMBERS - members.keys()):
        errors.append(f"Missing required workspace members: {', '.join(missing_members)}")
    nodes = {node["id"]: node for node in graph["resolve"]["nodes"]}

    # The source checks below must not pass vacuously when a dependency is
    # removed, moved to tests or builds, or hidden behind a target selector.
    for member, required in {
        "north-cli": {"raep-client", "raep-net", "north-domain", "north-selection"},
        "north-client": {"raep-client", "north-domain", "north-selection"},
        "north-runtime": {"norte-core"},
        "north-domain": {"norte-core", "raep-types"},
        "north-daemon": {"icr", "norte", "raep-http", "raep-server", "north-domain", "north-selection", "north-extension-api", "north-extension-host", "north-inference-api"},
        "north-extension-host": {"north-extension-api"},
    }.items():
        node = nodes.get(members.get(member), {})
        linked = {
            packages[edge["pkg"]]["name"]
            for edge in node.get("deps", [])
            if any(kind["kind"] is None and kind["target"] is None for kind in edge["dep_kinds"])
        }
        if missing := sorted(required - linked):
            errors.append(f"{member}: missing normal production dependencies: {', '.join(missing)}")

    def closure(start, *, include_dev=True, stop_at=None, omit=None):
        visited = set()
        todo = [start] if start else []
        while todo:
            current = todo.pop()
            if current in visited or current == stop_at:
                continue
            visited.add(current)
            todo.extend(edge["pkg"] for edge in nodes[current]["deps"]
                        if any(kind["kind"] != "dev" or (include_dev and current == start)
                               for kind in edge["dep_kinds"]))
        return [packages[key]["name"] for key in visited if key != omit]

    # Inspect the declaration too: --all-features cannot prove the stock
    # default or rule out a second activation path.
    daemon = members.get("north-daemon")
    sql = members.get("north-store-sql")
    daemon_package = packages.get(daemon, {})
    sql_package = packages.get(sql, {})
    declared_sql = [d for d in daemon_package.get("dependencies", [])
                    if d["name"] == "north-store-sql"]
    sql_manifest = sql_package.get("manifest_path")
    if len(declared_sql) != 1 or not sql_manifest or any(
        d["kind"] is not None or d["target"] != LINUX or not d["optional"]
        or d["rename"] is not None or d["source"] is not None
        or d["path"] != str(Path(sql_manifest).parent)
        or not d["uses_default_features"] or set(d["features"]) != {"sqlite-secure"}
        for d in declared_sql
    ):
        errors.append("Daemon must declare only the optional Linux sqlite-secure workspace adapter")
    if daemon_package.get("features") != {
        "default": [], "stock-sqlite": ["dep:north-store-sql"]
    }:
        errors.append("Daemon must activate SQL only through its explicit stock-sqlite feature")
    stock_targets = [t for t in daemon_package.get("targets", [])
                     if {"bin", "custom-build"}.intersection(t["kind"])]
    if (len(stock_targets) != 1 or stock_targets[0]["kind"] != ["bin"]
            or stock_targets[0]["name"] != "northd"
            or stock_targets[0].get("required-features")):
        errors.append("Daemon must have only the ungated northd binary and no build script")
    linked_sql = [kind for edge in nodes.get(daemon, {}).get("deps", [])
                  if edge["pkg"] == sql for kind in edge["dep_kinds"]]
    if not sql or linked_sql != ([{"kind": None, "target": LINUX}] if stock_sqlite else []):
        errors.append("Daemon must link the workspace SQL adapter only on Linux")
    for edge in nodes.get(daemon, {}).get("deps", []):
        name = packages[edge["pkg"]]["name"]
        if storage_implementation(name) and edge["pkg"] not in {sql, members.get("north-store-memory")}:
            errors.append(f"Unexpected direct daemon storage dependency: {name}")
    memory = members.get("north-store-memory")
    linked_memory = [kind for edge in nodes.get(daemon, {}).get("deps", [])
                     if edge["pkg"] == memory for kind in edge["dep_kinds"]]
    if not memory or linked_memory != [{"kind": None, "target": None}]:
        errors.append("Daemon must link the canonical Memory adapter")
    # Follow Memory too; stop only at the approved optional SQL package.
    for name in sorted(set(closure(daemon, include_dev=False, stop_at=sql, omit=memory))):
        if storage_implementation(name):
            errors.append(f"Daemon bypasses its storage adapter: {name}")
    for name in sorted(set(closure(sql)) & {"north-cli", "north-daemon", "north-store-memory", "rusqlite"}):
        errors.append(f"Forbidden dependency reached SQL adapter: {name}")

    families = collections.Counter()
    for package in packages.values():
        name, source = package["name"], package["source"]
        if name == "norte" or name.startswith("norte-"):
            families[name] += 1
            if source != NORTE_SOURCE or package["version"] != NORTE_VERSION:
                errors.append(f"{name}: must resolve to canonical Norte Git revision {NORTE_REV} at version {NORTE_VERSION}")
        if name.startswith("raep-") and source != RAEP_SOURCE:
            errors.append(f"{name}: unexpected published/working RAEP source")
        if name == "icr" and source != ICR_SOURCE:
            errors.append("ICR source must match the verified registry contract")
    if missing := sorted(REQUIRED_SDK - families.keys()):
        errors.append(f"Missing required SDK packages: {', '.join(missing)}")
    if duplicates := sorted(name for name, count in families.items() if count != 1):
        errors.append(f"Duplicate SDK package identities: {', '.join(duplicates)}")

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
    for forbidden in {"north-runtime", "north-daemon", "north-extension-api", "north-extension-host", "raep-server", "raep-http", "icr", "rusqlite"}:
        if forbidden in cli:
            errors.append(f"Communication closure reached {forbidden}")
    for name in sorted(set(cli)):
        if storage_implementation(name):
            errors.append(f"Concrete storage reached CLI: {name}")
    # The CLI carries NorthDomain, which reuses the neutral Norte core types
    # (native messages, stream events, tool data). It must never link the
    # high-level SDK client, HTTP adapters, or provider implementations.
    cli_norte = {
        name for name in cli
        if name == "norte" or (name.startswith("norte-") and name not in {"norte-core", "norte-types", "norte-macros"})
    }
    if cli_norte:
        errors.append("CLI links non-neutral Norte SDK packages: " + ", ".join(sorted(cli_norte)))
    client = closure(members.get("north-client"))
    for forbidden in {
        "north-runtime", "north-daemon", "north-cli", "north-extension-api",
        "north-extension-host", "north-conversations", "north-agents", "north-tools",
        "raep-server", "raep-http", "icr", "rusqlite",
    }:
        if forbidden in client:
            errors.append(f"Client core closure reached {forbidden}")
    for name in sorted(set(client)):
        if storage_implementation(name):
            errors.append(f"Concrete storage reached client core: {name}")
    client_norte = {
        name for name in client
        if name == "norte" or (name.startswith("norte-") and name not in {"norte-core", "norte-types", "norte-macros"})
    }
    if client_norte:
        errors.append("Client core links non-neutral Norte SDK packages: " + ", ".join(sorted(client_norte)))
    client_pkg = packages.get(members.get("north-client"), {})
    if "features" in client_pkg and client_pkg["features"] != {
        "default": ["native", "browser"],
        "native": ["dep:raep-net"],
        "browser": ["dep:raep-web"],
    }:
        errors.append("Client core must isolate native and browser transports behind explicit features")
    for declared in client_pkg.get("dependencies", []):
        if declared["name"] == "tokio":
            errors.append("Client core must not declare tokio directly")
        if declared["name"] == "raep-net" and (
            not declared["optional"] or declared.get("target") != 'cfg(not(target_family = "wasm"))'
        ):
            errors.append("Client core must declare raep-net as optional non-wasm dependency")
        if declared["name"] == "raep-web" and (
            not declared["optional"]
            or declared.get("target") != 'cfg(all(target_arch = "wasm32", target_os = "unknown"))'
        ):
            errors.append("Client core must declare raep-web as optional wasm32-unknown-unknown dependency")
    api = closure(members.get("north-extension-api"))
    for forbidden in {"north-runtime", "north-daemon", "north-extension-host", "north-cli", "icr", "raep-types", "raep-client", "raep-server"}:
        if forbidden in api:
            errors.append(f"Extension API closure reached {forbidden}")
    host = closure(members.get("north-extension-host"))
    for forbidden in {"north-daemon", "north-runtime", "north-cli", "icr"}:
        if forbidden in host:
            errors.append(f"Extension host closure reached {forbidden}")
    daemon_closure = closure(daemon, include_dev=False)
    if any(name.startswith("north-conversations") for name in daemon_closure):
        errors.append("Stock daemon links a concrete NorthExtensions package")
    inference = closure(members.get("north-inference-api"))
    for forbidden in {"north-daemon", "north-extension-host", "icr"}:
        if forbidden in inference:
            errors.append(f"Inference API closure reached {forbidden}")
    for name in inference:
        if storage_implementation(name):
            errors.append(f"Inference API reached storage: {name}")
    api = closure(members.get("north-extension-api"))
    if "north-inference-api" in api:
        errors.append("Generic extension API must not know inference contracts")
    return errors


if __name__ == "__main__":
    cmd = ["cargo", "metadata", "--locked", "--format-version", "1", *sys.argv[1:]]
    resolved = json.loads(subprocess.check_output(cmd))
    problems = check(resolved, "--all-features" in sys.argv)
    members = set(resolved["workspace_members"])
    for package in resolved["packages"]:
        if package["id"] in members:
            problems.extend(lint_inheritance(package["manifest_path"]))
    if problems:
        sys.exit("\n".join(problems))
    print("PASS: one canonical Git Norte SDK, reviewed RAEP/ICR identities, isolated CLI/runtime")
