"""Transactional source changes and per-chat revisions. No network or message logs."""
import contextlib
import os
import select
import sqlite3
import time
from pathlib import Path

VERSION='1'
FEED='copilot_source_changes'
VERSIONS='copilot_chat_versions'

def install(path):
    path=Path(path).resolve()
    if not path.is_file():return False
    with contextlib.closing(sqlite3.connect(path,timeout=5)) as c:
        tables={r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        if not {'messages','chats'}<=tables:return False
        previous=None
        if 'copilot_source_meta' in tables:previous=c.execute("SELECT value FROM copilot_source_meta WHERE name='active'").fetchone()
        statements=[
            f'CREATE TABLE IF NOT EXISTS {FEED}(seq INTEGER PRIMARY KEY AUTOINCREMENT,chat_jid TEXT NOT NULL,message_id TEXT,operation TEXT NOT NULL,observed_at REAL NOT NULL)',
            f'CREATE TABLE IF NOT EXISTS {VERSIONS}(chat_jid TEXT PRIMARY KEY,revision INTEGER NOT NULL)',
            'CREATE TABLE IF NOT EXISTS copilot_source_meta(name TEXT PRIMARY KEY,value TEXT NOT NULL)',
            "INSERT OR IGNORE INTO copilot_source_meta VALUES('version','1')",
            "INSERT OR IGNORE INTO copilot_source_meta VALUES('generation',lower(hex(randomblob(16))))",
            "INSERT OR REPLACE INTO copilot_source_meta VALUES('active','1')",
            f'INSERT OR IGNORE INTO {VERSIONS} SELECT jid,1 FROM chats',
        ]
        if previous and previous[0]!='1':statements.append("UPDATE copilot_source_meta SET value=lower(hex(randomblob(16))) WHERE name='generation'")
        for table in ('messages','chats','message_attention','chat_read_state','contact_nicknames'):
            if table not in tables:continue
            column='jid' if table in ('chats','contact_nicknames') else 'chat_jid'
            for action,reference in [('INSERT','NEW'),('UPDATE','NEW'),('DELETE','OLD')]:
                operation=('message_delete' if action=='DELETE' else 'message_upsert') if table=='messages' else 'metadata'
                mid=f'{reference}.id' if table=='messages' else 'NULL'
                extra=''
                if action=='UPDATE':
                    extra=f'''INSERT INTO {VERSIONS} SELECT OLD.{column},1 WHERE OLD.{column} IS NOT NEW.{column} ON CONFLICT(chat_jid) DO UPDATE SET revision=revision+1;'''
                    if table=='messages':
                        extra+=f'''INSERT INTO {FEED}(chat_jid,message_id,operation,observed_at) SELECT OLD.chat_jid,OLD.id,'message_delete',(julianday('now')-2440587.5)*86400.0 WHERE OLD.chat_jid IS NOT NEW.chat_jid OR OLD.id IS NOT NEW.id;'''
                statements.append(f'''CREATE TRIGGER IF NOT EXISTS copilot_feed_{table}_{action.lower()} AFTER {action} ON {table} BEGIN
                    INSERT INTO {FEED}(chat_jid,message_id,operation,observed_at) VALUES({reference}.{column},{mid},'{operation}',(julianday('now')-2440587.5)*86400.0);
                    INSERT INTO {VERSIONS} VALUES({reference}.{column},1) ON CONFLICT(chat_jid) DO UPDATE SET revision=revision+1;
                    {extra}
                END''')
        # DDL and trigger installation are atomic. Existing data is not rewritten.
        c.executescript('BEGIN IMMEDIATE;\n'+';\n'.join(statements)+';\nCOMMIT;')
    return True

def available(c):
    if not c.execute("SELECT 1 FROM sqlite_master WHERE name='copilot_source_meta'").fetchone():return False
    row=c.execute("SELECT value FROM copilot_source_meta WHERE name='active'").fetchone()
    return bool(row and row[0]=='1')

def head(c):
    return c.execute(f'SELECT COALESCE(MAX(seq),0) FROM {FEED}').fetchone()[0]

class Watcher:
    """macOS vnode events wake indexing, with a timer fallback and bounded stop."""
    def __init__(self,path):
        self.path=Path(path).resolve();self.queue=None;self.files={}
        if hasattr(select,'kqueue'):
            try:self.queue=select.kqueue();self._arm()
            except OSError:self.close()
    def _arm(self):
        if self.queue is None:return
        for p in (self.path.parent,self.path,Path(str(self.path)+'-wal')):
            if p in self.files:continue
            fd=None
            try:
                fd=os.open(p,os.O_RDONLY);flags=select.KQ_NOTE_WRITE|select.KQ_NOTE_EXTEND|select.KQ_NOTE_DELETE|select.KQ_NOTE_RENAME
                self.queue.control([select.kevent(fd,filter=select.KQ_FILTER_VNODE,flags=select.KQ_EV_ADD|select.KQ_EV_CLEAR,fflags=flags)],0,0)
                self.files[p]=fd
            except OSError:
                if fd is not None:
                    with contextlib.suppress(OSError):os.close(fd)
    @property
    def mode(self):return 'kqueue' if self.queue is not None else 'timer_fallback'
    def wait(self,stop,timeout=15):
        if self.queue is None:return stop.wait(min(timeout,2))
        deadline=time.monotonic()+timeout
        while not stop.is_set() and time.monotonic()<deadline:
            try:
                self._arm();events=self.queue.control(None,16,min(1,max(0,deadline-time.monotonic())))
                if events:
                    for event in events:
                        if event.fflags & (select.KQ_NOTE_DELETE|select.KQ_NOTE_RENAME):
                            for p,fd in list(self.files.items()):
                                if fd==event.ident:
                                    os.close(fd);self.files.pop(p)
                    self._arm();return True
            except OSError:self.close();return stop.wait(min(timeout,2))
        return False
    def close(self):
        for fd in self.files.values():
            with contextlib.suppress(OSError):os.close(fd)
        self.files.clear()
        if self.queue is not None:
            with contextlib.suppress(OSError):self.queue.close()
            self.queue=None
