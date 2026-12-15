#!/usr/bin/env python3
"""Generate independent owner credentials; never reuse production state."""
import argparse
import getpass
import hashlib
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
ENV = ROOT / "deploy/selfhost/.env"

def domain_valid(domain):
    return len(domain) <= 253 and "." in domain and all(
        re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label)
        for label in domain.split(".")
    )

def grant(now=None):
    code = secrets.token_urlsafe(32)
    return code, hashlib.sha256(code.encode()).hexdigest() + ":" + str(int(time.time() if now is None else now) + 3600)

def configuration(domain, api_key, setup_hash):
    if not domain_valid(domain):
        raise ValueError("Use a dedicated DNS hostname, without scheme or path")
    if api_key and not re.fullmatch(r"[A-Za-z0-9_-]+", api_key):
        raise ValueError("Invalid API key format")
    values = {
        "BEA_DOMAIN": domain,
        "DASHBOARD_ORIGIN": "https://" + domain,
        "V12_OPERATOR_TOKEN": secrets.token_urlsafe(48),
        "COPILOT_MCP_TOKEN": secrets.token_urlsafe(48),
        "WACOPILOT_OWNER_SETUP_SHA256": setup_hash,
        "V12_STATE_DIR": "/data/v12",
        "V12_REMOTE_INGRESS": "1",
        "V12_PORT": "8092",
        "V14_GUARDIAN_RECOVERY": "1",
        "V12_ENABLE_WRITES": "0",
        "V12_ENABLE_AUTOPILOT": "0",
        "V12_AUTO_ANSWER": "0",
        "V12_ENABLE_GEMINI": "1" if api_key else "0",
        "V15_BEA_MICRO_ENABLED": "0",
        "V15_BEA_MICRO_GATEWAY_BYPASS": "0",
        "V15_SYSTEM1_SHADOW": "0",
        "V15_BEA_CONTEXT_ENABLED": "0",
        "V17_MEMORY_RETROSPECTIVE_PROVIDER": "0",
        "V16_GEMINI_DECISIONS": "1" if api_key else "0",
        "V18_VAULT_KEY": secrets.token_hex(32),
        "WACOPILOT_PASSKEYS": "1",
        "V12_BACKUP_KEY": secrets.token_hex(32),
    }
    if api_key:
        values["GEMINI_API_KEY"] = api_key
        values.update({"V12_ENABLE_GEMINI_DRAFT":"1","V12_ENABLE_SEMANTIC":"1","V13_ENABLE_LEARNING":"1","V15_MEMORY_BACKFILL":"1","V15_MEMORY_GEMINI":"1","V15_MEMORY_DAILY_REQUESTS":"24"})
    return values

def write_new(path, values):
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    with os.fdopen(fd, "w") as file:
        file.writelines(f"{key}={value}\n" for key, value in values.items())

def image_valid(image):
    # Immutable registry digest only; no unqualified mutable tag or shell input.
    return isinstance(image, str) and re.fullmatch(r"[a-z0-9][a-z0-9./:_-]{2,250}@sha256:[0-9a-f]{64}", image) is not None

def source_revision():
    marker = ROOT / "SOURCE-REVISION"
    if marker.is_file():
        rev = marker.read_text().strip()
    else:
        rev = subprocess.check_output(["git","rev-parse","HEAD"],cwd=ROOT,text=True).strip()
    if not re.fullmatch(r"[0-9a-f]{40}",rev):
        raise ValueError("Invalid source revision")
    return rev

def verify_image(image):
    label = subprocess.check_output(["docker","image","inspect","--format",'{{ index .Config.Labels "org.opencontainers.image.revision" }}',image],text=True).strip()
    if label != source_revision():
        raise ValueError("Backend image and dashboard source revision do not match")

def compose_command(image=None):
    if image is None and ENV.is_file():
        image = next((line.split("=",1)[1].strip() for line in ENV.read_text().splitlines() if line.startswith("BEA_IMAGE=")), "")
    if image and not image_valid(image):
        raise ValueError("Invalid pinned OCI image reference")
    name = "compose.image.yaml" if image else "compose.yaml"
    return ["docker","compose","--env-file",str(ENV),"-f",str(ROOT/"deploy/selfhost"/name)]

def refresh_setup_grant(path, values):
    code, digest = grant()
    values = dict(values, WACOPILOT_OWNER_SETUP_SHA256=digest)
    fd, temp = tempfile.mkstemp(dir=path.parent, prefix=".setup-")
    try:
        with os.fdopen(fd,"w") as f:
            f.writelines(f"{k}={v}\n" for k,v in values.items())
            f.flush()
            os.fsync(f.fileno())
        os.replace(temp,path)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)
    return code

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["init", "install", "recovery-code", "setup-code", "doctor"])
    parser.add_argument("--domain")
    parser.add_argument("--image", help="Qualified backend image pinned by sha256 digest (optional)")
    args = parser.parse_args()
    if args.action == "doctor":
        if not ENV.is_file():
            parser.error("Run install first.")
        subprocess.run(compose_command()+["ps"], cwd=ROOT, check=True)
        return
    if args.action not in ("init", "install"):
        code, digest = grant()
        name = "WACOPILOT_OWNER_RECOVERY_SHA256" if args.action == "recovery-code" else "WACOPILOT_OWNER_SETUP_SHA256"
        print(f"Set {name}={digest} in your own service configuration and redeploy.")
        print("Private code (expires in one hour):", code)
        return
    if args.image and not image_valid(args.image):
        parser.error("Use a registry image pinned by sha256 digest.")
    if ENV.exists():
        parser.error("Configuration already exists; refusing to overwrite it.")
    domain = (args.domain or input("Dedicated DNS hostname: ")).strip().lower()
    if not domain_valid(domain):
        parser.error("Enter a valid DNS hostname.")
    if args.action == "install":
        subprocess.run(["docker","compose","version"],check=True)
    key = getpass.getpass("Gemini API key (optional, Enter to skip): ").strip()
    code, digest = grant()
    values = configuration(domain, key, digest)
    if args.image:
        values["BEA_IMAGE"] = args.image
    write_new(ENV, values)
    if args.action == "install":
        try:
            if args.image:
                subprocess.run(["docker","pull",args.image],cwd=ROOT,check=True)
                verify_image(args.image)
            else:
                subprocess.run(compose_command()+["build"],cwd=ROOT,check=True)
            code = refresh_setup_grant(ENV,values)
            subprocess.run(compose_command()+["up","-d","--no-build"],cwd=ROOT,check=True)
        except (subprocess.CalledProcessError,ValueError):
            print("Installation incomplete. Private configuration preserved. See the recovery instructions in docs/V15-SELFHOST.md.")
            raise SystemExit(1)
    print("Created private configuration:", ENV)
    print("Run/resume:", " ".join(compose_command()+["up","-d"]+([] if args.image else ["--build"])))
    print("First login (keep private, expires in one hour): https://" + domain + "/#setup=" + code)
    print("MCP URL: https://" + domain + "/mcp (token in private .env)")
    print("If the initial build exceeds one hour, issue a fresh setup-code.")

if __name__ == "__main__":
    main()
