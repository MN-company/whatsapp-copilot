#!/usr/bin/env bash
# Synthetic qualification only. No WhatsApp credentials, network dispatch or deploy.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
mode="${1:-all}"
case "$mode" in all|contracts|native) ;; *) echo "Invalid qualification mode: $mode" >&2; exit 2;; esac
if [[ "$mode" != native ]]; then
python3 -m py_compile sdk/python/bea_client.py scripts/manage_integrators.py
python3 scripts/benchmark_v17_decisions.py --self-test
python3 scripts/benchmark_v20_planner.py
python3 -m unittest discover -s tests -p test_integrators.py
python3 -m unittest discover -s tests -p test_v15_selfhost.py
python3 -m unittest discover -s tests -p test_v18_backup_pull.py
(cd sdk/python && python3 -m unittest -v test_client)
node --check sdk/javascript/bea-client.mjs
node --test sdk/javascript/test.mjs
node dashboard/build.mjs --check
echo "BEA_QUALIFICATION stage=dashboard_legacy_contract"
node dashboard/tests/v14-contract.test.cjs
echo "BEA_QUALIFICATION stage=dashboard_v18"
node --test dashboard/tests/v18-contract.test.cjs
echo "BEA_QUALIFICATION stage=dashboard_v20"
node --test dashboard/tests/v20-contract.test.cjs dashboard/tests/voice-contract.test.cjs
echo "BEA_QUALIFICATION stage=contracts_complete synthetic_only=true"
fi
if [[ "$mode" != contracts ]]; then
cargo test --locked --manifest-path sdk/rust/Cargo.toml
cd native
echo "BEA_QUALIFICATION stage=dependency_resolution"
cargo tree --locked -e normal -d
cargo tree --locked -e features -i whatsapp-rust
echo "BEA_QUALIFICATION stage=native"
cargo test --locked
cargo test --locked --features cache-experiment,otel-metrics,heap-profile catalog_cache
cargo check --locked --features allocator-mimalloc
cargo check --locked --features allocator-jemalloc
RUSTFLAGS="--cfg tokio_unstable" cargo check --locked --features tokio-console

echo "BEA_QUALIFICATION stage=native_complete synthetic_only=true"
fi
echo "BEA_QUALIFICATION mode=$mode stage=complete synthetic_only=true"
