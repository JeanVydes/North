"""Witness the production daemon and CLI using an isolated deterministic SSE peer."""

import argparse
from contextlib import closing, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import select
import signal
import sqlite3
import subprocess
import tempfile
import threading
import time


TOKEN = "north-ci-test-client-credential-only-" * 2
KEY = "north-ci-provider-fixture-only-" * 2
PROVIDER_ERROR = "north-ci-upstream-error-canary"
ROOT = Path(__file__).resolve().parent.parent
ICR_DATASET_DIGEST = "3b1d173f69c7b0300c45cecfe8cf10d5b5234d126eb8853f0fcf4ac5c1b054f9"


RICH_USAGE = {
    "prompt_tokens": 27,
    "completion_tokens": 11,
    "total_tokens": 38,
    "prompt_tokens_details": {"cached_tokens": 19, "cache_write_tokens": 2, "audio_tokens": 3},
    "completion_tokens_details": {"reasoning_tokens": 7, "audio_tokens": 1, "text_tokens": 3},
    "provider_reported": {"batch": True},
}
EXPECTED_USAGE = {
    "input_tokens": 27, "output_tokens": 11, "reasoning_tokens": 7, "cache_read_tokens": 19,
    "cache_write_tokens": 2, "audio_input_tokens": 3, "audio_output_tokens": 1,
    "extension": {"completion_text_tokens": 3},
    "vendor": {"total_tokens": 38, "provider_reported": {"batch": True}},
}


class ProviderPeer(BaseHTTPRequestHandler):
    calls: queue.Queue = queue.Queue()
    release = threading.Event()
    responses_release = threading.Event()
    hold_after_usage = False

    def log_message(self, *_):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if not (0 < length <= 65_536):
            self.send_error(400)
            return
        assert TOKEN not in self.path, "ingress credential reached provider target"
        wire = self.rfile.read(length)
        assert TOKEN.encode() not in wire, "ingress credential reached provider body"
        assert all(TOKEN not in value for value in self.headers.values()), (
            "ingress credential reached provider headers"
        )
        body = json.loads(wire)
        if getattr(self.server, "check_propagation", False):
            assert not any(name in self.headers for name in ("traceparent", "tracestate", "baggage"))
        credential = self.headers.get("Authorization") or self.headers.get("X-Api-Key")
        self.calls.put((self.path, credential, body))
        responses = self.path == "/responses"
        prompt = json.dumps(body["input"]) if responses else body["messages"][-1]["content"]
        if prompt == "provider rejected request":
            error = json.dumps({"error": {"message": PROVIDER_ERROR,
                                         "type": "invalid_request_error"}}).encode()
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(error)))
            self.end_headers()
            self.wfile.write(error)
            return
        if responses:
            events = [
                {"type": "response.created", "response": {
                    "id": "responses-witness", "status": "in_progress", "model": body["model"],
                }},
                {"type": "response.output_text.delta", "output_index": 0, "delta": "café "},
                {"type": "response.output_text.delta", "output_index": 0, "delta": "🧭"},
                {"type": "response.completed", "response": {
                    "id": "responses-witness", "status": "completed", "model": body["model"],
                    "usage": {"input_tokens": 3, "output_tokens": 2},
                }},
            ]
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for index, event in enumerate(events):
                self.wfile.write(("data: " + json.dumps(event, ensure_ascii=False) + "\n\n").encode())
                self.wfile.flush()
                if index == 1:
                    assert self.responses_release.wait(8), "CLI did not receive Responses text before completion"
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
            return
        truncated = body["messages"][-1]["content"] == "truncate before Finish"
        base = {"id": "provider-witness", "object": "chat.completion.chunk",
                "created": 1234, "model": body["model"]}
        usage = RICH_USAGE if self.hold_after_usage else {
            "prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5,
        }
        messages = [
            {"choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {"content": "café "}, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {"content": "🧭"}, "finish_reason": None}]},
            {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]},
            {"choices": [], "usage": usage},
        ]
        self.send_response(200)
        if getattr(self.server, "check_propagation", False):
            self.send_header("X-Request-Id", "private-fixture-request")
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for index, message in enumerate(messages):
            self.wfile.write(("data: " + json.dumps(base | message, ensure_ascii=False)
                              + "\n\n").encode())
            self.wfile.flush()
            if index == 1 and truncated:
                return
            if index == 1 and not self.hold_after_usage:
                assert self.release.wait(8), "client did not deliver text before the terminal"
        if self.hold_after_usage:
            # Keep the first socket open after Finish and Usage, before [DONE] and EOF.
            assert self.release.wait(25), "fixture did not reach restart"
            return
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def await_ready(process, logs):
    until = time.monotonic() + 15
    while time.monotonic() < until:
        if process.poll() is not None:
            raise RuntimeError("daemon exited before readiness")
        for line in logs.read_text(errors="replace").splitlines():
            if line.startswith("northd: ready "):
                return line.removeprefix("northd: ready ")
        time.sleep(0.02)
    raise RuntimeError("daemon readiness deadline")


MODEL = "gpt-6.3-astra"
CREDENTIAL_ENV = "OPENAI_API_KEY"


def provider_config(port):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"],
        cwd=ROOT, timeout=15,
    ))
    package = next(candidate for candidate in metadata["packages"] if candidate["name"] == "icr")
    registry = Path(package["manifest_path"]).parents[2] / "registry"
    assert registry.is_dir(), "locked ICR dataset missing"
    stream = {"execution": [{"mode": "stream"}],
              "validity": {"start": "2020-01-01T00:00:00Z", "end": "2030-01-01T00:00:00Z"}}
    return {
        "registry": {"path": str(registry), "digest": ICR_DATASET_DIGEST},
        "activation_limit": 12,
        "deployments": {
            "upstream": {
                "service": "https://api.openai.com/v1",
                "proxy": f"http://127.0.0.1:{port}/",
                "authority": "local-ci",
                "authentication": {"scheme": "bearer"},
                "credential_env": CREDENTIAL_ENV,
            },
            "subq": {
                "service": "https://api.subq.ai/v1",
                "proxy": f"http://127.0.0.1:{port}/",
                "authority": "local-ci-subq",
                "authentication": {"scheme": "bearer"},
                "credential_env": CREDENTIAL_ENV,
            },
            "header": {
                "service": "https://api.openai.com/v1",
                "proxy": f"http://127.0.0.1:{port}/",
                "authority": "local-ci-header",
                "authentication": {"scheme": "header", "name": "x-api-key"},
                "credential_env": "SECOND_API_KEY",
            },
        },
        "bindings": {
            "text": {
                "offering": "openai/gpt-6.3-astra",
                "surface": "openai/chat-completions",
                "deployment": "upstream",
                "conditions": {"execution": [{"mode": "stream"}],
                               "validity": {"start": "2020-01-01T00:00:00Z",
                                            "end": "2030-01-01T00:00:00Z"}},
            },
            "second-model": {
                "offering": "openai/gpt-6.2-astra",
                "surface": "openai/chat-completions",
                "deployment": "upstream",
                "conditions": stream,
            },
            "subq-model": {
                "offering": "subq/savant-1.4",
                "surface": "subq/chat-completions",
                "deployment": "subq",
                "conditions": stream,
            },
            "header-model": {
                "offering": "openai/gpt-6.2-astra",
                "surface": "openai/chat-completions",
                "deployment": "header",
                "conditions": stream,
            },
            "declared-only": {
                "deployment": "upstream",
                "conditions": stream,
                "declared": {
                    "provider": "local",
                    "wire": "openai.chat",
                    "model": "private-model",
                    "route": "chat/completions",
                    "capabilities": {"modalities": {"input": {"text": {}},
                                                     "output": ["text"]}},
                },
            },
            "responses-declared": {
                "deployment": "upstream",
                "conditions": stream,
                "declared": {
                    "provider": "openai",
                    "wire": "openai.responses",
                    "model": "private-responses",
                    "route": "responses",
                    "capabilities": {"modalities": {"input": {"text": {}},
                                                     "output": ["text"]}},
                },
            },
            "max-output-override": {
                "offering": "openai/gpt-6.3-astra",
                "surface": "openai/chat-completions",
                "deployment": "upstream",
                "conditions": stream,
                "declared": {"capabilities": {"max_output": 4096}},
            },
            "structured-output-override": {
                "offering": "openai/gpt-6.3-astra",
                "surface": "openai/chat-completions",
                "deployment": "upstream",
                "conditions": stream,
                "declared": {"capabilities": {"structured_output": ["strict_schema"]}},
            },
            "structured-output-empty": {
                "offering": "openai/gpt-6.3-astra",
                "surface": "openai/chat-completions",
                "deployment": "upstream",
                "conditions": stream,
                "declared": {"capabilities": {"structured_output": []}},
            },
        },
    }


def wait_for_text(pipe, expected):
    output = b""
    deadline = time.monotonic() + 5
    while len(output) < len(expected):
        ready, _, _ = select.select([pipe], [], [], max(deadline - time.monotonic(), 0))
        assert ready, "no streaming bytes before provider terminal barrier"
        new = os.read(pipe.fileno(), len(expected) - len(output))
        assert new, "CLI exited before first streamed part"
        output += new
    assert output == expected, "unexpected first streamed part"
    return output


class UsagePeer(ProviderPeer):
    hold_after_usage = True
    calls = queue.Queue()
    release = threading.Event()


@contextmanager
def daemon(target, root, settings, env, name):
    logs = root / name
    with logs.open("w") as log:
        process = subprocess.Popen(
            [target / "northd", "--config", settings], cwd=root, env=env,
            stdout=subprocess.DEVNULL, stderr=log,
        )
        try:
            yield process, await_ready(process, logs)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=10)
            assert TOKEN not in logs.read_text() and KEY not in logs.read_text()


def usage_row(db):
    with closing(sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True, timeout=0.1)) as audit:
        query = "SELECT execution,revision,observation_cursor,state,usage_payload FROM executions LIMIT 2"
        rows = audit.execute(query).fetchall()
        if rows:
            assert audit.execute("PRAGMA application_id").fetchone() == (0x4E525448,)
            assert audit.execute("PRAGMA user_version").fetchone() == (3,)
            assert isinstance(rows[0][0], bytes)
            assert rows[0][4] is None or isinstance(rows[0][4], bytes)
    if rows:
        assert len(rows) == 1, "restart created a second execution"
        return rows[0]
    return None


def await_committed_usage(db, process):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline and process.poll() is None:
        try:
            row = usage_row(db)
        except sqlite3.OperationalError as error:
            if error.sqlite_errorcode != sqlite3.SQLITE_BUSY:
                raise
            # An audit read can overlap a commit's exclusive lock. Only retry
            # in this bounded wait, not while verifying reopened state below.
            time.sleep(0.01)
            continue
        if row and row[4] and json.loads(row[4]) == EXPECTED_USAGE:
            assert row[3] == "active", "held stream unexpectedly settled before EOF"
            assert row[1] == row[2] and row[2] > 1
            return row
        # Polling only detects durable SQLite evidence; the fixture never releases here.
        time.sleep(0.01)
    raise AssertionError("native usage did not become durable before EOF")


def usage_restart(target, root, settings, db, env, model):
    with daemon(target, root, settings, env, "initial-stderr") as (process, origin):
        args = [target / "north", "prompt", "--endpoint", origin,
                "--token-env", "NORTH_DAEMON_TOKEN", "native usage recovery"]
        with subprocess.Popen(args, env=env, cwd=root, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE) as cli:
            try:
                before = await_committed_usage(db, process)
                path, auth, request = UsagePeer.calls.get_nowait()
                assert path == "/chat/completions" and auth == f"Bearer {KEY}"
                assert request["model"] == model and request["stream"] is True
                assert UsagePeer.calls.empty()
                assert not UsagePeer.release.is_set()
                process.kill()
                assert process.wait(timeout=5) == -signal.SIGKILL
                output, error = cli.communicate(timeout=5)
                for secret in (TOKEN.encode(), KEY.encode()):
                    assert secret not in output and secret not in error
            finally:
                if cli.poll() is None:
                    cli.kill()
                    cli.wait(timeout=5)
    id_, revision, cursor, _, raw_usage = before
    assert usage_row(db) == before, "snapshot changed outside recovery"
    with daemon(target, root, settings, env, "recovered-stderr") as (process, _):
        assert usage_row(db) == (id_, revision + 1, cursor + 1, "indeterminate", raw_usage)
        process.send_signal(signal.SIGTERM)
        assert process.wait(timeout=10) == 0
    assert UsagePeer.calls.empty(), "restart sent another provider POST"
    print("PASS: native usage survives SIGKILL after Finish+Usage and before EOF; no resubmit")


def verify_discovery(target, root, origin, env, db):
    assert 32 <= len(KEY) <= 256 and all(33 <= ord(char) <= 126 for char in KEY)
    command = [target / "north", "discover", "--endpoint", origin,
               "--token-env", "NORTH_DAEMON_TOKEN"]
    denied = subprocess.run(command, env=env | {"NORTH_DAEMON_TOKEN": KEY},
                            cwd=root, capture_output=True, timeout=15)
    assert denied.returncode != 0 and not denied.stdout
    assert KEY.encode() not in denied.stderr
    assert b"failed to configure or open the RAEP endpoint" in denied.stderr
    found = subprocess.run(command, env=env, cwd=root, capture_output=True, timeout=15)
    assert found.returncode == 0 and not found.stderr
    assert TOKEN.encode() not in found.stdout and KEY.encode() not in found.stdout
    catalog = json.loads(found.stdout)
    assert [agent["agent"]["id"] for agent in catalog["agents"]] == ["north"]
    assert catalog["operations"] == []
    assert ProviderPeer.calls.empty(), "discovery dispatched inference"
    if db is None:
        return
    with closing(sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True)) as audit:
        assert audit.execute("SELECT COUNT(*) FROM sessions").fetchone() == (0,)
        assert audit.execute("SELECT COUNT(*) FROM executions").fetchone() == (0,)


def verify_fault_then_ok(args, root, env, model, db):
    truncated = subprocess.run(
        [*args[:-1], "truncate before Finish"], env=env, cwd=root,
        capture_output=True, timeout=15,
    )
    assert truncated.returncode == 1 and truncated.stdout == "café ".encode()
    assert all(secret.encode() not in truncated.stderr for secret in (TOKEN, KEY))
    path, auth, request = ProviderPeer.calls.get_nowait()
    assert (path, auth, request["model"]) == ("/chat/completions", f"Bearer {KEY}", model)
    assert request["messages"][-1]["content"] == "truncate before Finish"
    assert ProviderPeer.calls.empty(), "incomplete provider stream retried"
    assert usage_row(db)[3] == "indeterminate"

    rejected = subprocess.run(
        [*args[:-1], "provider rejected request"], env=env, cwd=root,
        capture_output=True, timeout=15,
    )
    assert rejected.returncode == 1 and not rejected.stdout
    assert b"execution outcome is indeterminate" in rejected.stderr
    assert all(marker.encode() not in rejected.stderr for marker in (TOKEN, KEY, PROVIDER_ERROR))
    path, auth, request = ProviderPeer.calls.get_nowait()
    assert (path, auth, request["model"]) == ("/chat/completions", f"Bearer {KEY}", model)
    assert request["messages"][-1]["content"] == "provider rejected request"
    assert ProviderPeer.calls.empty(), "provider rejection retried"


def provision(target, root, path, *, success=False):
    # No config, credentials, Cargo invocation or fixture-only provisioning API.
    result = subprocess.run(
        [target / "northd", "--provision-sqlite", path], cwd=root, env={},
        capture_output=True, timeout=15,
    )
    assert result.returncode == (0 if success else 1), "unexpected database provisioning status"
    assert not result.stdout and b"northd: ready" not in result.stderr
    if not success:
        assert b"SQLite path or provenance rejected" in result.stderr
        assert os.fsencode(path) not in result.stderr


def reject_existing(target, root, path):
    before = path.lstat()
    data = path.read_bytes()
    provision(target, root, path)
    assert path.lstat().st_ino == before.st_ino and path.read_bytes() == data


def provision_fresh(target, root, db):
    provision(target, root, db, success=True)
    assert db.is_file() and db.stat().st_mode & 0o077 == 0
    reject_existing(target, root, db)
    before = db.read_bytes()
    for name, extra in [
        ("relative.sqlite", []), ("extra.sqlite", ["--config", "unused"]),
        *((str(db) + suffix, []) for suffix in ("-journal", "-wal", "-shm")),
    ]:
        path = root / name
        argument = name if name == "relative.sqlite" else path
        result = subprocess.run(
            [target / "northd", "--provision-sqlite", argument, *extra],
            cwd=root, env={}, capture_output=True, timeout=15,
        )
        assert result.returncode == 1 and b"usage: northd" in result.stderr
        assert b"northd: ready" not in result.stderr and not path.exists()
        assert db.read_bytes() == before
    foreign = root / "foreign.sqlite"
    foreign.write_bytes(b"not a North database")
    foreign.chmod(0o600)
    reject_existing(target, root, foreign)
    link = root / "link.sqlite"
    link.symlink_to(foreign)
    reject_existing(target, root, link)
    assert link.is_symlink() and link.readlink() == foreign
    blocked = root / "blocked.sqlite"
    sidecar = root / "blocked.sqlite-wal"
    sidecar.write_bytes(b"preserve")
    provision(target, root, blocked)
    assert not blocked.exists() and sidecar.read_bytes() == b"preserve"


def write_settings(path, config, storage=None):
    # The fixture authors TOML independently of the daemon DTOs. Nested
    # values here are the typed fixture's ICR request, not wire documents.
    def literal(value):
        if isinstance(value, dict):
            return "{ " + ", ".join(f"{k} = {literal(v)}" for k, v in value.items()) + " }"
        if isinstance(value, list):
            return "[" + ", ".join(map(literal, value)) + "]"
        if isinstance(value, str):
            return json.dumps(value, ensure_ascii=False)
        return str(value)

    tables = dict(config)
    if storage is not None:
        tables["storage"] = storage
    path.write_text("\n".join(
        f"[{table}]\n" + "\n".join(f"{k} = {literal(v)}" for k, v in fields.items())
        for table, fields in tables.items()
    ) + "\n", encoding="utf-8")


def reject_unsealed_secure_database(target, root, config, env):
    settings = root / "unsealed.toml"
    missing = root / "missing.sqlite"

    def refused(path, extra=None, expected=b"SQLite path or provenance rejected"):
        write_settings(settings, config, {"backend": "sqlite", "path": str(path)} | (extra or {}))
        result = subprocess.run(
            [target / "northd", "--config", settings], cwd=root, env=env,
            capture_output=True, timeout=15,
        )
        assert result.returncode != 0
        assert b"northd: ready" not in result.stderr
        assert expected in result.stderr
        assert TOKEN.encode() not in result.stderr and KEY.encode() not in result.stderr

    refused(missing, {"storage_backend": "seaorm-sqlite"},
            b"expected a bounded typed configuration")
    assert not missing.exists(), "retired selector created state"
    refused(missing)
    assert not missing.exists(), "startup implicitly created state"

    foreign = root / "unsealed.sqlite"
    with closing(sqlite3.connect(foreign)) as con:
        con.execute("CREATE TABLE unrelated(value TEXT)")
    foreign.chmod(0o600)
    reject_existing(target, root, foreign)
    before = foreign.read_bytes()
    refused(foreign)
    assert foreign.read_bytes() == before, "startup changed unsealed state"


def verify_live_reconnect(target, root, settings, db, env, model):
    env = env | {"NORTH_WITNESS_CHECKPOINT": str(root / "volatile-cursor")}
    release = root / "continue-sse"
    command = ["cargo", "test", "--locked", "-p", "north-cli", "--test", "live_reconnect"]
    subprocess.run([*command, "--no-run"], cwd=ROOT, check=True, timeout=300)
    with daemon(target, root, settings, env, "live-reconnect.log") as (process, origin):
        with subprocess.Popen(
            [*command, "--", "--ignored", "--exact", "live_reconnect"],
            cwd=ROOT, env=env | {"NORTH_WITNESS_ORIGIN": origin,
                                 "NORTH_WITNESS_RELEASE": str(release)},
        ) as witness:
            try:
                until = time.monotonic() + 30
                while witness.poll() is None and time.monotonic() < until:
                    if release.is_file():
                        ProviderPeer.release.set()
                    time.sleep(0.01)
                assert witness.poll() == 0, "official client witness failed"
                assert release.is_file(), "witness did not reconnect before provider release"
            finally:
                ProviderPeer.release.set()
                if witness.poll() is None:
                    witness.kill()
        process.terminate()
        assert process.wait(timeout=10) == 0
        path, auth, request = ProviderPeer.calls.get_nowait()
        assert (path, auth, request["model"]) == ("/chat/completions", f"Bearer {KEY}", model)
        assert request["messages"][-1]["content"] == "live reconnect"
        assert ProviderPeer.calls.empty(), "reconnection caused a second inference"
        before = usage_row(db)
        assert before[3] == "completed"
    with daemon(target, root, settings, env, "restart-observe.log") as (process, origin):
        result = subprocess.run(
            [*command, "--", "--ignored", "--exact", "restart::stale_cursor"],
            cwd=ROOT, env=env | {"NORTH_WITNESS_ORIGIN": origin},
            check=True, timeout=30, text=True, stdout=subprocess.PIPE,
        )
        assert "test restart::stale_cursor ... ok" in result.stdout, result.stdout
        process.terminate()
        assert process.wait(timeout=10) == 0
    assert usage_row(db) == before, "observe after restart changed the execution"
    assert ProviderPeer.calls.empty(), "observe after restart triggered provider I/O"
    print("PASS: live RAEP resume, reclaimed origin rejected, stale cursor rejected after restart, one provider request")


def immediately_term_ready_daemon(target, root, settings, env):
    with subprocess.Popen([target / "northd", "--config", settings], cwd=root, env=env,
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as process:
        try:
            received = b""
            deadline = time.monotonic() + 15
            while b"northd: ready " not in received or not received.endswith(b"\n"):
                remaining = deadline - time.monotonic()
                assert remaining > 0 and select.select([process.stderr], [], [], remaining)[0]
                chunk = os.read(process.stderr.fileno(), 4096)
                assert chunk, received
                received += chunk
            # Send at the actual readiness write, without a sleep or polling delay.
            process.send_signal(signal.SIGTERM)
            _, tail = process.communicate(timeout=10)
            assert process.returncode == 0, (received, tail)
            assert TOKEN.encode() not in received + tail and KEY.encode() not in received + tail
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=5)
    print("PASS: immediate SIGTERM after readiness exits cleanly")


def verify_binding_selection(target, root, settings, env):
    logs = root / "stderr-selection"
    with logs.open("w") as log:
        process = subprocess.Popen(
            [target / "north", "service", "run", "--config", settings],
            cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=log,
        )
        try:
            origin = await_ready(process, logs)
            ProviderPeer.release.set()

            def prompt(*extra):
                return subprocess.run(
                    [target / "north", "prompt", "--endpoint", origin,
                     "--token-env", "NORTH_DAEMON_TOKEN", *extra, "orientation"],
                    cwd=root, env=env, capture_output=True, timeout=15)

            default = prompt()
            assert default.returncode == 0, default.stderr
            assert default.stdout.decode() == "café 🧭"
            first = ProviderPeer.calls.get_nowait()
            assert first[2]["model"] == "gpt-6.3-astra", first
            selected = prompt("--binding", "second-model")
            assert selected.returncode == 0, selected.stderr
            assert selected.stdout.decode() == "café 🧭"
            second = ProviderPeer.calls.get_nowait()
            assert second[2]["model"] == "gpt-6.2-astra", second
            # A second service speaking the same wire, selected per execution.
            subq = prompt("--binding", "subq-model")
            assert subq.returncode == 0, subq.stderr
            assert subq.stdout.decode() == "café 🧭"
            third = ProviderPeer.calls.get_nowait()
            assert third[2]["model"] == "subq-savant-1.4", third
            # Header authentication instead of Bearer.
            header = prompt("--binding", "header-model")
            assert header.returncode == 0, header.stderr
            fifth = ProviderPeer.calls.get_nowait()
            assert fifth[1] == KEY and fifth[2]["model"] == "gpt-6.2-astra", fifth
            # An operator-declared service absent from the registry, same path.
            declared = prompt("--binding", "declared-only")
            assert declared.returncode == 0, declared.stderr
            sixth = ProviderPeer.calls.get_nowait()
            assert sixth[2]["model"] == "private-model", sixth
            for alias in ("max-output-override", "structured-output-override",
                          "structured-output-empty"):
                overridden = prompt("--binding", alias)
                assert overridden.returncode == 0, overridden.stderr
                call = ProviderPeer.calls.get_nowait()
                assert (call[0], call[1], call[2]["model"]) == (
                    "/chat/completions", f"Bearer {KEY}", "gpt-6.3-astra",
                ), call
            ProviderPeer.responses_release.clear()
            response_args = [
                target / "north", "prompt", "--endpoint", origin,
                "--token-env", "NORTH_DAEMON_TOKEN", "--binding",
                "responses-declared", "orientation",
            ]
            with subprocess.Popen(response_args, cwd=root, env=env,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as responses:
                try:
                    first = wait_for_text(responses.stdout, "café ".encode())
                finally:
                    ProviderPeer.responses_release.set()
                output, error = responses.communicate(timeout=15)
                assert responses.returncode == 0, error
                assert first + output == "café 🧭".encode()
            path, auth, request = ProviderPeer.calls.get_nowait()
            assert (path, auth, request["model"]) == (
                "/responses", f"Bearer {KEY}", "private-responses",
            ), (path, auth, request)
            assert request["stream"] is True
            assert "orientation" in json.dumps(request["input"])
            assert "previous_response_id" not in request and "conversation" not in request
            rejected = prompt("--binding", "absent")
            assert rejected.returncode != 0, "unknown binding alias was admitted"
            assert ProviderPeer.calls.empty(), "rejected selection reached inference"
        finally:
            if process.poll() is None:
                process.send_signal(signal.SIGTERM)
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
        assert process.returncode == 0, "daemon did not shut down cleanly"
    print("PASS: per-execution binding selection through the real CLI and daemon")


def verify(target, usage_recovery=False, fault_then_ok=False,
           live_reconnect=False, ready_shutdown=False, memory=False, no_sql=False,
           binding_selection=False):
    handler = UsagePeer if usage_recovery else ProviderPeer
    peer = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    server = threading.Thread(target=peer.serve_forever, daemon=True)
    server.start()
    model = MODEL
    credential_env = CREDENTIAL_ENV
    try:
        with tempfile.TemporaryDirectory(prefix="north-e2e-", dir=Path.home()) as temporary:
            root = Path(temporary)
            settings = root / "config.toml"
            db = root / "north.sqlite"
            agents = root / "agents-tree"
            (agents / "agents").mkdir(parents=True)
            (agents / "config.toml").write_text('default = "north"\n')
            (agents / "agents" / "north.toml").write_text(
                'id = "north"\nname = "North"\n[instructions]\n'
                'text = "Single text inference"\n'
            )
            config = {
                "daemon": {"listen": "127.0.0.1:0", "principal": "ci-owner", "scope": "local-ci",
                           "text": {"binding": "text"}},
                "agents": {"directory": str(agents)},
                "supervisor": {"parallelism": 2, "recovery_bound": 16},
                "provider": provider_config(peer.server_port),
            }
            storage = None if memory else {"backend": "sqlite", "path": str(db)}
            if not memory:
                provision_fresh(target, root, db)
            write_settings(settings, config, storage)
            env = os.environ | {"NORTH_DAEMON_TOKEN": TOKEN, credential_env: KEY,
                                "SECOND_API_KEY": KEY}
            if memory:
                for invalid_db in (None, "", str(db)):
                    invalid = root / "must-not-start.toml"
                    write_settings(invalid, config, {"backend": "sqlite", "path": invalid_db})
                    rejected = subprocess.run([target / "northd", "--config", invalid],
                                              cwd=root, env=env, capture_output=True, timeout=15)
                    assert rejected.returncode != 0 and b"ready" not in rejected.stderr
                    assert not db.exists() and handler.calls.empty()
                    if no_sql and invalid_db == str(db):
                        assert b"SQLite persistence requires stock-sqlite" in rejected.stderr
                if no_sql:
                    rejected = subprocess.run(
                        [target / "northd", "--provision-sqlite", db], cwd=root, env={},
                        capture_output=True, timeout=15,
                    )
                    assert rejected.returncode != 0 and b"ready" not in rejected.stderr
                    assert b"SQLite provisioning requires stock-sqlite" in rejected.stderr
                    assert not db.exists() and handler.calls.empty()
            if not memory:
                reject_unsealed_secure_database(target, root, config, env)
            if ready_shutdown:
                immediately_term_ready_daemon(target, root, settings, env)
                assert handler.calls.empty(), "shutdown dispatched inference"
                return
            if binding_selection:
                verify_binding_selection(target, root, settings, env)
                return
            invalid = config | {"provider": config["provider"] | {
                "bindings": {"text": config["provider"]["bindings"]["text"]
                             | {"offering": "openai/absent-model"}}}}
            wrong = root / "wrong.toml"
            write_settings(wrong, invalid, storage)
            rejected = subprocess.run(
                [target / "northd", "--config", wrong], cwd=root, env=env,
                capture_output=True, timeout=15,
            )
            assert rejected.returncode != 0, "unresolvable ICR binding started"
            assert all(marker.encode() not in rejected.stderr + rejected.stdout
                       for marker in (TOKEN, KEY, PROVIDER_ERROR))
            assert b"binding not applicable" in rejected.stderr
            assert b"ready" not in rejected.stderr and handler.calls.empty()
            if live_reconnect:
                verify_live_reconnect(target, root, settings, db, env, model)
                return
            if usage_recovery:
                usage_restart(target, root, settings, db, env, model)
                return
            logs = root / "stderr"
            with logs.open("w") as log:
                process = subprocess.Popen(
                    [target / "north", "service", "run", "--config", settings],
                    cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=log,
                )
                try:
                    origin = await_ready(process, logs)
                    verify_discovery(target, root, origin, env, None if memory else db)
                    args = [target / "north", "prompt", "--endpoint", origin,
                            "--token-env", "NORTH_DAEMON_TOKEN", "orientation"]
                    denied = subprocess.run(
                        args, env=env | {"NORTH_DAEMON_TOKEN": "wrong" * 13},
                        cwd=root, capture_output=True, timeout=15,
                    )
                    assert denied.returncode != 0 and not denied.stdout, "invalid ingress was not denied"
                    assert ProviderPeer.calls.empty(), "rejected peer reached inference"
                    if fault_then_ok:
                        verify_fault_then_ok(args, root, env, model, db)
                    with subprocess.Popen(args, env=env, cwd=root, stdout=subprocess.PIPE,
                                          stderr=subprocess.PIPE) as good:
                        try:
                            first = wait_for_text(good.stdout, "café ".encode())
                        finally:
                            ProviderPeer.release.set()
                        output, error = good.communicate(timeout=15)
                        stdout = first + output
                        for marker in (TOKEN, KEY, PROVIDER_ERROR):
                            assert marker.encode() not in stdout, "sentinel in prompt stdout"
                            assert marker.encode() not in error, "sentinel in prompt stderr"
                        assert good.returncode == 0, "valid prompt failed"
                        assert stdout == "café 🧭".encode(), "unexpected prompt output"
                    path, auth, request = ProviderPeer.calls.get_nowait()
                    assert path == "/chat/completions" and auth == f"Bearer {KEY}", "unexpected provider request"
                    assert request["model"] == model and request["stream"] is True
                    assert request["messages"][-1]["content"] == "orientation"
                    assert ProviderPeer.calls.empty(), "observed a duplicate inference"
                finally:
                    if process.poll() is None:
                        process.send_signal(signal.SIGTERM)
                        try:
                            process.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()
                            raise
                assert process.returncode == 0, "daemon did not shut down cleanly"
            if memory:
                assert not db.exists(), "Memory created a database"
                print("PASS: volatile Memory CLI inference and clean shutdown")
                return
            with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as audit:
                assert audit.execute("PRAGMA integrity_check").fetchone() == ("ok",)
                assert audit.execute("PRAGMA application_id").fetchone() == (0x4E525448,)
                assert audit.execute("PRAGMA user_version").fetchone() == (3,)
                assert audit.execute("""
                    SELECT principal,scope,typeof(session),state,typeof(usage_payload)
                    FROM executions WHERE state='completed'
                """).fetchall() == [(b"ci-owner", b"local-ci", "blob", "completed", "blob")]
                assert audit.execute("SELECT COUNT(*) FROM executions").fetchone() == (1 + 2 * int(fault_then_ok),)
                if fault_then_ok:
                    assert audit.execute("SELECT state FROM executions ORDER BY state").fetchall() == [
                        ("completed",), ("indeterminate",), ("indeterminate",),
                    ]
            daemon_stderr = logs.read_bytes()
            assert all(marker.encode() not in daemon_stderr for marker in (TOKEN, KEY, PROVIDER_ERROR))
            scenario = "one incomplete, one rejected, then one completed" if fault_then_ok else "one streamed request"
            print(f"PASS (icr): real CLI/daemon/RAEP/Norte SDK, deny before send, "
                  f"{scenario}, clean shutdown")
    finally:
        handler.release.set()
        handler.responses_release.set()
        peer.shutdown()
        peer.server_close()
        server.join(timeout=5)


def experimental_http_metrics():
    """Exercise the existing SDK binding twice, not a daemon or provider benchmark."""
    if not __debug__:
        raise RuntimeError("the experimental witness requires Python assertions")
    # Paired with the fixed binding in the Rust experimental metrics witness.
    metrics_key = "north-ci-provider-fixture-only"
    build = subprocess.run(
        ["cargo", "test", "--offline", "--locked", "-p", "north-daemon",
         "--test", "experimental_http_metrics", "--no-run",
         "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, timeout=600,
    )
    binary, = (record["executable"] for record in map(json.loads, build.stdout.splitlines())
               if record["reason"] == "compiler-artifact" and record.get("executable")
               and record["profile"]["test"]
               and record["target"]["name"] == "experimental_http_metrics")
    with ThreadingHTTPServer(("127.0.0.1", 0), ProviderPeer) as peer:
        peer.check_propagation = True
        ProviderPeer.release.set()
        serving = threading.Thread(target=peer.serve_forever, daemon=True)
        serving.start()
        try:
            subprocess.run(
                [binary, "--ignored", "--exact", "same_binding_without_export"],
                check=True, timeout=30,
                env={"FIXTURE_API_KEY": metrics_key, "NO_PROXY": "*",
                     "NORTH_WITNESS_PORT": str(peer.server_port),
                     "OTEL_RESOURCE_ATTRIBUTES": "private.secret=must-not-appear"},
            )
            first, second = ProviderPeer.calls.get_nowait(), ProviderPeer.calls.get_nowait()
            assert first == second and ProviderPeer.calls.empty()
            assert first[:2] == ("/chat/completions", f"Bearer {metrics_key}")
            assert first[2]["model"] == "private-model"
            print("PASS: identical requests, one POST per binding, no trace propagation")
        finally:
            peer.shutdown()
            serving.join(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", type=Path, default=Path("target/debug"))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--memory", action="store_true")
    mode.add_argument("--memory-no-sql", action="store_true")
    mode.add_argument("--experimental-http-metrics", action="store_true")
    mode.add_argument("--usage-recovery", action="store_true")
    mode.add_argument("--fault-then-ok", action="store_true")
    mode.add_argument("--live-reconnect", action="store_true")
    mode.add_argument("--ready-shutdown", action="store_true")
    mode.add_argument("--binding-selection", action="store_true")
    args = parser.parse_args()
    if args.experimental_http_metrics:
        experimental_http_metrics()
        raise SystemExit(0)
    verify(args.target.resolve(), args.usage_recovery, args.fault_then_ok,
           args.live_reconnect, args.ready_shutdown,
           args.memory or args.memory_no_sql or args.binding_selection,
           args.memory_no_sql, args.binding_selection)
