#!/bin/bash
# Pin the transitive OCP interpolation dependency to the Build123D 0.10 ABI.
set -euo pipefail
repo="$(realpath "$1")"
python3 "$(dirname "$0")/prepare.py" "$repo" > /dev/null
sed 's/build123d==0.10.0$/build123d==0.10.0 ocp_gordon==0.1.18/' "$repo/images/agent/Dockerfile" |
    docker build -t ghcr.io/cad-bench/cad-bench-agent:harbor-v1 -f - "$repo/images/agent"
docker build -t ghcr.io/cad-bench/cad-bench-verifier:harbor-v1 -f "$repo/images/verifier.Dockerfile" "$repo"
docker run --rm --network none ghcr.io/cad-bench/cad-bench-verifier:harbor-v1 \
    python -c 'import build123d, sys; assert sys.version_info[:2] == (3, 11) and build123d.__version__ == "0.10.0"'
