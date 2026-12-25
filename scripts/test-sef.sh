#!/usr/bin/env bash
# The South Eastern Freeway in data/sef is what build.py makes of the published data (spec 030).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
python3 -I data/sef/build.py --check
