FROM rust:1.100.0-bookworm AS build
WORKDIR /src
COPY native/ ./
RUN cargo test --locked --release -- --nocapture && cargo build --locked --release
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates gosu ffmpeg && rm -rf /var/lib/apt/lists/* && useradd -u 10001 -U -M copilot && install -d -o copilot -g copilot -m 0700 /data/v12
COPY --from=build /src/target/release/wacopilot-native /usr/local/bin/wacopilot-native
COPY native/entrypoint.sh /usr/local/bin/native-entrypoint
RUN chmod 0755 /usr/local/bin/native-entrypoint
ENV V12_STATE_DIR=/data/v12 V12_ENABLE_WRITES=0 V12_PORT=8092
EXPOSE 8092
ENTRYPOINT ["/usr/local/bin/native-entrypoint"]
