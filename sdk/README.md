# Bea REST SDKs

Independent MIT-licensed alpha clients for the REST v1 API. These packages do not contain or connect to a shared server. They require your own compatible native installation and scoped integration key. The historic V11 backend is not compatible.

| Language | Package name | Alpha version |
| --- | --- | --- |
| Python | wacopilot-bea-client | 0.1.0a2 |
| Node.js | @mnbrain/bea-client | 0.1.0-alpha.2 |
| Rust | bea-rest-client | 0.1.0-alpha.2 |

Use each language's README and run its tests. The release workflows are manual and publish only the SDK directories, not a server image or user data. The presence of these files does not establish that a registry upload has succeeded.

Client implementation qualified in V15 RC before packaging metadata changes: Python 6 tests, JavaScript 5 tests, Rust 2 tests. Registry jobs must pass their own tests before upload. No automatic retries; reconcile uncertain sends.

Alpha.2 updates release metadata and documentation for the V16 Decision Engine candidate; client code and REST v1 contracts are unchanged from alpha.1. V17 end-to-end compatibility remains subject to deployment qualification. Registry availability must be verified independently.

V17 changes the private native implementation, not REST v1 request schemas. Alpha.2 remains the current SDK release; full V17 live compatibility is not yet asserted.
