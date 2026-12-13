# Bea JavaScript SDK (0.1.0-alpha.2)

Server-side Node.js 22+ client for the Bea REST Gateway. Install from this directory or use `npm pack` for a local tarball. Never bundle the bearer token into a browser application.

```js
import {BeaClient} from "@mnbrain/bea-client";
const client = new BeaClient(process.env.BEA_URL, process.env.BEA_TOKEN);
console.log(await client.status());
```

No automatic retries. MIT-licensed alpha. Requires a compatible self-hosted Bea V15 REST gateway; V11 is not compatible.

Alpha.2 updates release metadata and documentation for the V16 Decision Engine candidate; client code and REST v1 contracts are unchanged from alpha.1. V16 end-to-end compatibility remains subject to deployment qualification. Registry availability must be verified independently.
