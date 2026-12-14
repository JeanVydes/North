"""Verify that each original mandate section maps to one acceptance gate."""
from hashlib import sha256
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
HISTORICAL_SOURCE_SHA256 = {
    "00-fundacion.md": "8bb2b9e70fdddc12730de674b1098354be93042270c0663241ed9cbf373d7a88",
    "01-rust-y-storage.md": "426c505df98be6e1b68fe51afe3b070922ab10f1b8396a60989bd0e91fcb32f9",
    "02-generics.md": "191a664b9ed12894507bf23b4faa3d2c7b99cc507234061799fb2b682a6577ff",
}


def validate() -> list[str]:
    originals = sorted((DOCS / "mandate").glob("*.md"))
    errors = []
    if {source.name for source in originals} != HISTORICAL_SOURCE_SHA256.keys():
        errors.append("Expected exactly the three historical mandate originals")
    sources = []
    for source in originals:
        if sha256(source.read_bytes()).hexdigest() != HISTORICAL_SOURCE_SHA256.get(source.name):
            errors.append(f"Historical mandate bytes changed: {source.name}")
        sources.extend((int(number), source.name) for number in re.findall(
            r"^## (\d+)\. ", source.read_text(encoding="utf-8"), re.M
        ))
    if [number for number, _ in sources] != list(range(167)):
        errors.append("Source sections should be contiguous §0–§166")
    acceptance = (DOCS / "acceptance.md").read_text(encoding="utf-8")
    gates = set(re.findall(r"^\| (W\d{2}) \|", acceptance, re.M))
    matrix = (DOCS / "traceability.md").read_text(encoding="utf-8")
    rows = re.findall(r"^\| \[§(\d+)\]\(mandate/([^)]+)\)(.*)$", matrix, re.M)
    if [(int(number), filename) for number, filename, _ in rows] != sources:
        errors.append("Traceability must cover each exact source section in order")
    for number, _, row in rows:
        clauses = set(re.findall(r"\bW\d{2}\b", row))
        if not clauses or clauses - gates:
            errors.append(f"§{number}: missing or unknown gate")
    for relative in ("ARCHITECTURE.md", "AGENTS.md", "README.md",
                     "docs/decision-0001.md", "docs/historical-gaps.md",
                     "docs/boundaries.md", "docs/references.md"):
        path = ROOT / relative
        if not path.is_file() or path.stat().st_size == 0:
            errors.append(f"Missing normative file: {relative}")
    return errors


if __name__ == "__main__":
    faults = validate()
    if faults:
        sys.exit("\n".join(faults))
    print("167 traceable sections; gate references valid (not acceptance evidence)")
