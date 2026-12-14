"""Regression fixtures for false negatives in the source/closure checker."""

import copy
from pathlib import Path
import tempfile
import unittest

from check_cargo_graph import ICR_SOURCE, RAEP_SOURCE, REGISTRY, check, lint_inheritance


def graph():
    references = {
        "north-cli": None, "north-runtime": None, "north-daemon": None,
        "norte": REGISTRY, "norte-types": REGISTRY, "norte-core": REGISTRY,
        "raep-client": RAEP_SOURCE, "raep-net": RAEP_SOURCE,
        "raep-http": RAEP_SOURCE, "raep-server": RAEP_SOURCE,
        "icr": ICR_SOURCE,
        "codec-check": REGISTRY,
    }
    edges = {"north-cli": ["raep-client", "raep-net", "codec-check"],
             "north-daemon": ["north-runtime", "norte", "icr", "raep-http", "raep-server"],
             "icr": ["norte-types"], "north-runtime": ["norte-core"]}
    nodes = [{"id": key, "deps": [
        {"pkg": dep, "name": f"alias-{dep}", "dep_kinds": [{"kind": None, "target": None}]}
        for dep in edges.get(key, [])
    ]} for key in references]
    return {
        "workspace_members": ["north-cli", "north-runtime", "north-daemon"],
        "packages": [{"id": key, "source": source, "name": key, "version": "0.1.0"}
                     for key, source in references.items()],
        "resolve": {"nodes": nodes},
    }


class CargoGraphTest(unittest.TestCase):
    def test_source_not_just_package_name(self):
        clean = graph()
        self.assertEqual([], check(clean))
        invalid = copy.deepcopy(clean)
        next(p for p in invalid["packages"] if p["id"] == "norte-types")["source"] = "git+Norte"
        self.assertTrue(any("crates.io" in item for item in check(invalid)))

    def test_expected_git_object_does_not_authorize_another_repository(self):
        for name in ("raep-client", "icr"):
            with self.subTest(package=name):
                altered = graph()
                package = next(p for p in altered["packages"] if p["id"] == name)
                package["source"] = package["source"].replace("JeanVydes", "unreviewed-owner")
                self.assertEqual(1, len(check(altered)))

    def test_dependency_present_in_lock_but_not_used_in_production(self):
        for kinds in ([], [{"kind": "dev", "target": None}], [{"kind": "build", "target": None}],
                      [{"kind": None, "target": "cfg(unix)"}]):
            with self.subTest(kinds=kinds):
                altered = graph()
                daemon = next(n for n in altered["resolve"]["nodes"] if n["id"] == "north-daemon")
                edge = next(d for d in daemon["deps"] if d["pkg"] == "icr")
                edge["dep_kinds"] = kinds
                self.assertTrue(any("missing normal production dependencies: icr" in problem
                                    for problem in check(altered)))

    def test_workspace_lint_inheritance_cannot_be_omitted_or_switched_off(self):
        with tempfile.TemporaryDirectory() as temporary:
            manifest = Path(temporary) / "Cargo.toml"
            for contents in ("[package]\n", "[lints]\nworkspace = false\n",
                             '[lints.rust]\nunsafe_code = "allow"\n'):
                manifest.write_text(contents, encoding="utf-8")
                self.assertEqual(1, len(lint_inheritance(manifest)))
            manifest.write_text("[lints]\nworkspace = true\n", encoding="utf-8")
            self.assertEqual([], lint_inheritance(manifest))

    def test_sdk_contracts_are_not_permission_for_provider_wires(self):
        accepted = graph()
        for name in ("serde_json", "norte-openai"):
            accepted["packages"].append({"id": name, "source": REGISTRY,
                                         "name": name, "version": "0.1.0"})
            accepted["resolve"]["nodes"].append({"id": name, "deps": []})
        sdk = next(node for node in accepted["resolve"]["nodes"] if node["id"] == "norte-core")
        edge = {"pkg": "serde_json", "name": "opaque",
                "dep_kinds": [{"kind": None, "target": None}]}
        sdk["deps"].append(edge)
        self.assertEqual([], check(accepted))
        runtime = next(node for node in accepted["resolve"]["nodes"] if node["id"] == "north-runtime")
        runtime["deps"].append(edge)
        self.assertIn("Unexpected direct runtime dependency: serde_json", check(accepted))
        runtime["deps"].pop()
        sdk["deps"].append({**edge, "pkg": "norte-openai"})
        self.assertIn("Concrete dependency reached runtime: norte-openai", check(accepted))

    def test_transitive_aliased_build_edge(self):
        invalid = graph()
        target = next(p for p in invalid["resolve"]["nodes"] if p["id"] == "codec-check")
        target["deps"].append({"pkg": "north-runtime", "name": "aliased_private_code",
                               "dep_kinds": [{"kind": "build", "target": "cfg(unix)"}]})
        self.assertTrue(any("closure reached north-runtime" in item for item in check(invalid)))

    def test_storage_implementations_cannot_reach_runtime_or_cli_indirectly(self):
        for name in ("north-store-memory", "sea-orm", "sqlx-postgres", "libsqlite3-sys"):
            with self.subTest(package=name):
                altered = graph()
                altered["packages"].append({"id": name, "source": REGISTRY,
                                            "name": name, "version": "0.1.0"})
                altered["resolve"]["nodes"].append({"id": name, "deps": []})
                edge = {"pkg": name, "name": "db_alias",
                        "dep_kinds": [{"kind": "build", "target": "cfg(unix)"}]}
                for root in ("norte-core", "codec-check"):
                    next(n for n in altered["resolve"]["nodes"] if n["id"] == root)["deps"].append(edge)
                errors = check(altered)
                self.assertIn(f"Concrete dependency reached runtime: {name}", errors)
                self.assertIn(f"Concrete storage reached CLI: {name}", errors)


if __name__ == "__main__":
    unittest.main()
