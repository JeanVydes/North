"""Check source and architectural boundaries in Cargo's actual resolved graph."""
import collections
import json
import subprocess
import sys

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
NORTE_REV = "0.1.0"
RAEP_REV = "b086a9bd4074fc854b6373781d1b818ea224f4bb"
ICR_REV = "5d4c7980015c3b5730c408bcea0feebfc9ebddf2"


def check(graph):
    errors = []
    packages = {pkg["id"]: pkg for pkg in graph["packages"]}
    members = {packages[key]["name"]: key for key in graph["workspace_members"]}
    expected = {"north-runtime", "north-cli", "north-daemon"}
    if set(members) != expected:
        errors.append("Workspace must contain exactly runtime, CLI and daemon")
    nodes = {node["id"]: node for node in graph["resolve"]["nodes"]}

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
        if name.startswith("raep-") and not (source or "").endswith(f"#{RAEP_REV}"):
            errors.append(f"{name}: unexpected published/working RAEP source")
        if name == "icr" and not (source or "").endswith(f"#{ICR_REV}"):
            errors.append("ICR source must match the verified registry contract")
    if not families["norte"] or any(count != 1 for count in families.values()):
        errors.append("Missing or duplicate SDK package identity")

    runtime = closure(members.get("north-runtime"))
    allowed_core = {"north-runtime", "thiserror", "thiserror-impl", "syn",
                    "proc-macro2", "quote", "unicode-ident"}
    if set(runtime) - allowed_core:
        errors.append(f"Concrete dependency reached runtime: {set(runtime) - allowed_core}")
    cli = closure(members.get("north-cli"))
    for forbidden in {"north-runtime", "north-daemon", "raep-server", "raep-http", "icr", "rusqlite"}:
        if forbidden in cli:
            errors.append(f"Communication closure reached {forbidden}")
    if any(name == "norte" or name.startswith("norte-") for name in cli):
        errors.append("CLI directly or transitively links SDK")
    return errors


if __name__ == "__main__":
    cmd = ["cargo", "metadata", "--locked", "--format-version", "1", *sys.argv[1:]]
    problems = check(json.loads(subprocess.check_output(cmd)))
    if problems:
        sys.exit("\n".join(problems))
    print("PASS: one registral Norte SDK, reviewed RAEP/ICR identities, isolated CLI/runtime")
