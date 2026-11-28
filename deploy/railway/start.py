import os
import time
from pathlib import Path

media_mode = os.environ.get("COPILOT_MEDIA_FIXTURES") == "1"
if media_mode:
    # This service exposes only the synthetic MCP media probe.
    os.execvp("python", ["python", "/app/railway/media_probe.py"])

if not os.path.ismount("/data"):
    raise SystemExit("Attach the persistent volume at /data")
gateway_token = os.environ.get("COPILOT_MCP_TOKEN", "")
bridge_token = os.environ.get("COPILOT_BRIDGE_TOKEN", "")
if min(len(gateway_token), len(bridge_token)) < 32 or gateway_token == bridge_token:
    raise SystemExit("Configure distinct MCP and bridge secrets of at least 32 characters")
for directory in (Path("/data/store"), Path("/data/state"), Path("/data/voice-auth")):
    directory.mkdir(mode=0o700, exist_ok=True)
    os.chown(directory, 10001, 10001)
while not Path("/data/state/paired").is_file():
    time.sleep(2)
os.environ.update(BRIDGE_TOKEN=gateway_token, API_KEY=bridge_token)
os.execvp("supervisord", ["supervisord", "-c", "/app/railway/supervisord.conf"])
