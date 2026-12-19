"""Build or check the public data download without collecting anything from run directories."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import zipfile

ROOT = Path(__file__).parent / "public" / "benchmarks"
DOWNLOAD = ROOT / "hotend-benchmarks-2026-12-19.zip"
# Only reviewed public reports belong here. Do not glob or follow arbitrary links.
SOURCES = (
    "cad-bench-2026-12-19.json",
    "engineering-2026-12-19.json",
    "verification-2026-12-19.json",
    "workflows-2026-12-19.json",
    "manufacturing-2026-12-19.json",
    "cad-history-2026-12-19.json",
    "experiments-2026-12-19.json",
    "cad-bench-2026-12-18.json",
    "cad-bench-2026-12-17.json",
    "manufacturing-2026-12-17.json",
    "poses-0.1.4.jsonl",
    "poses-development.jsonl",
    "comparison.json",
    "latest.json",
    "latest-step/index.json",
    "results.json",
    "baseline-step/index.json",
    "cad-trial/comparisons.json",
    "camera-gauge-results.json",
    "phone-results.json",
)
GUIDE = """Hotend public benchmark data, 19 December 2026

Read the methods and limitations at https://hotend.dev/benchmarks/
Each data file is a copy of the public file under that URL, with the same relative path.
Verify file contents with sha256sum -c SHA256SUMS after extracting the archive.

Start with the seven reports dated 2026-12-19.
- cad-bench compares two fresh runs. These predate the final 0.1.6 changes.
- engineering and verification cover development checks, review and release testing.
- workflows covers recorded conversations, diagnostic retries and file validity.
- manufacturing covers placement, orientation, slicing and G-code interpretation.
- cad-history includes earlier runs and a separate repeatability test.
- experiments covers other API runs, review comparisons and targeted fit tests.

Several reports show the same runs for different comparisons. Do not add them together.
Replays use recorded replies. The results are local measurements without official ranking.
Measurements from simulated prints cannot establish the result of a physical print.

In the archive, latest.json and latest-step refer to the 0.1.2 release tests.
results.json and baseline-step refer to 0.1.1. The indexes describe model files
available on the website. The model binaries are separate downloads.
The JSONL files contain one placement record per line.
"""

def archive():
    output = io.BytesIO()
    checksums = []
    with zipfile.ZipFile(output, "w") as bundle:
        def write(name, data):
            # Fixed metadata and stored bytes make the archive reproducible.
            info = zipfile.ZipInfo(name, date_time=(2026, 12, 19, 0, 0, 0))
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            bundle.writestr(info, data)
            checksums.append(f"{hashlib.sha256(data).hexdigest()}  {name}\n")

        write("README.txt", GUIDE.encode())
        for name in SOURCES:
            path = ROOT / name
            if path.resolve() != ROOT.resolve() / name:
                raise ValueError(f"Unexpected path for {name}")
            data = path.read_bytes()
            for part in data.splitlines() if name.endswith(".jsonl") else [data]:
                json.loads(part)
            write(name, data)
        write("SHA256SUMS", "".join(checksums).encode())
    return output.getvalue()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data = archive()
    if args.check:
        if not DOWNLOAD.is_file() or DOWNLOAD.read_bytes() != data:
            raise SystemExit("Outdated benchmark download. Run node render-benchmarks.cjs")
    else:
        DOWNLOAD.write_bytes(data)
    print(f"{len(SOURCES)} public data files. SHA-256 {hashlib.sha256(data).hexdigest()}")
