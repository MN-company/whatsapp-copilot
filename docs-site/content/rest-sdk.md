# REST gateway and SDKs

The native REST v1 gateway is a separately scoped interface. Use a dedicated managed integration token and your own HTTPS instance. Do not expose the token to frontend JavaScript or share it with another installation.

## Native endpoints

- GET /api/v1/status — connectivity and configured send capability.
- GET /api/v1/messages — recent messages for an exact authorized chat; not full history.
- POST /api/v1/messages — authorized text dispatch with a unique request ID.
- GET /api/v1/media — authenticated binary attachment download.
- POST /api/v1/media — authorized document upload and dispatch.
- GET /api/v1/webhooks/status — integration outbox status.
- GET /api/v1/usage — admitted request counts, not billing.
- GET /api/v1/openapi.json — the live OpenAPI 3.1 contract.

The endpoint must be enabled and the token must grant the required scope. Errors or unknown delivery states must not trigger automatic resends. Use the live OpenAPI schema instead of assuming request formats.

## SDK packages

Python wacopilot-bea-client 0.1.0a2, JavaScript @mnbrain/bea-client 0.1.0-alpha.2 and Rust bea-rest-client 0.1.0-alpha.2 are independent MIT-licensed alpha clients for REST v1. They do not include a hosted backend. Install from the [SDK source](https://github.com/MN-company/whatsapp-copilot/tree/main/sdk) and run the package tests. Registry availability and full live V17 compatibility have not been independently certified.

The SDK version is independent of the server version. Do not assume the SDK grants permissions that the native service has not authorized.
