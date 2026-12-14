# syntax=docker/dockerfile:1
FROM rust:1.100.0-bookworm AS build
# Native Opus PCM codec requires libopus headers at link time.
RUN apt-get update && apt-get install -y --no-install-recommends libopus-dev libssl-dev libsqlite3-dev pkg-config cmake clang ca-certificates curl && rm -rf /var/lib/apt/lists/*
WORKDIR /src
ENV CARGO_TARGET_DIR=/src/target
COPY native/ ./
# V17 runtime excludes optional local training checkpoint.
# Portable build: no original Railway service ID or service-owned caches.
RUN cargo test --locked --release -- --nocapture && \
    cargo build --locked --release && \
    /src/target/release/wacopilot-native document-sandbox-test && \
    /src/target/release/wacopilot-native document-qualification-test && \
    cargo check --locked --release --features otel-metrics && \
    install -D -m 0755 /src/target/release/wacopilot-native /out/wacopilot-native

FROM debian:trixie-slim AS runtime
RUN apt-get update && apt-get upgrade -y --no-install-recommends && apt-get install -y --no-install-recommends ca-certificates gosu ffmpeg libopus0 libssl3t64 && rm -rf /var/lib/apt/lists/* && useradd -u 10001 -U -M copilot && install -d -o copilot -g copilot -m 0700 /data/v12
COPY --from=build /out/wacopilot-native /usr/local/bin/wacopilot-native
COPY native/entrypoint.sh /usr/local/bin/native-entrypoint
RUN chmod 0755 /usr/local/bin/native-entrypoint
# Exercise the exact final runtime libraries and unprivileged user, with no network.
RUN --network=none gosu copilot /usr/local/bin/wacopilot-native document-sandbox-test && \
    gosu copilot /usr/local/bin/wacopilot-native document-qualification-test && \
    gosu copilot /usr/local/bin/wacopilot-native media-sandbox-test && \
    gosu copilot /usr/local/bin/wacopilot-native media-qualification-test
ENV V12_STATE_DIR=/data/v12 V12_ENABLE_WRITES=0 V12_PORT=8092
EXPOSE 8092
ENTRYPOINT ["/usr/local/bin/native-entrypoint"]

# Scan the assembled runtime filesystem (no account volume or credentials).
FROM aquasec/trivy:0.77.0@sha256:6c905f47039ccead7e05e9c452b9a880e02d5a410d7eb6b70fa71fd9f7f54a36 AS security_scan
COPY --from=runtime / /scan-root/
RUN trivy rootfs --scanners vuln --pkg-types os --severity HIGH,CRITICAL --exit-code 0 --no-progress /scan-root && \
    trivy rootfs --scanners vuln --pkg-types os --severity HIGH,CRITICAL --ignore-unfixed --exit-code 1 --no-progress /scan-root && \
    printf '%s\n' 'Trivy 0.77.0: no fixable HIGH/CRITICAL OS findings at build time' >/security-gate

FROM runtime AS final
COPY --from=security_scan /security-gate /usr/local/share/wacopilot/security-gate
