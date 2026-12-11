# Bea Python SDK (0.1.0a1)

Alpha client for the Bea REST Gateway. Requires Python 3.9+. No runtime dependencies.
Install from this directory using `python -m pip install .`. Keep the bearer token in a secret manager, not source code.

```python
import os
from bea_client import BeaClient
client = BeaClient(os.environ["BEA_URL"], os.environ["BEA_TOKEN"])
print(client.status())
```

All calls are scoped by the server key. No automatic retries of uncertain writes.
MIT-licensed alpha. Requires a compatible self-hosted Bea V15 REST gateway; the existing public V11 server does not provide this contract. Do not retry uncertain writes.
