"""Check the maintained matrix and report only independently verified rows."""
from pathlib import Path
import re

matrix = Path(__file__).resolve().parents[1] / "docs/product/feature-parity.md"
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
