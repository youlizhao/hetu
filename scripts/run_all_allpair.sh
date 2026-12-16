#!/usr/bin/env bash
# DATA_DIR=/data K_LIST=40,80 THREADS=80 scripts/run_all_allpair.sh
set -euo pipefail
MODE=allpair
DEFAULT_PROGRAMS='hetu hetu-wo-npbdd hetu-wo-npnet toponet-rust'
source "$(dirname "${BASH_SOURCE[0]}")/lib/batch.sh"
export HETU_REACH=1 HETU_DETECT=0 HETU_LOCATE=0
run_batch
