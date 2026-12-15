"""Run after cargo build --locked -p north-daemon; uses only a local SSE fixture."""

import argparse
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

from first_inference import (
    KEY, ROOT, TOKEN, ProviderPeer, daemon, provider_selection, provision_fresh, usage_row,
)


def await_state(database, expected):
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        try:
            row = usage_row(database)
            if row is not None and row[3] == expected:
                return
        except sqlite3.OperationalError as error:
            if getattr(error, "sqlite_errorcode", None) not in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
                raise
        time.sleep(0.01)
    raise AssertionError(f"database did not reach {expected}")


def require_test(command, name, env, timeout=30):
    result = subprocess.run(
        [*command, "--", "--ignored", "--exact", name], cwd=ROOT, env=env,
        timeout=timeout, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    assert f"test {name} ... ok" in result.stdout, f"{name} did not execute"
    assert "1 passed; 0 failed; 0 ignored" in result.stdout, f"{name} was skipped or filtered"


def verify(target, completed):
    provider, model, selection = provider_selection(False)
    command = ["cargo", "test", "--locked", "-p", "north-cli", "--test", "live_reconnect"]
    subprocess.run([*command, "--no-run"], cwd=ROOT, check=True, timeout=300)
    class Peer(ProviderPeer):
        calls = type(ProviderPeer.calls)()
        release = threading.Event()

        def do_POST(self):
            try:
                super().do_POST()
            except (BrokenPipeError, ConnectionResetError):
                # Expected after killing northd during the held response.
                if completed is not False:
                    raise

    with (tempfile.TemporaryDirectory(prefix="north-durable-", dir=Path.home()) as work,
          ThreadingHTTPServer(("127.0.0.1", 0), Peer) as peer):
        thread = threading.Thread(target=peer.serve_forever, daemon=True)
        thread.start()
        try:
            root = Path(work)
            db = root / "north.sqlite"
            provision_fresh(target, root, db)
            settings = root / "north.json"
            settings.write_text(json.dumps({
                "listen": "127.0.0.1:0", "database": str(db), "principal": "ci-owner",
                "scope": "local-ci", "parallelism": 2, "recovery_bound": 16,
                "durable_recovery": True,
                "provider": {"provider": provider, "model": model,
                             "base_url": f"http://127.0.0.1:{peer.server_port}/",
                             "route": "chat/completions",
                             "credential_env": "NORTH_PROVIDER_KEY", "selection": selection}
            }))
            checkpoint = root / "checkpoint"
            env = os.environ | {
                "NORTH_DAEMON_TOKEN": TOKEN, "NORTH_PROVIDER_KEY": KEY,
                "NORTH_WITNESS_CHECKPOINT": str(checkpoint),
                "NORTH_WITNESS_DATABASE": str(db),
                "NORTH_WITNESS_RELEASE": str(root / "replayed"),
                "NORTH_WITNESS_TERMINAL": "completed" if completed else "indeterminate",
            }
            if completed is None:
                require_test(
                    ["cargo", "test", "--locked", "-p", "north-daemon", "--test", "durable_fixture"],
                    "reserve_without_host_receipt", env, timeout=300,
                )
                assert checkpoint.exists() and usage_row(db) is None
                with daemon(target, root, settings, env, "no-receipt.log") as (process, origin):
                    require_test(
                        command, "restart::durable::missing_receipt",
                        env | {"NORTH_WITNESS_ORIGIN": origin},
                    )
                    assert usage_row(db) is None
                    process.terminate()
                    assert process.wait(timeout=10) == 0
                assert Peer.calls.empty(), "missing receipt dispatched a provider request"
                print("PASS: prepared RAEP reservation without a host receipt stays indeterminate")
                return
            with daemon(target, root, settings, env, "before.log") as (process, origin):
                with subprocess.Popen(
                    [*command, "--", "--ignored", "--exact", "restart::durable::checkpoint"],
                    cwd=ROOT, env=env | {"NORTH_WITNESS_ORIGIN": origin},
                ) as witness:
                    try:
                        until = time.monotonic() + 7
                        while time.monotonic() < until and witness.poll() is None:
                            if checkpoint.exists() and checkpoint.stat().st_size:
                                break
                            time.sleep(0.01)
                        # json.loads also ensures the checkpoint write completed.
                        expected = json.loads(checkpoint.read_bytes())
                        assert expected
                        path, _, request = Peer.calls.get(timeout=2)
                        assert path == "/chat/completions" and request["model"] == model
                        if completed:
                            Peer.release.set()
                            until = time.monotonic() + 3
                            terminal = checkpoint.with_suffix(".terminal")
                            while time.monotonic() < until and not terminal.exists():
                                time.sleep(0.01)
                            assert terminal.exists(), "terminal event did not reach the first client"
                        await_state(db, "completed" if completed else "active")
                        assert witness.wait(timeout=3) == 0
                        process.kill()
                        assert process.wait(timeout=10) == -signal.SIGKILL
                    finally:
                        if witness.poll() is None:
                            witness.kill()
                Peer.release.set()
            # After SIGKILL RAEP's previous owner cannot surrender the lease.
            # Wait beyond the official server's five-second lease, not a
            # process- or host-specific override.
            time.sleep(5.1)
            with daemon(target, root, settings, env, "after.log") as (process, origin):
                require_test(
                    command, "restart::durable::recover", env | {"NORTH_WITNESS_ORIGIN": origin}
                )
                assert (root / "replayed").exists()
                await_state(db, env["NORTH_WITNESS_TERMINAL"])
                process.terminate()
                assert process.wait(timeout=10) == 0
            state = usage_row(db)
            changed = json.loads(settings.read_text())
            changed["durable_recovery"] = False
            settings.write_text(json.dumps(changed))
            denied = subprocess.run(
                [target / "northd", "--config", settings],
                cwd=root, env=env, capture_output=True, timeout=10,
            )
            assert denied.returncode != 0
            assert b"database does not permit the configured durable recovery mode" in denied.stderr
            assert b"northd: ready" not in denied.stderr
            assert usage_row(db) == state
            assert Peer.calls.empty(), "recovery dispatched another provider request"
        finally:
            Peer.release.set()
            peer.shutdown()
            thread.join(timeout=5)
    print("PASS: SIGKILL recovery retains the RAEP stream and exact event without new inference")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", type=Path, default=Path("target/debug"))
    target = parser.parse_args().target.resolve()
    for completed in (None, False, True):
        verify(target, completed)
