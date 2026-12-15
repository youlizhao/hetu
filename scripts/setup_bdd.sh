#!/usr/bin/env bash
# Takes biodivine-lib-bdd 0.5.27 from the Cargo cache (or downloads it from crates.io) and applies HeTu's OR / apply
# optimizations (hetu/src/biodivine-lib-bdd-0.5.27.patch). The patched library is placed
# in vendor/biodivine-lib-bdd, which Cargo.toml points to. Run once before `cargo build`.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION=0.5.27
DEST="${ROOT}/vendor/biodivine-lib-bdd"
PATCH="${ROOT}/hetu/src/biodivine-lib-bdd-${VERSION}.patch"

if [[ -f "${DEST}/.hetu-patched" ]]; then
  echo "biodivine-lib-bdd ${VERSION} (patched) already in ${DEST}"
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "${TMP}"' EXIT
CRATE="$(ls "${CARGO_HOME:-$HOME/.cargo}"/registry/cache/*/biodivine-lib-bdd-${VERSION}.crate 2>/dev/null | head -1 || true)"
if [[ -z "${CRATE}" ]]; then
  CRATE="${TMP}/biodivine-lib-bdd-${VERSION}.crate"
  curl -sSfL -o "${CRATE}" "https://crates.io/api/v1/crates/biodivine-lib-bdd/${VERSION}/download"
fi
tar xzf "${CRATE}" -C "${TMP}"

rm -rf "${DEST}"
mkdir -p "$(dirname "${DEST}")"
mv "${TMP}/biodivine-lib-bdd-${VERSION}" "${DEST}"
patch -s -d "${DEST}" -p1 < "${PATCH}"
touch "${DEST}/.hetu-patched"
echo "biodivine-lib-bdd ${VERSION} patched into ${DEST}"
