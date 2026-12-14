# Bea JavaScript SDK (0.1.0-alpha.2)

Server-side Node.js 22+ client for the Bea REST Gateway. Install from this directory or use `npm pack` for a local tarball. Never bundle the bearer token into a browser application.

```js
import {BeaClient} from "@mnbrain/bea-client";
const client = new BeaClient(process.env.BEA_URL, process.env.BEA_TOKEN);
console.log(await client.status());
```

No automatic retries. MIT-licensed alpha. Requires a compatible self-hosted Bea V17 REST v1 gateway.

SDK versions are independent of the server release. Verify live V17 compatibility and registry availability independently. See the [REST and SDK guide](https://whatsapp-copilot-docs.vercel.app/docs/rest-sdk/).
