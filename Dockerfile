# syntax=docker/dockerfile:1
ARG PYTHON_VERSION=3.15.2
FROM golang:1.26-bookworm AS bridge
WORKDIR /src
COPY vendor/whatsapp-bridge/go.mod vendor/whatsapp-bridge/go.sum ./
RUN go mod download
COPY vendor/whatsapp-bridge/ ./
RUN CGO_ENABLED=1 go test ./internal/api -run '^TestOutboundPauseMiddleware$' && CGO_ENABLED=1 go test . && CGO_ENABLED=1 go build -buildvcs=false -trimpath -ldflags="-s -w" -o /bridge .

# Voice dependency pinned to reviewed upstream revision; no authentication during build.
FROM node:24-bookworm AS voice
WORKDIR /opt/voice-bridge
RUN git clone --no-checkout https://github.com/kdhaka94/whatsapp-call-bridge.git . && git checkout --detach 50de780947fc541e2e3a5ef761ef2fc5a1928af0
COPY voice/instrument-upstream.mjs /tmp/instrument-upstream.mjs
RUN node /tmp/instrument-upstream.mjs && grep -q 'PTHREAD_POOL_SIZE = 4;' src/vendor/baileys-caller/src/wasm-engine.mts && grep -q 'native_probe_ok' src/vendor/baileys-caller/src/wasm-engine.mts && grep -q 'wasm_reused' src/vendor/baileys-caller/src/wasm-engine.mts
RUN npm ci && npm --prefix src/vendor/baileys-caller ci && npm run build:all && npm prune --omit=dev
RUN test -s dist/vendor/baileys-caller/assets/wasm/whatsapp.wasm
# Synthetic speech fixtures generated in build stage only, never install TTS in runtime.
RUN apt-get update && apt-get install -y --no-install-recommends espeak && espeak -v it -s 175 -w /tmp/probe-1.wav 'Dimmi il colore del cielo.' && espeak -v it -s 175 -w /tmp/probe-2.wav 'Dimmi un numero da uno a nove.' && rm -rf /var/lib/apt/lists/*
FROM python:${PYTHON_VERSION}-slim-bookworm
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates supervisor ffmpeg libstdc++6 && rm -rf /var/lib/apt/lists/* && useradd -u 10001 -M copilot
COPY deploy/requirements.lock /tmp/requirements.lock
RUN sed -E '/^(faster-whisper|ctranslate2|onnxruntime|av|numpy|tokenizers|huggingface_hub|hf-xet)==/Id' /tmp/requirements.lock > /tmp/essential.lock && pip install --no-cache-dir --only-binary=:all: -r /tmp/essential.lock && pip check
COPY --from=bridge /bridge /app/bridge
COPY --from=voice /usr/local/bin/node /usr/local/bin/node
COPY --from=voice /opt/voice-bridge/dist /opt/voice-bridge/dist
COPY --from=voice /opt/voice-bridge/node_modules /opt/voice-bridge/node_modules
COPY --from=voice /opt/voice-bridge/package.json /opt/voice-bridge/package.json
COPY --from=voice /opt/voice-bridge/LICENSE /opt/voice-bridge/LICENSE
COPY voice/ /app/voice/
COPY --from=voice /tmp/probe-1.wav /tmp/probe-2.wav /app/voice/
COPY dashboard/index.html dashboard/dashboard.js /tmp/voice-dashboard/
RUN node --check /tmp/voice-dashboard/dashboard.js && node /app/voice/test-dialogue.mjs && node /app/voice/test-read-snapshot.mjs && node --max-semi-space-size=4 --liftoff-only --no-wasm-tier-up --wasm-lazy-compilation /app/voice/worker.mjs --selftest && rm -rf /tmp/voice-dashboard
COPY service/ /app/service/
COPY vendor/whatsapp-mcp-server/ /app/vendor/whatsapp-mcp-server/
COPY vendor/extended-mcp-server/ /app/vendor/extended-mcp-server/
COPY deploy/railway/ /app/railway/
RUN mkdir -p /app/vendor/whatsapp-bridge && ln -s /data/store /app/vendor/whatsapp-bridge/store
ENV COPILOT_BENCH_RELEASE=realtime-v5 VOICE_AGENT_ENABLED=false GEMINI_LIVE_MODEL=gemini-3.8-live VOICE_AUTH_DIR=/data/voice-auth PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 STATE_DIR=/data/state COPILOT_ESSENTIAL=1 REQUIRE_EXISTING_SESSION=true API_BIND_HOST=127.0.0.1 BRIDGE_URL=http://127.0.0.1:8080/api
# Fail the build before any release if syntax, dependency or offline regression fails.
RUN python --version && python -m compileall -q /app/service /app/vendor/whatsapp-mcp-server /app/railway && STATE_DIR=/tmp/copilot-build-test python /app/railway/test_reliability.py && STATE_DIR=/tmp/copilot-build-test GEMINI_API_KEY=fixture python -c "import asyncio; from service import mcp_gateway; tools=asyncio.run(mcp_gateway.legacy.tools()); assert {'download_media','interpret_media','send_reply','extended_create_poll','extended_send_reaction','memory_retrieve','google_calendar_status','system_diagnostics','voice_diagnostics','voice_preflight','start_call','call_status','end_call','call_result','list_calls','voice_settings'} <= {t['name'] for t in tools}" && STATE_DIR=/tmp/copilot-build-test python /app/railway/test_voice.py && STATE_DIR=/tmp/copilot-build-test python /app/railway/test_benchmark.py && STATE_DIR=/tmp/copilot-build-test python /app/railway/test_read_fast.py && STATE_DIR=/tmp/copilot-build-test python /app/railway/test_release_v6.py && STATE_DIR=/tmp/copilot-build-test GEMINI_API_KEY=fixture COPILOT_BRIDGE_TOKEN=fixture-bridge-token python /app/railway/test_release_v7.py && STATE_DIR=/tmp/copilot-build-test GEMINI_API_KEY=fixture COPILOT_BRIDGE_TOKEN=fixture-bridge-token python /app/railway/test_release_v8.py && STATE_DIR=/tmp/copilot-build-test python /app/railway/test_backend_v11.py && rm -rf /tmp/copilot-build-test
CMD ["python","/app/railway/start.py"]

# Realtime v4: release WASM buffer with inferred Node ArrayBuffer type.
