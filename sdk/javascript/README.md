# Bea JavaScript SDK (0.1.0-alpha.1)

Server-side Node.js 22+ client for the Bea REST Gateway. Install from this directory or use `npm pack` for a local tarball. Never bundle the bearer token into a browser application.

```js
import {BeaClient} from "./bea-client.mjs";
const client = new BeaClient(process.env.BEA_URL, process.env.BEA_TOKEN);
console.log(await client.status());
```

No automatic retries. Private evaluation distribution; public npm publication is intentionally disabled until the owner approves distribution terms and the server contract passes.
