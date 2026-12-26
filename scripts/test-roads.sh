#!/usr/bin/env bash
# The roads in data/ are what each build.py makes of the published data (specs 030, 031 and 038).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
python3 -B -I data/sef/build.py --check
python3 -B -I data/adelaide/build.py --check
