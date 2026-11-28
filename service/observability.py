"""Privacy-preserving latency statistics. No message bodies, numbers or JIDs."""
from __future__ import annotations
import contextlib
import sqlite3
import threading
import time
from pathlib import Path


@contextlib.contextmanager
def _db(root):
    p = Path(root)
    p.mkdir(parents=True, exist_ok=True, mode=0o700)
    c = sqlite3.connect(p / 'performance.db', timeout=3)
    try:
        with c:
            c.execute('CREATE TABLE IF NOT EXISTS samples (id INTEGER PRIMARY KEY, at REAL NOT NULL, stage TEXT NOT NULL, duration_ms REAL NOT NULL, status TEXT NOT NULL)')
            c.execute('CREATE INDEX IF NOT EXISTS perf_stage_at ON samples(stage, id DESC)')
            yield c
    finally:
        c.close()


def record(root, stage, started, status='ok'):
    """Best effort: observability never blocks a message or reveals its content."""
    try:
        if stage not in {'mcp','recipient','prepare','send','total','search','context','autoreply'}:
            return
        elapsed = max(0.0, (time.perf_counter() - started) * 1000)
        with _db(root) as c:
            c.execute('INSERT INTO samples(at,stage,duration_ms,status) VALUES (?,?,?,?)', (time.time(), stage, elapsed, status if status in {'ok','error','sent','stale','dispatching','unknown_no_retry','failed_no_retry'} else 'other'))
            c.execute('DELETE FROM samples WHERE id < (SELECT COALESCE(MAX(id),0)-3000 FROM samples)')
    except (OSError, sqlite3.Error):
        pass


def report(root, limit=300):
    """Aggregates only; deliberately does not return recipients or message text."""
    if type(limit) is not int or not 1 <= limit <= 1000:
        raise ValueError('Invalid sample limit')
    with _db(root) as c:
        samples = c.execute('SELECT stage,duration_ms,status FROM samples ORDER BY id DESC LIMIT ?', (limit,)).fetchall()
    by_stage = {}
    for stage, ms, status in samples:
        bucket = by_stage.setdefault(stage, {'times': [], 'errors': 0})
        bucket['times'].append(ms)
        bucket['errors'] += status in ('error', 'unknown_no_retry', 'failed_no_retry')
    def pct(values, fraction):
        if not values: return None
        ordered = sorted(values)
        return round(ordered[min(len(ordered)-1, max(0, int((len(ordered)-1)*fraction + .5)))], 1)
    return {'sample_window': len(samples), 'unit': 'milliseconds', 'stages': {k: {'count':len(v['times']), 'p50_ms':pct(v['times'],.5),'p95_ms':pct(v['times'],.95), 'max_ms':round(max(v['times']),1),'errors':v['errors']} for k,v in by_stage.items()}, 'privacy':'No recipient identifiers, message text or attachments are logged.'}


_LOG_LOCK=threading.Lock()
_LOG_MAX_BYTES=1_000_000

def event(root, component, stage, started=None, status='ok', correlation_id=None):
    """Fixed metadata only. Never accepts arguments, exception text or identities."""
    import json, os, uuid
    from datetime import datetime, timezone
    allowed={'gateway','bridge','worker','transport'}
    if component not in allowed or stage not in {'discovery','call','sync','connected','disconnected','reconnect','wake','health','extended_worker','context','native_snapshot'}:
        return
    row={'timestamp':datetime.now(timezone.utc).isoformat(),'elapsed_ms':round(max(0,(time.perf_counter()-started)*1000),2) if started else 0,
         'correlation_id':correlation_id or uuid.uuid4().hex,'component':component,'stage':stage,
         'status':status if status in {'ok','error','stale','unknown','requested'} else 'error'}
    try:
        path=Path(root)/'diagnostics.jsonl'
        with _LOG_LOCK:
            if path.exists() and path.stat().st_size>=_LOG_MAX_BYTES:
                os.replace(path,path.with_suffix(".jsonl.1"))
            fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_APPEND,0o600)
            with os.fdopen(fd,'a') as f:f.write(json.dumps(row)+'\n')
    except OSError:pass
