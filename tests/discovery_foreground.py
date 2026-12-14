"""Real RAEP discovery from the CLI with owner, invalid and narrow credentials."""

import argparse
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile

from local_service import KEY, TOKEN, foreground, host_env, locator_record


def discover(cli, root, origin, token, *, denied=False):
    result = subprocess.run(
        [cli, "discover", "--endpoint", origin, "--token-env", "TEST_DISCOVERY_TOKEN"],
        env=host_env() | {"TEST_DISCOVERY_TOKEN": token},
        cwd=root, capture_output=True, timeout=10,
    )
    for secret in (TOKEN, KEY, token):
        assert secret.encode() not in result.stdout + result.stderr
    if denied:
        assert result.returncode == 1 and result.stderr and not result.stdout
        return None
    assert result.returncode == 0 and not result.stderr, result.stderr
    assert result.stdout.endswith(b"\n") and result.stdout.count(b"\n") == 1
    assert all(32 <= byte < 127 for byte in result.stdout[:-1])
    report = json.loads(result.stdout)
    assert set(report) == {"negotiated", "discovery"}
    assert report["negotiated"] == {"standard": [], "extensions": []}
    catalog = report["discovery"]
    assert [agent["id"] for agent in catalog["agents"]] == ["north"]
    assert catalog["agents"][0]["resources"] == []
    return catalog["operations"]


def verify(cli):
    if not __debug__:
        raise RuntimeError("fixture verification requires assertions")
    if not sys.platform.startswith("linux"):
        return
    with tempfile.TemporaryDirectory(dir=Path.home()) as private, socket.socket() as sentinel:
        root = Path(private)
        sentinel.bind(("127.0.0.1", 0))
        sentinel.listen()
        config = root / "settings.json"
        config.write_text(json.dumps({
            "listen": "127.0.0.1:0", "database": str(root / "north.sqlite"),
            "principal": "ci-owner", "scope": "ci-discovery", "parallelism": 1,
            "recovery_bound": 16,
            "provider": {"provider": "fixture", "model": "demo",
                         "base_url": f"http://127.0.0.1:{sentinel.getsockname()[1]}/",
                         "route": "chat/completions", "credential_env": "NORTH_PROVIDER_KEY",
                         "selection": {"mode": "explicit"}},
        }))
        locator = root / "north.instance"
        args = [cli, "service", "run", "--config", config, "--instance", locator]
        with foreground(args, root, root / "northd.log") as origin:
            discover(cli, root, origin, "unauthorized-" * 4, denied=True)
            _, _, probe = locator_record(locator)
            assert discover(cli, root, origin, probe) == []
            contracts = discover(cli, root, origin, TOKEN)
            status, = [op for op in contracts if op["id"] == {
                "name": "north.execution.status", "version": "1",
            }]
            assert status["scope"] == {"standard": "observe"}
            assert status["resources"] == ["execution"]
            assert status["side_effect"] == "read_only" and status["mode"] == "immediate"
            assert status["input_schema"] and status["output_schema"]
        sentinel.setblocking(False)
        try:
            connection, _ = sentinel.accept()
        except BlockingIOError:
            pass
        else:
            connection.close()
            raise AssertionError("discovery unexpectedly contacted provider")
    print("PASS: foreground discovery, no owner leakage, narrow visibility and denied auth")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", type=Path, default=Path("target/debug"))
    verify(parser.parse_args().target.resolve() / "north")
