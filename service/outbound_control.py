"""Persistent emergency stop shared by the gateway and the Go bridge."""
import os,time
from pathlib import Path
FLAG="outbound-paused"
def paused(state):
    try:
        (Path(state)/FLAG).stat()
        return True
    except FileNotFoundError:
        return False
    except OSError:
        return True
def status(state):
    return {"paused":paused(state),"scope":"new WhatsApp outbound writes and outbound calls",
            "in_flight_not_recalled":True}
def ensure(state):
    if paused(state):raise ValueError("Outbound paused by owner; no new write authorized")
def set_paused(state,value):
    if type(value) is not bool:raise ValueError("Explicit pause boolean required")
    root=Path(state)
    root.mkdir(mode=0o700,parents=True,exist_ok=True)
    flag=root/FLAG
    if value:
        try:fd=os.open(flag,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
        except FileExistsError:fd=None
        if fd is not None:
            try:os.write(fd,b"owner-paused\n");os.fsync(fd)
            finally:os.close(fd)
    else:
        flag.unlink(missing_ok=True)
    return status(root)
