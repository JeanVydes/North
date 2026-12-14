"""Regression fixtures for false negatives in the source/closure checker."""

import copy
import unittest

from check_cargo_graph import check, ICR_REV, REGISTRY, RAEP_REV


def graph():
    references = {
        "north-cli": None, "north-runtime": None, "north-daemon": None,
        "norte": REGISTRY, "norte-types": REGISTRY,
        "raep-client": f"git+https://github.com/JeanVydes/RAEP#{RAEP_REV}",
        "icr": f"git+https://github.com/JeanVydes/ICR#{ICR_REV}",
        "codec-check": REGISTRY,
    }
    edges = {"north-cli": ["raep-client", "codec-check"],
             "north-daemon": ["north-runtime", "norte", "icr"],
             "icr": ["norte-types"]}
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

    def test_transitive_aliased_build_edge(self):
        invalid = graph()
        target = next(p for p in invalid["resolve"]["nodes"] if p["id"] == "codec-check")
        target["deps"].append({"pkg": "north-runtime", "name": "aliased_private_code",
                               "dep_kinds": [{"kind": "build", "target": "cfg(unix)"}]})
        self.assertTrue(any("closure reached north-runtime" in item for item in check(invalid)))


if __name__ == "__main__":
    unittest.main()
