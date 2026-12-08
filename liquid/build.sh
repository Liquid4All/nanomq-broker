#!/usr/bin/env bash
# Builds the broker (`nanomq`) and its CLI (`nanomq_cli`, for `sub` and `pub`) into liquid/build,
# and the publishers `simpub` and `micpub` with cargo.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

for tool in cmake ninja cargo; do
    command -v "$tool" >/dev/null || { echo "missing $tool; on a Mac: brew install cmake ninja rustup" >&2; exit 1; }
done

git submodule update --init --recursive

cmake -S . -B liquid/build -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DBUILD_NANOMQ_CLI=ON \
    -DENABLE_JWT=OFF \
    -DENABLE_SYSLOG=OFF
cmake --build liquid/build

cargo build --release --manifest-path liquid/Cargo.toml

echo "built liquid/build/nanomq/nanomq, liquid/build/nanomq_cli/nanomq_cli, liquid/target/release/{simpub,micpub}"
