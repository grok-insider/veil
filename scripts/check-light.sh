#!/usr/bin/env bash
set -euo pipefail

if (( $# == 0 )); then
    set -- cargo test --locked --workspace --no-fail-fast
fi

exec flock --close --wait 3600 "${XDG_RUNTIME_DIR:?}/veil-check-light.lock" \
    systemd-run --user --scope --quiet --collect --expand-environment=no \
    --property=CPUQuota=100% --property=CPUWeight=10 -- \
    nice -n 12 env CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 \
    OMP_THREAD_LIMIT=1 OPENBLAS_NUM_THREADS=1 "$@"
