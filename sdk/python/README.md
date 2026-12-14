# Bea Python SDK (0.1.0a2)

Alpha client for the Bea REST Gateway. Requires Python 3.9+. No runtime dependencies.
Install from this directory using `python -m pip install .`. Keep the bearer token in a secret manager, not source code.

```python
import os
from bea_client import BeaClient
client = BeaClient(os.environ["BEA_URL"], os.environ["BEA_TOKEN"])
print(client.status())
```

All calls are scoped by the server key. No automatic retries of uncertain writes.
MIT-licensed alpha. Requires a compatible self-hosted Bea V17 REST v1 gateway. Do not retry uncertain writes.

SDK versions are independent of the server release. Verify live V17 compatibility and registry availability independently. See the [REST and SDK guide](https://whatsapp-copilot-docs.vercel.app/docs/rest-sdk/).
