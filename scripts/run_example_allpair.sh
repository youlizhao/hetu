#!/usr/bin/env bash
# Builds and runs the four Rust programs on the bundled fattree4 sample.
# All programs must report the same reachable / unreachable counts.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${OUTPUT_DIR:-${ROOT}/results}/example"
DATA="${ROOT}/datasets"

"${ROOT}/scripts/setup_bdd.sh"
cargo build --release --manifest-path "${ROOT}/Cargo.toml"

rm -rf "${OUT}"
mkdir -p "${OUT}"
declare -A BIN=(
  [hetu]="${ROOT}/target/release/hetu"
  [hetu-wo-npbdd]="${ROOT}/target/release/hetu-wo-npbdd"
  [hetu-wo-npnet]="${ROOT}/target/release/hetu-wo-npnet"
  [toponet-rust]="${ROOT}/target/release/toponet-rust"
)
results=()
for prog in hetu hetu-wo-npbdd hetu-wo-npnet toponet-rust; do
  line=$("${BIN[$prog]}" --data-dir "${DATA}" --dataset fattree4 --output "${OUT}" | grep '^Reachable')
  printf '%-14s %s\n' "${prog}" "${line}"
  results+=("${line}")
done
if [[ $(printf '%s\n' "${results[@]}" | sort -u | wc -l) -ne 1 ]]; then
  echo "MISMATCH: the programs disagree" >&2
  exit 1
fi
echo "OK: all programs agree."

echo "CSV files in ${OUT}"
