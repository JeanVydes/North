"""Exercise the installed read-only CLI against a witness session left open by a peer."""

import json
import subprocess
import tempfile


def read(cli, root, origin, token, session):
    with tempfile.TemporaryDirectory(dir=root) as isolated:
        result = subprocess.run(
            [cli, "observe", "--endpoint", origin, "--token-env", "OBSERVER",
             "--session", session],
            cwd=isolated, env={"OBSERVER": token}, capture_output=True, timeout=15,
        )
    assert token.encode() not in result.stdout + result.stderr
    return result


def retained(cli, root, origin, token, session, stream, high):
    denied = read(cli, root, origin, "invalid-" * 8, session)
    assert denied.returncode == 1 and not denied.stdout and denied.stderr
    missing = read(cli, root, origin, token, "unknown-session")
    assert missing.returncode == 1 and not missing.stdout and missing.stderr
    first = read(cli, root, origin, token, session)
    assert first.returncode == 0 and not first.stderr, first.stderr
    assert first.stdout.endswith(b"\n") and all(32 <= c < 127 for c in first.stdout[:-1])
    report = json.loads(first.stdout)
    assert report["session"] == session and report["stream"] == stream
    assert report["high_water"] == high
    message, terminal = report["entries"]
    assert message["kind"] == "message" and message["sequence"] == high - 1
    assert message["message"] and message["parts"] == ["café 🧭"]
    assert terminal == {"kind": "settled", "execution": message["execution"],
                        "sequence": high, "outcome": "completed"}
    second = read(cli, root, origin, token, session)
    assert second.returncode == 0 and not second.stderr and second.stdout == first.stdout
    print("PASS: two real CLI observers, same complete text/settlement, no controller or ACK")
