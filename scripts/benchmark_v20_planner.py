#!/usr/bin/env python3
"""Synthetic SQLite planner benchmark; no account data. Timings are machine-specific."""
import json, sqlite3, statistics, time
c = sqlite3.connect(":memory:")
c.execute("CREATE TABLE records(kind TEXT NOT NULL,id TEXT NOT NULL,chat TEXT NOT NULL,payload TEXT NOT NULL,updated_ms INTEGER NOT NULL,PRIMARY KEY(kind,id))")
c.execute("CREATE INDEX records_chat ON records(kind,chat,updated_ms DESC)")
c.executemany("INSERT INTO records VALUES (?,?,?,?,?)", (("work", str(i), "fixture", json.dumps({"project_id":str(i%2000),"state":"open" if i%4 else "done"}), i) for i in range(60000)))
query = "SELECT id,chat,payload,updated_ms FROM records WHERE kind='work' AND json_valid(payload) AND json_extract(payload,'$.project_id')=? AND json_extract(payload,'$.state') IN ('open','waiting','snoozed','proposed') ORDER BY id LIMIT 65"
check = "SELECT COUNT(*) AS n FROM records INDEXED BY v20_invalid_work WHERE kind='work' AND NOT json_valid(payload)"
def measure(guard=False):
    values=[]; samples=[]
    for i in range(80):
        start=time.perf_counter()
        if guard: assert c.execute(check).fetchone()[0]==0
        values.append(c.execute(query,(str(1+i*3),)).fetchall())
        samples.append((time.perf_counter()-start)*1000)
    return values, {"p50_ms":statistics.median(samples),"p95_ms":sorted(samples)[75]}
before, old=measure()
c.execute("CREATE INDEX v20_work_project_active ON records(json_extract(payload,'$.project_id'),id) WHERE kind='work' AND json_valid(payload) AND json_extract(payload,'$.state') IN ('open','waiting','snoozed','proposed')")
c.execute("CREATE INDEX v20_invalid_work ON records(id) WHERE kind='work' AND NOT json_valid(payload)")
after, new=measure(True)
assert before==after
assert any("v20_work_project_active" in row[3] for row in c.execute("EXPLAIN QUERY PLAN "+query,("1",)))
c.execute("INSERT INTO records VALUES('work','bad','fixture','invalid json',0)")
assert c.execute(check).fetchone()[0]==1
print(json.dumps({"synthetic":True,"records":60000,"samples":80,"before":old,"after_with_validation":new,"results_identical":True,"malformed_detected":True}))
