#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
umask 077
command -v docker >/dev/null || { echo "Install Docker and Compose first."; exit 1; }
docker compose version >/dev/null
command -v openssl >/dev/null || { echo "OpenSSL is required to generate local keys."; exit 1; }
if [ ! -e .env ]; then
  operator_token=$(openssl rand -hex 32)
  mcp_token=$(openssl rand -hex 32)
  [ "${#operator_token}" -eq 64 ] && [ "${#mcp_token}" -eq 64 ] && [ "$operator_token" != "$mcp_token" ] || { echo "Credential generation failed."; exit 1; }
  (set -C; sed -e "s/^V12_OPERATOR_TOKEN=$/V12_OPERATOR_TOKEN=$operator_token/" -e "s/^COPILOT_MCP_TOKEN=$/COPILOT_MCP_TOKEN=$mcp_token/" .env.example > .env)
  unset operator_token mcp_token
  chmod 600 .env
  echo "Created .env with separate local credentials. Keep it private."
else
  echo "Existing .env preserved."
fi
docker compose config --quiet
docker compose up -d --build
echo "Open http://127.0.0.1:8092/ and pair your account. Operator token is in the local .env file."
echo "Read docs/INSTALL.md before enabling write or AI permissions."
