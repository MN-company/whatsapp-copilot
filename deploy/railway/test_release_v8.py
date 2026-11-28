"""Offline v8 regression gate. No real contacts or external actions."""
import asyncio,json,os,sqlite3,sys,tempfile,time,unittest,uuid
from pathlib import Path
from unittest.mock import patch,AsyncMock
ROOT=Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name=="deploy" else Path(__file__).resolve().parents[1]
sys.path[:0]=[str(ROOT/"vendor/whatsapp-mcp-server"),str(ROOT/"service"),str(ROOT)]
from service import app,compact_tools,native_tools,handoff,voice_manager,media_lookup,bridge_client
from workspace import Workspace
from types import SimpleNamespace
PHONE="100000001@s.whatsapp.net"
LID="200000001@lid"
class Release(unittest.IsolatedAsyncioTestCase):
    async def test_catalog_compact_and_boundaries(self):
        full=await app.tools()
        names={t["name"] for t in full}
        compact=compact_tools.compact_catalog(full)
        compact_names={t["name"] for t in compact}
        self.assertTrue({"tool_search","read_plan","poll_results","chat_settings_update","list_pending_actions","action_resolve","media_search"}<=names)
        self.assertTrue({t["name"] for t in full if not t.get("annotations",{}).get("readOnlyHint")}<=compact_names)
        self.assertTrue(names-compact_names<=compact_tools.READS)
        self.assertLess(len(compact),len(full))
        self.assertEqual(len(names),len(full))
        print("catalog_size",json.dumps({"full_tools":len(full),"compact_tools":len(compact),"full_bytes":compact_tools._bytes(full),"compact_bytes":compact_tools._bytes(compact)}),flush=True)
        self.assertEqual(compact_tools.search(full,"poll_results")["tools"][0]["name"],"poll_results")
        async def fake(body):
            name=body["params"]["name"]
            if name=="resolve_contact":return {"result":app.content({"ambiguous":False,"matches":[{"chat_jid":PHONE,"name":"fixture"}],"private_field":"fixture"})}
            self.assertEqual(body["params"]["arguments"]["chat_jid"],PHONE)
            return {"result":app.content([{"id":"m","content":"fixture","chat_jid":PHONE}])}
        dispatch=AsyncMock(side_effect=fake)
        with patch.object(app,"dispatch",dispatch):
            steps=[{"id":"person","tool":"resolve_contact","arguments":{"query":"fixture"},"fields":["matches"]},
                   {"id":"messages","tool":"extended_list_messages","arguments":{"chat_jid":{"from_step":"person","path":["matches",0,"chat_jid"]},"limit":1},"fields":["id"]}]
            result=await compact_tools.execute(app,steps,2000)
            self.assertEqual(dispatch.await_count,2);self.assertEqual(result["returned_steps"],2)
            self.assertTrue(result["results"][1]["ok"],result)
            self.assertNotIn("private_field",result["results"][0]["data"])
            self.assertNotIn("content",result["results"][1]["data"][0])
            with self.assertRaises(ValueError):
                await compact_tools.execute(app,steps+[{"id":"write","tool":"extended_send_message","arguments":{}}])
            self.assertEqual(dispatch.await_count,2)
            dispatch.side_effect=None;dispatch.return_value={"result":app.content({"ambiguous":True,"matches":[{"chat_jid":PHONE}]})}
            result=await compact_tools.execute(app,steps)
            self.assertFalse(result["results"][1]["ok"]);self.assertEqual(dispatch.await_count,3)
            dispatch.return_value={"result":app.content({"items":["x"*5000]})}
            result=await compact_tools.execute(app,[steps[0]|{"fields":[]}],2000)
            self.assertTrue(result["truncated"]);self.assertLessEqual(compact_tools._bytes(result),2000)
    async def test_native_journal_and_explicit_controls(self):
        with tempfile.TemporaryDirectory() as root:
            a=SimpleNamespace(STATE=Path(root),copilot=lambda:SimpleNamespace(canon=lambda j:j))
            request={"chat_jid":PHONE,"action":"mute","enabled":True,"duration":"1h","request_id":str(uuid.uuid4())}
            with patch.object(bridge_client,"post",return_value={"success":True}) as post:
                first=native_tools.call(a,"chat_settings_update",request)
                self.assertEqual(native_tools.call(a,"chat_settings_update",request),first)
                self.assertEqual(post.call_count,1)
                self.assertEqual(post.call_args.args,("/mute",{"chat_jid":PHONE,"mute":True,"duration":"1h"}))
                with self.assertRaises(ValueError):native_tools.call(a,"chat_settings_update",dict(request,enabled=False))
                self.assertEqual(native_tools.lookup(root,"native",request["request_id"])["status"],"recorded_result")
                post.side_effect=TimeoutError()
                request["request_id"]=str(uuid.uuid4())
                self.assertEqual(native_tools.call(a,"chat_settings_update",request)["status"],"unknown_no_retry")
                self.assertEqual(native_tools.call(a,"chat_settings_update",request)["status"],"unknown_no_retry")
                self.assertEqual(post.call_count,2)
    async def test_handoff_state(self):
        with tempfile.TemporaryDirectory() as root:
            with voice_manager.db(root) as c:
                c.execute("INSERT INTO calls(id,digest,recipient,objective,seconds,state,created,updated) VALUES(?,?,?,?,?,'connected',?,?)",("fixture","x",PHONE,"meeting",60,time.time(),time.time()));c.commit()
            self.assertTrue(voice_manager.record_proposal(root,"fixture",{"kind":"task_create","title":"fixture","details":"test"}))
            self.assertEqual(handoff.list_pending(root)["items"],[])
            voice_manager.update(root,"fixture","ended")
            row=handoff.list_pending(root)["items"][0]
            key=row["action_id"]
            self.assertFalse(row["executed"])
            with self.assertRaises(ValueError):handoff.resolve(root,"fixture",key,"pending","executed","external")
            self.assertEqual(handoff.resolve(root,"fixture",key,"pending","approved")["review_state"],"approved")
            with self.assertRaises(ValueError):handoff.resolve(root,"fixture",key,"approved","executed")
            with self.assertRaises(ValueError):handoff.resolve(root,"fixture",key,"approved","executed","actual-event-fixture")
            self.assertEqual(handoff.resolve(root,"fixture",key,"approved","processing")["review_state"],"processing")
            with self.assertRaises(ValueError):handoff.resolve(root,"fixture",key,"approved","processing")
            self.assertTrue(handoff.resolve(root,"fixture",key,"processing","executed","actual-event-fixture")["executed"])
            self.assertEqual(handoff.list_pending(root)["items"],[])
            self.assertEqual(voice_manager.get(root,"fixture")["proposed_actions"][0]["external_id"],"actual-event-fixture")
            self.assertEqual([x["new_state"] for x in handoff.history(root,"fixture",key)["items"]],["executed","processing","approved"])
            self.assertTrue(handoff.history(root,"fixture",key,limit=1)["has_more"])
    async def test_media_metadata_scope(self):
        with tempfile.TemporaryDirectory() as root:
            root=Path(root);messages=root/"messages.db"
            with sqlite3.connect(root/"whatsapp.db") as c:
                c.execute("CREATE TABLE whatsmeow_lid_map(lid TEXT,pn TEXT)")
                c.execute("INSERT INTO whatsmeow_lid_map VALUES(?,?)",(LID,PHONE))
            with sqlite3.connect(messages) as c:
                c.executescript("CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TEXT); CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TEXT,is_from_me INTEGER,media_type TEXT,filename TEXT,PRIMARY KEY(id,chat_jid));")
                c.executemany("INSERT INTO chats VALUES(?,?,?)",[(PHONE,"fixture","2026-01-01"),(LID,"alias","2026-01-01")])
                c.executemany("INSERT INTO messages VALUES(?,?,?,?,?,?,?,?)",[
                    ("file",PHONE,PHONE,"caption","2026-01-01",0,"document","report.pdf"),
                    ("text",PHONE,PHONE,"report.pdf","2026-01-02",0,"",""),
                    ("private",PHONE,PHONE,"report.pdf","2026-01-03",0,"image","report.pdf"),
                    ("private",LID,LID,"","2026-01-01",0,"view_once_image","")])
            w=Workspace(root,messages)
            result=media_lookup.search(w,query="report",chat_jid=PHONE,media_types=["document","image"])
            self.assertEqual([x["id"] for x in result["items"]],["file"])
            self.assertEqual(result["items"][0]["caption"],"caption")
if __name__=="__main__":unittest.main(verbosity=2)
