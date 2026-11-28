"""Linux SQLite WAL change notifications, with a timed compatibility fallback."""
import asyncio
import ctypes
import os
import struct
from pathlib import Path

class DatabaseWake:
    def __init__(self,path):
        self.event=asyncio.Event()
        self.loop=asyncio.get_running_loop()
        self.fd=None
        self.names={Path(path).name,Path(path).name+"-wal","whatsapp.db","whatsapp.db-wal"}
        try:
            libc=ctypes.CDLL(None,use_errno=True)
            init=libc.inotify_init1
            init.argtypes=[ctypes.c_int];init.restype=ctypes.c_int
            add=libc.inotify_add_watch
            add.argtypes=[ctypes.c_int,ctypes.c_char_p,ctypes.c_uint32];add.restype=ctypes.c_int
            fd=init(os.O_NONBLOCK|os.O_CLOEXEC)
            if fd<0:raise OSError("inotify unavailable")
            self.fd=fd
            # MODIFY, CLOSE_WRITE, MOVED_TO, CREATE, DELETE, queue overflow.
            if add(fd,os.fsencode(str(Path(path).resolve().parent)),0x0000038a)<0:raise OSError("watch unavailable")
            self.loop.add_reader(fd,self._read)
        except (OSError,AttributeError,NotImplementedError):
            self.close()
    def _read(self):
        try:
            while True:
                data=os.read(self.fd,65536)
                if not data:break
                offset=0
                while offset+16<=len(data):
                    wd,mask,cookie,size=struct.unpack_from("iIII",data,offset)
                    name=data[offset+16:offset+16+size].split(b"\0",1)[0].decode("utf-8","replace")
                    offset+=16+size
                    if name in self.names or mask&0x4000:self.event.set()
        except BlockingIOError:pass
        except OSError:
            self.event.set()
            self.close()
    def notify(self,*_):self.event.set()
    async def wait(self,seconds):
        # Old hosts retain at most the original polling delay.
        if self.fd is None:seconds=min(seconds,1.5)
        try:await asyncio.wait_for(self.event.wait(),max(.05,seconds))
        except asyncio.TimeoutError:pass
        finally:self.event.clear()
    def close(self):
        if self.fd is not None:
            self.loop.remove_reader(self.fd)
            os.close(self.fd);self.fd=None
