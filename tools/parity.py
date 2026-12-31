"""Check local/CI verification parity and report independently verified features."""
from pathlib import Path
import re
import tomllib

root = Path(__file__).resolve().parents[1]


def check_verification():
    ci = (root / ".github/workflows/check.yml").read_text(encoding="utf8")
    docs = (root / "AGENTS.md").read_text(encoding="utf8")
    rust = tomllib.loads((root / "rust-toolchain.toml").read_text(encoding="utf8"))["toolchain"]
    targets = {"x86_64-pc-windows-msvc", "i686-pc-windows-msvc"}
    ci_targets = re.search(r"^ +targets: (.+)$", ci, re.MULTILINE)
    if (set(rust.get("targets", [])) != targets or not ci_targets
            or {t.strip() for t in ci_targets[1].split(",")} != targets):
        raise ValueError("Declare both MSVC targets locally and in CI")
    if f'dtolnay/rust-toolchain@{rust["channel"]}' not in ci:
        raise ValueError("Use the same Rust toolchain locally and in CI")
    setup = re.search(r"actions/setup-python@\S+\s+with:\s+python-version: ['\"]?3\.12['\"]?$", ci, re.MULTILINE)
    if not ci.endswith("\n") or not setup or setup.start() > ci.find("- run: python "):
        raise ValueError("Configure Python explicitly and end check.yml with a newline")
    commands = re.findall(r"^ +- run: (.+)$", ci, re.MULTILINE)
    block = docs.split("```powershell\n", 1)[1].split("```", 1)[0]
    local = [line for line in block.splitlines() if line and not line.startswith("#")]
    if len(commands) != 8 or commands != local:
        raise ValueError("Keep the eight AGENTS.md checks in CI order")


check_verification()
matrix = root / "docs/product/feature-parity.md"
states = {"Unresearched", "Researched", "Planned", "In Progress", "Implemented",
          "Verified", "Partial", "Blocked", "Not Applicable"}
rows = {}
for line in matrix.read_text(encoding="utf8").splitlines():
    if "|" not in line or line.startswith(("ID|", "---")):
        continue
    fields = line.split("|")
    key, priority, status = fields[0], fields[7], fields[-1]
    if (len(fields) != 12 or key in rows or not re.fullmatch(r"[A-Z]+\d+", key)
            or priority not in {"P0", "P1", "P2", "P3"} or status not in states
            or (status == "Verified" and fields[-2] in {"", "—"})):
        raise ValueError(line)
    rows[key] = (priority, status)

for scope in ["All", "Core", "P0", "P1", "P2", "P3"]:
    items = [s for p, s in rows.values() if scope in {"All", p}
             or (scope == "Core" and p in {"P0", "P1"})]
    count = items.count("Verified")
    print(f"{scope}: {count}/{len(items)} ({count / len(items):.2%})")
