# Bea REST SDKs

Independent MIT-licensed alpha clients for the REST v1 API. These packages do not contain or connect to a shared server. They require your own compatible native installation and scoped integration key.

| Language | Package name | Alpha version |
| --- | --- | --- |
| Python | wacopilot-bea-client | 0.1.0a2 |
| Node.js | @mnbrain/bea-client | 0.1.0-alpha.2 |
| Rust | bea-rest-client | 0.1.0-alpha.2 |

Use each language's README and run its tests. The release workflows are manual and publish only the SDK directories, not a server image or user data. The presence of these files does not establish that a registry upload has succeeded.

The client contract is REST v1. SDK versions are independent of the Bea server version. These alpha packages require a compatible, self-hosted REST v1 gateway and a scoped integration key. Full live V18 compatibility and registry availability must be verified independently. No automatic retries of uncertain sends. See the [REST and SDK guide](https://whatsapp-copilot-docs.vercel.app/docs/rest-sdk/) and the live /api/v1/openapi.json.

For V18 local declarative extensions see [commands](commands/README.md).
