#!/usr/bin/env bash
# Fetches TOBDD (github.com/guodong/tobdd, pinned commit) and the nlohmann/json single
# header into vendor/, then builds tobdd-cpp/build/tobdd-encoder. Needs git, CMake, a C++17
# compiler and network access on the first run.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOBDD_COMMIT=1c08759bb50664e3b0d5c02e3bd1e908d0d7f487
JSON_VERSION=v3.11.3
VENDOR="${ROOT}/vendor"

if [[ ! -f "${VENDOR}/tobdd/.hetu-commit" || $(cat "${VENDOR}/tobdd/.hetu-commit") != "${TOBDD_COMMIT}" ]]; then
  rm -rf "${VENDOR}/tobdd"
  git clone -q https://github.com/guodong/tobdd.git "${VENDOR}/tobdd"
  git -C "${VENDOR}/tobdd" checkout -q "${TOBDD_COMMIT}"
  echo "${TOBDD_COMMIT}" > "${VENDOR}/tobdd/.hetu-commit"
fi
if [[ ! -f "${VENDOR}/nlohmann/json.hpp" ]]; then
  mkdir -p "${VENDOR}/nlohmann"
  curl -sSfL -o "${VENDOR}/nlohmann/json.hpp.part" \
    "https://github.com/nlohmann/json/releases/download/${JSON_VERSION}/json.hpp"
  mv "${VENDOR}/nlohmann/json.hpp.part" "${VENDOR}/nlohmann/json.hpp"
fi
cmake -S "${ROOT}/tobdd-cpp" -B "${ROOT}/tobdd-cpp/build" -DCMAKE_BUILD_TYPE=Release > /dev/null
cmake --build "${ROOT}/tobdd-cpp/build" -- -j"$(nproc)" > /dev/null
echo "Built ${ROOT}/tobdd-cpp/build/tobdd-encoder"
