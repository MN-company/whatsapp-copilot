#!/usr/bin/env bash
# Synthetic qualification only. No WhatsApp credentials, network dispatch or deploy.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
python3 -m py_compile sdk/python/bea_client.py scripts/manage_integrators.py
python3 scripts/benchmark_v17_decisions.py --self-test
python3 -m unittest discover -s tests -p test_integrators.py
python3 -m unittest discover -s tests -p test_v15_selfhost.py
python3 -m unittest discover -s tests -p test_v18_backup_pull.py
(cd sdk/python && python3 -m unittest -v test_client)
node --check sdk/javascript/bea-client.mjs
node --test sdk/javascript/test.mjs
node dashboard/build.mjs --check
node --test dashboard/tests/v18-contract.test.cjs
cargo test --locked --manifest-path sdk/rust/Cargo.toml
cd native
cargo test --locked
cargo test --locked --features cache-experiment,otel-metrics,heap-profile catalog_cache
cargo check --locked --features allocator-mimalloc
cargo check --locked --features allocator-jemalloc
RUSTFLAGS="--cfg tokio_unstable" cargo check --locked --features tokio-console
