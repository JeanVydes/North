"""Run the foreground service and probe through the installed command shape."""

import argparse
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import threading

from first_inference import KEY, TOKEN, ProviderPeer, await_ready


def host_env():
    return {name: value for name, value in os.environ.items() if not name.startswith("NORTH_")}


def locator_record(path):
    lines = path.read_text(encoding="ascii").splitlines()
    assert len(lines) == 4 and lines[0] == "north.instance v1"
    address = lines[1].removeprefix("address=")
    boot = lines[2].removeprefix("boot=")
    token = lines[3].removeprefix("token=")
    assert len(boot) == 32 and len(token) == 64
    assert token != TOKEN and token != KEY and boot != token
    assert path.stat().st_mode & 0o777 == 0o600
    return address, boot, token


@contextmanager
def foreground(args, root, log_path):
    with log_path.open("w") as log:
        child = subprocess.Popen(
            args, cwd=root,
            env=host_env() | {"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY},
            stdout=subprocess.DEVNULL, stderr=log,
        )
        try:
            yield await_ready(child, log_path)
        finally:
            if child.poll() is None:
                child.send_signal(signal.SIGTERM)
                try:
                    child.wait(timeout=9)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
                    raise
    assert child.returncode == 0, log_path.read_text()


def status(binary, locator, root):
    return subprocess.run(
        [binary, "service", "status", "--instance", locator],
        cwd=root, env=host_env(), capture_output=True, timeout=8,
    )


def check_ready(binary, locator, root):
    report = status(binary, locator, root)
    assert report.returncode == 0 and report.stdout == b"ready\n", report.stderr
    assert not report.stderr


def check_wrong_boot(binary, locator, boot, root):
    original = locator.read_bytes()
    alternate = "0" * 32 if boot != "0" * 32 else "1" * 32
    try:
        locator.write_bytes(original.replace(f"boot={boot}".encode(), f"boot={alternate}".encode()))
        denied = status(binary, locator, root)
        assert denied.returncode != 0 and not denied.stdout
        assert b"wrong local service application or boot" in denied.stderr, denied.stderr
    finally:
        locator.write_bytes(original)


def check_stale_no_dial(binary, locator, root):
    original = locator.read_bytes()
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sentinel:
        sentinel.bind(("127.0.0.1", 0))
        sentinel.listen(1)
        sentinel.setblocking(False)
        try:
            address = sentinel.getsockname()[1]
            prior = original.decode("ascii").splitlines()[1]
            locator.write_bytes(original.replace(prior.encode(), f"address=127.0.0.1:{address}".encode()))
            stale = status(binary, locator, root)
            assert stale.returncode != 0 and not stale.stdout and b"inactive" in stale.stderr
            try:
                accepted, _ = sentinel.accept()
            except BlockingIOError:
                return
            accepted.close()
            raise AssertionError("status dialed an unlocked stale locator")
        finally:
            locator.write_bytes(original)


def check_stalled_probe(binary, locator, root, stopped_token):
    import fcntl

    original = locator.read_bytes()
    prior = original.decode("ascii").splitlines()[1]
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sentinel:
        sentinel.bind(("127.0.0.1", 0))
        sentinel.listen(1)
        sentinel.settimeout(2)
        address = sentinel.getsockname()[1]
        with locator.open("rb") as lease:
            fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            try:
                locator.write_bytes(original.replace(prior.encode(), f"address=127.0.0.1:{address}".encode()))
                stalled = status(binary, locator, root)
                assert stalled.returncode == 124 and not stalled.stdout, stalled.stderr
                connection, _ = sentinel.accept()
                with connection:
                    connection.settimeout(2)
                    request = b""
                    while b"\r\n\r\n" not in request and len(request) < 4096:
                        chunk = connection.recv(1024)
                        if not chunk:
                            break
                        request += chunk
                assert f"Bearer {stopped_token}".encode() in request
                assert TOKEN.encode() not in request and KEY.encode() not in request
            finally:
                locator.write_bytes(original)
                fcntl.flock(lease, fcntl.LOCK_UN)


def check_prompt(binary, origin, key, root):
    return subprocess.run(
        [binary, "prompt", "--endpoint", origin, "--token-env", "NORTH_EXERCISE_BEARER",
         "local service witness"],
        cwd=root, env=host_env() | {"NORTH_EXERCISE_BEARER": key},
        capture_output=True, timeout=15,
    )


def local_witness(binary, peer, root):
    private = root / "trusted-instance"
    private.mkdir(mode=0o700)
    locator = private / "north.instance"
    config = root / "settings.json"
    config.write_text(json.dumps({
        "listen": "127.0.0.1:0", "database": str(root / "north.sqlite"),
        "principal": "ci-owner", "scope": "ci-local-service", "parallelism": 2,
        "recovery_bound": 16,
        "provider": {"provider": "fixture", "model": "demo",
                     "base_url": f"http://127.0.0.1:{peer.server_port}/",
                     "route": "chat/completions",
                     "credential_env": "NORTH_PROVIDER_KEY", "selection": {"mode": "explicit"}},
    }))
    args = [binary, "service", "run", "--config", config, "--instance", locator]
    assert status(binary, locator, root).returncode != 0
    with foreground(args, root, root / "first.log") as origin:
        address, first_boot, first_token = locator_record(locator)
        assert origin == "http://" + address
        check_ready(binary, locator, root)
        check_wrong_boot(binary, locator, first_boot, root)
        duplicate = subprocess.run(
            args, cwd=root,
            env=host_env() | {"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY},
            capture_output=True, timeout=8,
        )
        assert duplicate.returncode != 0 and b"holds" in duplicate.stderr, duplicate.stderr
        assert locator_record(locator) == (address, first_boot, first_token)
        denied = check_prompt(binary, origin, first_token, root)
        assert denied.returncode != 0 and not denied.stdout and b"Forbidden" in denied.stderr
        assert ProviderPeer.calls.empty(), "local status or probe attempted a provider call"
        good = check_prompt(binary, origin, TOKEN, root)
        assert good.returncode == 0 and good.stdout.decode() == "café 🧭", good.stderr
        path, bearer, body = ProviderPeer.calls.get_nowait()
        assert path == "/chat/completions" and bearer == f"Bearer {KEY}"
        assert body["messages"][-1]["content"] == "local service witness"
        assert ProviderPeer.calls.empty()
    check_stale_no_dial(binary, locator, root)
    check_stalled_probe(binary, locator, root, first_token)
    bad_start = subprocess.run(
        [binary, "service", "run", "--config", root / "missing.json", "--instance", locator],
        cwd=root, env=host_env() | {"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY},
        capture_output=True, timeout=8,
    )
    assert bad_start.returncode != 0 and not locator.read_bytes()
    with foreground(args, root, root / "second.log") as origin:
        check_ready(binary, locator, root)
        _, second_boot, second_token = locator_record(locator)
        assert first_boot != second_boot and first_token != second_token
        rejected = check_prompt(binary, origin, first_token, root)
        assert rejected.returncode != 0 and not rejected.stdout
    for log in (root / "first.log", root / "second.log"):
        assert all(value not in log.read_text() for value in (first_token, second_token, TOKEN, KEY))
    alias = root / "symlink"
    alias.symlink_to(private)
    invalid = status(binary, alias / "north.instance", root)
    assert invalid.returncode != 0 and b"invalid local service locator" in invalid.stderr
    locator.chmod(0o644)
    rejected = status(binary, locator, root)
    assert rejected.returncode != 0 and b"invalid local service locator" in rejected.stderr
    assert not rejected.stdout
    unrecognized = root / "other-private"
    unrecognized.mkdir(mode=0o700)
    other = unrecognized / "north.instance"
    other.write_bytes(b"not a North locator")
    other.chmod(0o600)
    refused = subprocess.run(
        [binary, "service", "run", "--config", config, "--instance", other],
        cwd=root, env=host_env() | {"NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY},
        capture_output=True, timeout=8,
    )
    assert refused.returncode != 0 and b"invalid instance metadata" in refused.stderr
    assert other.read_bytes() == b"not a North locator"
    assert ProviderPeer.calls.empty(), "local status or restart repeated inference"
    print("PASS: real Linux foreground status, narrow credential, duplicate refusal, fresh restart")


def verify(binary):
    if not __debug__:
        raise RuntimeError("fixture verification requires assertions")
    if not sys.platform.startswith("linux"):
        return
    peer = ThreadingHTTPServer(("127.0.0.1", 0), ProviderPeer)
    thread = threading.Thread(target=peer.serve_forever, daemon=True)
    ProviderPeer.release.set()
    thread.start()
    try:
        # Use an owner-controlled home, not a group/world-writable /tmp ancestor.
        with tempfile.TemporaryDirectory(prefix=".north-service-test-", dir=Path.home()) as place:
            local_witness(binary, peer, Path(place))
    finally:
        peer.shutdown()
        peer.server_close()
        thread.join(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", type=Path, default=Path("target/debug"))
    args = parser.parse_args()
    verify(args.target.resolve() / "north")
