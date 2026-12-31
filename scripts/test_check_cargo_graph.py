"""Regression fixtures for false negatives in the source/closure checker."""

import copy
from pathlib import Path
import tempfile
import unittest

from check_cargo_graph import ICR_SOURCE, NORTE_REV, NORTE_SOURCE, RAEP_SOURCE, REGISTRY, REQUIRED_SDK, check, lint_inheritance


def graph():
    references = {
        "north-cli": None, "north-client": None, "north-runtime": None, "north-domain": None,
        "north-record-codec": None, "north-daemon": None,
        "north-selection": None, "north-extension-api": None,
        "north-extension-host": None, "north-inference-api": None,
        "north-operation-api": None, "north-conversations": None,
        "north-agents": None,
        "north-tools": None,
        **dict.fromkeys(sorted(REQUIRED_SDK), NORTE_SOURCE),
        "raep-client": RAEP_SOURCE, "raep-net": RAEP_SOURCE,
        "raep-http": RAEP_SOURCE, "raep-server": RAEP_SOURCE,
        "raep-types": RAEP_SOURCE,
        "north-store-memory": None, "north-store-sql": None,
        "icr": ICR_SOURCE,
        "codec-check": REGISTRY,
    }
    edges = {"north-cli": ["raep-client", "raep-net", "north-domain", "north-selection", "codec-check"],
             "north-client": ["raep-client", "north-domain", "north-selection"],
             "north-daemon": ["north-runtime", "north-domain", "norte", "icr", "raep-http", "raep-server", "north-selection", "north-extension-api", "north-extension-host", "north-inference-api"],
             "north-extension-host": ["north-extension-api"],
             "icr": ["norte-types"], "north-runtime": ["norte-core"],
             "north-domain": ["norte-core", "raep-types"]}
    nodes = [{"id": key, "deps": [
        {"pkg": dep, "name": f"alias-{dep}", "dep_kinds": [{"kind": None, "target": None}]}
        for dep in edges.get(key, [])
    ]} for key in references]
    linux = 'cfg(target_os = "linux")'
    daemon = next(node for node in nodes if node["id"] == "north-daemon")
    daemon["deps"].append({"name": "db", "pkg": "north-store-sql",
                           "dep_kinds": [{"kind": None, "target": linux}]})
    daemon["deps"].insert(0, {"name": "memory", "pkg": "north-store-memory",
                              "dep_kinds": [{"kind": None, "target": None}]})
    packages = [{"id": key, "source": source, "name": key, "version": "0.1.0"}
                for key, source in references.items()]
    next(p for p in packages if p["id"] == "north-store-sql")["manifest_path"] = "/sql/Cargo.toml"
    next(p for p in packages if p["id"] == "north-daemon").update({
        "dependencies": [{"name": "north-store-sql", "kind": None, "target": linux,
                          "optional": True, "features": ["sqlite-secure"], "rename": None,
                          "source": None, "path": "/sql", "uses_default_features": True}],
        "features": {"default": [], "stock-sqlite": ["dep:north-store-sql"]},
        "targets": [{"name": "northd", "kind": ["bin"]}],
    })
    return {
        "workspace_members": [key for key, source in references.items() if source is None],
        "packages": packages,
        "resolve": {"nodes": nodes},
    }


class CargoGraphTest(unittest.TestCase):
    def test_daemon_cannot_rely_on_feature_unification_or_target_drift(self):
        for change in ({"optional": False}, {"features": ["sqlite"]}, {"kind": "dev"},
                       {"features": ["sqlite-secure", "postgres"]}, {"target": None},
                       {"rename": "store"}, {"source": "registry"}, {"path": "/other"},
                       {"uses_default_features": False}):
            with self.subTest(change=change):
                data = graph()
                daemon = next(p for p in data["packages"] if p["id"] == "north-daemon")
                daemon["dependencies"][0].update(change)
                self.assertTrue(any("optional Linux sqlite-secure workspace adapter" in item for item in check(data)))
        data = graph()
        daemon = next(n for n in data["resolve"]["nodes"] if n["id"] == "north-daemon")
        daemon["deps"][-1]["dep_kinds"][0]["target"] = "cfg(unix)"
        self.assertTrue(any("only on Linux" in item for item in check(data)))

    def test_daemon_stock_feature_and_target_cannot_be_bypassed(self):
        for section, change, message in (
            ("features", {"default": ["stock-sqlite"]}, "only through"),
            ("features", {"stock-sqlite": ["north-store-sql"]}, "only through"),
            ("features", {"other": ["north-store-sql?/sqlite-secure"]}, "only through"),
            ("targets", [{"name": "northd", "kind": ["bin"], "required-features": ["stock-sqlite"]}], "ungated northd"),
            ("targets", [{"name": "build-script-build", "kind": ["custom-build"]}], "no build script"),
        ):
            with self.subTest(change=change):
                data = graph()
                daemon = next(p for p in data["packages"] if p["id"] == "north-daemon")
                if section == "features":
                    daemon[section].update(change)
                else:
                    daemon[section] = change if change[0]["name"] == "northd" else daemon[section] + change
                self.assertTrue(any(message in item for item in check(data)))

    def test_default_daemon_requires_memory_and_cannot_resolve_sql(self):
        data = graph()
        nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
        sql = nodes["north-daemon"]["deps"].pop()
        self.assertEqual([], check(data, stock_sqlite=False))
        nodes["north-daemon"]["deps"].append(sql)
        self.assertTrue(check(data, stock_sqlite=False))
        nodes["north-daemon"]["deps"].pop(0)
        self.assertIn("Daemon must link the canonical Memory adapter", check(data))
        data = graph()
        nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
        edge = {"name": "driver", "pkg": "driver", "dep_kinds": [{"kind": None, "target": None}]}
        data["packages"].append({"id": "driver", "name": "sqlx", "source": REGISTRY})
        data["resolve"]["nodes"].append({"id": "driver", "deps": []})
        edge["pkg"] = "driver"
        nodes["north-store-sql"]["deps"].append(edge)
        self.assertEqual([], check(data))
        nodes["icr"]["deps"].append(edge)
        self.assertIn("Daemon bypasses its storage adapter: sqlx", check(data))

    def test_legacy_driver_cannot_return_as_a_test_alias(self):
        data = graph()
        data["packages"].append({"id": "old", "name": "rusqlite", "source": REGISTRY})
        data["resolve"]["nodes"].append({"id": "old", "deps": []})
        daemon = next(n for n in data["resolve"]["nodes"] if n["id"] == "north-daemon")
        daemon["deps"].append({"name": "fixture", "pkg": "old",
                               "dep_kinds": [{"kind": "dev", "target": "cfg(unix)"}]})
        self.assertIn("Unexpected direct daemon storage dependency: rusqlite", check(data))

    def test_sdk_source_is_exact_and_never_mixed(self):
        self.assertEqual([], check(graph()))
        for source in (
                REGISTRY,
                NORTE_SOURCE.replace(NORTE_REV, "a" * 40),
                NORTE_SOURCE.split("#")[0] + "#" + "f" * 40,
                NORTE_SOURCE.replace("JeanVydes", "unreviewed-owner"),
                None,
        ):
            with self.subTest(source=source):
                data = graph()
                next(p for p in data["packages"] if p["name"] == "norte-types")["source"] = source
                self.assertTrue(any("canonical Norte Git revision" in problem for problem in check(data)))

    def test_sdk_cardinality_and_required_set(self):
        data = graph()
        sdk = next(p for p in data["packages"] if p["name"] == "norte-macros")
        data["packages"].append({**sdk, "id": "another-sdk-macros"})
        self.assertIn("Duplicate SDK package identities: norte-macros", check(data))
        data["packages"].pop()
        data["packages"].remove(sdk)
        self.assertIn("Missing required SDK packages: norte-macros", check(data))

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
        accepted["packages"].append({"id": "serde_json", "source": REGISTRY,
                                     "name": "serde_json", "version": "1.0.0"})
        accepted["resolve"]["nodes"].append({"id": "serde_json", "deps": []})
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
                if name not in altered["workspace_members"]:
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

    def test_client_core_cannot_link_host_storage_or_required_transport(self):
        for forbidden in (
            "north-daemon",
            "north-runtime",
            "north-cli",
            "north-store-memory",
            "norte-openai",
        ):
            with self.subTest(forbidden=forbidden):
                altered = graph()
                if not any(p["id"] == forbidden for p in altered["packages"]):
                    altered["packages"].append({"id": forbidden, "name": forbidden, "source": NORTE_SOURCE})
                    altered["resolve"]["nodes"].append({"id": forbidden, "deps": []})
                client = next(n for n in altered["resolve"]["nodes"] if n["id"] == "north-client")
                client["deps"].append({"pkg": forbidden, "name": f"alias_{forbidden}",
                                       "dep_kinds": [{"kind": None, "target": None}]})
                self.assertTrue(check(altered))
        altered = graph()
        client_pkg = next(p for p in altered["packages"] if p["id"] == "north-client")
        client_pkg["features"] = {"default": ["native"], "native": ["dep:raep-net"]}
        self.assertTrue(any("isolate native and browser transports" in item for item in check(altered)))
        altered = graph()
        client_pkg = next(p for p in altered["packages"] if p["id"] == "north-client")
        client_pkg["dependencies"] = [{"name": "raep-net", "optional": True, "target": None}]
        self.assertTrue(any("optional non-wasm dependency" in item for item in check(altered)))
        altered = graph()
        client_pkg = next(p for p in altered["packages"] if p["id"] == "north-client")
        client_pkg["dependencies"] = [{"name": "raep-web", "optional": False, "target": None}]
        self.assertTrue(any("optional wasm32-unknown-unknown dependency" in item for item in check(altered)))
        altered = graph()
        client_pkg = next(p for p in altered["packages"] if p["id"] == "north-client")
        client_pkg["dependencies"] = [{"name": "tokio", "optional": False}]
        self.assertTrue(any("must not declare tokio" in item for item in check(altered)))


if __name__ == "__main__":
    unittest.main()
