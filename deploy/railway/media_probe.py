"""Read-only MCP fixture server with no WhatsApp credentials or bridge."""

import base64
import os
from pathlib import Path

import uvicorn
from mcp.server.fastmcp import FastMCP
from mcp.server.transport_security import TransportSecuritySettings
from mcp.types import AudioContent, ImageContent
from starlette.requests import Request
from starlette.responses import JSONResponse

fixtures = Path(__file__).with_name("fixtures")
public_host = os.environ.get("RAILWAY_PUBLIC_DOMAIN")
allowed_hosts = ["localhost:*", "127.0.0.1:*"]
if public_host:
    allowed_hosts.extend((public_host, f"{public_host}:*"))
server = FastMCP(
    "WhatsApp media compatibility probe",
    stateless_http=True,
    json_response=True,
    transport_security=TransportSecuritySettings(
        enable_dns_rebinding_protection=True,
        allowed_hosts=allowed_hosts,
        allowed_origins=[f"https://{public_host}"] if public_host else [],
    ),
)


@server.tool()
def sample_voice() -> AudioContent:
    """Return a short prerecorded synthetic Italian voice message."""
    audio = base64.b64encode((fixtures / "voice.ogg").read_bytes()).decode("ascii")
    return AudioContent(type="audio", mimeType="audio/ogg", data=audio)


@server.tool()
def sample_image() -> ImageContent:
    """Return a synthetic image for checking model visibility."""
    image = base64.b64encode((fixtures / "image.png").read_bytes()).decode("ascii")
    return ImageContent(type="image", mimeType="image/png", data=image)


@server.custom_route("/healthz", methods=["GET"])
async def health(request: Request):
    return JSONResponse({"status": "alive", "mode": "synthetic"})


uvicorn.run(server.streamable_http_app(), host="0.0.0.0", port=int(os.environ.get("PORT", "8090")))
