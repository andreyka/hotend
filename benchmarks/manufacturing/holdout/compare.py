"""Compare matched holdout cases. A missing slice is never a resource saving."""

import argparse
import json
import math
from pathlib import Path

from evaluate import HASH, HERE


def compare(before, after):
    cases = [c["id"] for c in json.loads((HERE / "cases.json").read_text())]
    for arm in (before, after):
        if arm["inputs"] != HASH or [row["id"] for row in arm["rows"]] != cases:
            raise ValueError("Input mismatch or missing case")
    pairs = []
    for a, b in zip(before["rows"], after["rows"], strict=True):
        if a["source_sha256"] != b["source_sha256"]:
            raise ValueError("Different source programs")
        if a["status"] == b["status"] == "sliced":
            pairs.append((a, b))
    stats = {"cases": len(cases), "paired": len(pairs)}
    for i, (label, report) in enumerate((("before", before), ("after", after))):
        rows = [r[i] for r in pairs]

        def total(source, scale=1):
            if not rows:
                return None
            values = [source(r) for r in rows]
            if any(v is None for v in values):
                return None
            if any(not math.isfinite(v) or v < 0 for v in values):
                raise ValueError("Invalid measurement")
            return round(math.fsum(values) * scale, 5)

        def path(row, key):
            return (row.get("toolpath") or {}).get(key)

        stats[label] = dict(
            sliced=sum(r["status"] == "sliced" for r in report["rows"]),
            grams=total(lambda r: r["grams"]),
            hours=total(lambda r: r["time_s"], 1 / 3600),
            support_mm=total(lambda r: r["material"].get("support_mm")),
            estimated_support_g=total(
                lambda r: (
                    r["grams"] * r["material"]["support_mm"] / r["material"]["total_mm"]
                    if r["material"].get("support_mm") is not None
                    else None
                )
            ),
            unsupported_islands=total(lambda r: path(r, "unsupported_islands")),
            contact_assessed=sum(
                path(r, "first_layer_contact_mm2") is not None for r in rows
            ),
            size_assessed=sum(path(r, "max_size_delta_mm") is not None for r in rows),
            size_warnings=sum("toolpath_dimensions" in r["warnings"] for r in rows),
            brim_warnings=sum("toolpath_brim_gap" in r["warnings"] for r in rows),
        )
    stats["changed_pose"] = [a["id"] for a, b in pairs if a["up"] != b["up"]]
    stats["contact_reduced_beyond_one_pixel"] = [
        a["id"]
        for a, b in pairs
        if (x := path(a, "first_layer_contact_mm2")) is not None
        and (y := path(b, "first_layer_contact_mm2")) is not None
        and x - y > 1 / 36 + 1e-9
    ]
    stats["new_warnings"] = {
        a["id"]: new
        for a, b in pairs
        if (
            new := sorted(
                set(b["warnings"]) - set(a["warnings"]) - {"orientation_compared"}
            )
        )
    }
    return stats


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("before", type=Path)
    p.add_argument("after", type=Path)
    args = p.parse_args()
    print(
        json.dumps(
            compare(
                json.loads(args.before.read_text()), json.loads(args.after.read_text())
            ),
            indent=2,
            allow_nan=False,
        )
    )
