"""Persistent owner-reviewed call proposals. No external actions are executed here."""
import json,re,time
from service import voice_manager
def init(c):
    c.execute("""CREATE TABLE IF NOT EXISTS proposal_reviews(
        call_id TEXT NOT NULL,digest TEXT NOT NULL,state TEXT NOT NULL,
        external_id TEXT,note TEXT,updated REAL NOT NULL,PRIMARY KEY(call_id,digest))""")
    c.execute("""CREATE TABLE IF NOT EXISTS proposal_review_events(
        seq INTEGER PRIMARY KEY AUTOINCREMENT,call_id TEXT NOT NULL,digest TEXT NOT NULL,
        old_state TEXT NOT NULL,new_state TEXT NOT NULL,at REAL NOT NULL,external_id_present INTEGER NOT NULL)""")
    c.execute("CREATE INDEX IF NOT EXISTS proposal_review_events_action ON proposal_review_events(call_id,digest,seq)")
def proposals(c,call_id):
    init(c)
    rows=c.execute("""SELECT p.digest,p.data,p.created,r.state,r.external_id,r.note,r.updated
        FROM call_proposals p LEFT JOIN proposal_reviews r
        ON p.call_id=r.call_id AND p.digest=r.digest WHERE p.call_id=? ORDER BY p.created LIMIT 8""",(call_id,)).fetchall()
    return [dict(json.loads(row[1]),action_id=row[0],call_id=call_id,
                 review_state=row[3] or "pending",external_id=row[4],review_note=row[5],
                 review_updated_at=row[6],executed=row[3]=="executed") for row in rows]
def list_pending(state,limit=30,offset=0):
    if type(limit) is not int or not 1<=limit<=100 or type(offset) is not int or not 0<=offset<=10000:raise ValueError("Invalid proposal page")
    with voice_manager.db(state) as c:
        init(c)
        rows=c.execute("""SELECT p.call_id,p.digest,p.data,p.created,r.state,r.external_id,r.note,r.updated
              FROM call_proposals p LEFT JOIN proposal_reviews r ON p.call_id=r.call_id AND p.digest=r.digest
              JOIN calls ON calls.id=p.call_id
              WHERE COALESCE(r.state,'pending') IN ('pending','approved','processing','unknown') AND calls.state NOT IN ('queued','initializing','dialing','ringing','connected')
              ORDER BY p.created DESC,p.call_id,p.digest LIMIT ? OFFSET ?""",(limit+1,offset)).fetchall()
        items=[dict(json.loads(row[2]),call_id=row[0],action_id=row[1],review_state=row[4] or "pending",
                    external_id=row[5],review_note=row[6],review_updated_at=row[7],executed=False) for row in rows[:limit]]
        return {"items":items,"has_more":len(rows)>limit,"next_offset":offset+limit if len(rows)>limit else None,"note":"Processing or unknown is not executable again; inspect external outcome. Owner authorization required."}
def resolve(state,call_id,action_id,expected_state,new_state,external_id="",note=""):
    if not re.fullmatch(r"[a-f0-9]{64}",action_id):raise ValueError("Invalid action ID")
    if not isinstance(external_id,str) or len(external_id)>300 or not isinstance(note,str) or len(note)>1000:raise ValueError("Invalid review evidence")
    allowed={"pending":{"approved","rejected"},"approved":{"processing","rejected"},"processing":{"executed","unknown","rejected"},"unknown":{"executed","rejected"}}
    if new_state=="executed" and not external_id.strip():raise ValueError("Actual external operation ID required")
    with voice_manager.db(state) as c:
        init(c);c.commit();c.execute("BEGIN IMMEDIATE")
        row=c.execute("SELECT state FROM calls WHERE id=?",(call_id,)).fetchone()
        if not row or row[0] in voice_manager.ACTIVE:raise ValueError("Call still active or unknown")
        p=next((x for x in proposals(c,call_id) if x["action_id"]==action_id),None)
        if not p:raise ValueError("Unknown call proposal")
        if new_state=="processing" and p["review_state"]=="processing":raise ValueError("Already claimed; inspect external outcome, never execute again")
        if p["review_state"]==new_state and (p["external_id"] or "")==external_id and (p["review_note"] or "")==note:return p
        if p["review_state"]!=expected_state or new_state not in allowed.get(expected_state,set()):raise ValueError("Proposal state changed or transition forbidden")
        now=time.time()
        c.execute("INSERT OR REPLACE INTO proposal_reviews VALUES(?,?,?,?,?,?)",(call_id,action_id,new_state,external_id,note,now))
        c.execute("INSERT INTO proposal_review_events(call_id,digest,old_state,new_state,at,external_id_present) VALUES(?,?,?,?,?,?)",(call_id,action_id,expected_state,new_state,now,int(bool(external_id))))
        c.commit()
        return next(x for x in proposals(c,call_id) if x["action_id"]==action_id)

def history(state,call_id,action_id,limit=30):
    if not isinstance(action_id,str) or not re.fullmatch(r"[a-f0-9]{64}",action_id) or type(limit) is not int or not 1<=limit<=100:raise ValueError("Invalid action history")
    with voice_manager.db(state) as c:
        init(c)
        rows=c.execute("SELECT seq,old_state,new_state,at,external_id_present FROM proposal_review_events WHERE call_id=? AND digest=? ORDER BY seq DESC LIMIT ?",(call_id,action_id,limit+1)).fetchall()
        return {"items":[dict(seq=r[0],old_state=r[1],new_state=r[2],at=r[3],external_id_present=bool(r[4])) for r in rows[:limit]],"has_more":len(rows)>limit,"note":"Only transitions recorded since the V11 audit migration."}
