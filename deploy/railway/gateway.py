import os

import uvicorn

uvicorn.run(
    "service.mcp_gateway:app",
    host="0.0.0.0",
    port=int(os.environ.get("PORT", "8090")),
    access_log=False,
)
