#!/usr/bin/env bash
# Detection only (no reachability or path tracing): HeTu and the PDFS / PBFS baselines.
# DATA_DIR=/data DATASETS=DCN THREADS=80 TIME_LIMIT=7200 scripts/run_all_failure.sh
set -euo pipefail
MODE=failure
DEFAULT_PROGRAMS='hetu pdfs pbfs'
source "$(dirname "${BASH_SOURCE[0]}")/lib/batch.sh"
run_batch --reach 0 --detect 1 --locate 0
