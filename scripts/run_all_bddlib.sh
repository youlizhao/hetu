#!/usr/bin/env bash
# FIB encoding only, four BDD back ends. Use PROGRAMS='hetu hetu-wo-npbdd' for a Rust-only comparison.
set -euo pipefail
MODE=bddlib
DEFAULT_PROGRAMS='hetu hetu-wo-npbdd rustbdd-java tobdd'
source "$(dirname "${BASH_SOURCE[0]}")/lib/batch.sh"
run_batch --encode-only --reach 1 --detect 0 --locate 0
