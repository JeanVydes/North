"""Check the full message and identity of proposed North commits."""
import os
from pathlib import Path
import re
import subprocess
import sys


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], text=True).strip()


def check_message(message: str, label: str) -> None:
    if re.search(r"^\s*co-authored-by\s*:", message, re.M | re.I):
        sys.exit(f"{label}: Co-authored-by not allowed in automated contributions")


def check_identity() -> None:
    if any(name.startswith(("GIT_AUTHOR_", "GIT_COMMITTER_")) for name in os.environ):
        sys.exit("Unexpected author/committer environment override")
    name, email = (git("config", "--get", key) for key in ("user.name", "user.email"))
    if not name or "@" not in email:
        sys.exit("Missing configured human Git identity")
    for role in ("GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"):
        if not git("var", role).startswith(f"{name} <{email}> "):
            sys.exit(f"{role} does not match configured identity")


def check_range(head: str, base: str | None) -> None:
    head = git("rev-parse", "--verify", f"{head}^{{commit}}")
    if base and set(base) != {"0"}:
        base = git("rev-parse", "--verify", f"{base}^{{commit}}")
        commits = git("rev-list", f"{base}..{head}").splitlines()
    else:
        commits = git("rev-list", head).splitlines()
    for commit in commits:
        obj = git("cat-file", "commit", commit)
        header, _, message = obj.partition("\n\n")
        check_message(message, commit)
        for prefix in ("author ", "committer "):
            ident = next((line for line in header.splitlines() if line.startswith(prefix)), "")
            if not re.fullmatch(r".+ <[^<>]+@[^<>]+> \d+ [+-]\d{4}", ident):
                sys.exit(f"{commit}: malformed {prefix.strip()} identity")
    print(f"Checked full messages/headers for {len(commits)} commits")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["identities"]:
            check_identity()
        case ["message", filename]:
            check_message(Path(filename).read_text(encoding="utf-8"), filename)
        case ["range", head, *base] if len(base) <= 1:
            check_range(head, base[0] if base else None)
        case _:
            sys.exit("Usage: check_attribution.py identities|message FILE|range HEAD [BASE]")
