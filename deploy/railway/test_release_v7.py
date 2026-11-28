"""Offline owner MCP and voice capability boundary tests. No real sends or calls."""
import asyncio,json,os,sqlite3,sys,tempfile,time,unittest,uuid,threading
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
from pathlib import Path
from datetime import datetime,timezone,timedelta
from urllib.parse import urlparse,parse_qs
from unittest.mock import patch,AsyncMock
ROOT=Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name=="deploy" else Path(__file__).resolve().parents[1]
sys.path[:0]=[str(ROOT/"vendor/whatsapp-mcp-server"),str(ROOT/"service"),str(ROOT)]
from service import extended,tool_registry,shared_memory,voice_scope,voice_manager,google_calendar_read as google
from service import app
from workspace import Workspace
PHONE="100000001@s.whatsapp.net"
OTHER="100000002@s.whatsapp.net"
def when(hours):return (datetime.now(timezone.utc)+timedelta(hours=hours)).isoformat()

class Boundaries(unittest.IsolatedAsyncioTestCase):
    async def test_owner_catalog_and_adapter(self):
        names={t["name"] for t in await app.tools()}
        all_ext={t["name"] for t in extended.catalog()}
        self.assertTrue(all_ext-tool_registry.HIDDEN_ALIASES<=names)
        self.assertFalse(names&tool_registry.HIDDEN_ALIASES)
        for t in extended.catalog():
            self.assertTrue(app.essential_tool(t["name"]))
        for n in ("extended_create_poll","extended_send_reaction","extended_manage_group","extended_edit_message","extended_delete_message","extended_send_file","extended_send_audio_message","extended_manage_newsletter"):
            self.assertIn(n,names)
        self.assertTrue({"copilot_save","memory_retrieve","memory_history","google_calendar_connect","google_calendar_status","start_call"}<=names)
        self.assertTrue(app.essential_tool("get_chat"))
        self.assertEqual(tool_registry.normalize("extended_download_media",{"message_id":"x"}),("download_media",{"message_id":"x"}))
        # Verify the actual installed vendor catalog can be loaded in isolation.
        # Docker build has no mounted WhatsApp DB. The bypass is fixture-only.
        with patch.dict(os.environ,{"WA_SKIP_DB_CHECK":"1"}):
            try:
                native=await extended.worker({"method":"list"})
                self.assertIsInstance(native,list)
                self.assertTrue({n.removeprefix("extended_") for n in all_ext}<={t["name"] for t in native})
            finally:await extended.shutdown()

    async def test_extended_writes_journal(self):
        with tempfile.TemporaryDirectory() as root:
            state=Path(root);(state/"uploads").mkdir();file=state/"uploads"/"fixture.ogg";file.write_bytes(b"fixture")
            examples={
              "send_message":{"recipient":PHONE,"message":"fixture"},
              "send_file":{"recipient":PHONE,"media_path":str(file)},
              "send_audio_message":{"recipient":PHONE,"media_path":str(file)},
              "manage_nickname":{"action":"set","jid":PHONE,"nickname":"fixture"},
              "send_reaction":{"chat_jid":PHONE,"message_id":"m","emoji":"👍"},
              "edit_message":{"chat_jid":PHONE,"message_id":"m","new_content":"fixture"},
              "delete_message":{"chat_jid":PHONE,"message_id":"m"},
              "mark_read":{"chat_jid":PHONE,"message_ids":["m"]},
              "manage_group":{"action":"create","name":"fixture","participants":[PHONE]},
              "create_poll":{"chat_jid":PHONE,"question":"fixture","options":["A","B"]},
              "request_history":{"chat_jid":PHONE,"oldest_msg_id":"m","oldest_msg_timestamp":1000},
              "set_presence":{"presence":"available"},
              "subscribe_presence":{"jid":PHONE},
              "manage_blocklist":{"action":"block","jid":PHONE},
              "manage_newsletter":{"action":"follow","jid":"123@newsletter"},
            }
            declared={t["name"].removeprefix("extended_") for t in extended.catalog() if not t["annotations"]["readOnlyHint"]}
            self.assertEqual(set(examples),declared)
            async def simulated(req):
                if req["arguments"].get("media_path"):
                    p=Path(req["arguments"]["media_path"])
                    self.assertTrue(p.is_relative_to("/tmp"));self.assertEqual(p.read_bytes(),b"fixture")
                self.assertNotIn("request_id",req["arguments"])
                return {"content":[{"type":"text","text":json.dumps({"success":True,"message_id":"fixture"})}]}
            with patch.object(extended,"STATE",state),patch.object(extended,"worker",side_effect=simulated) as worker:
                for name,args in examples.items():
                    req=dict(args,request_id=str(uuid.uuid4()))
                    first=await extended.call("extended_"+name,req)
                    again=await extended.call("extended_"+name,req)
                    self.assertEqual(first,again)
                self.assertEqual(worker.call_count,len(examples))
                req=dict(examples["create_poll"],request_id=str(uuid.uuid4()))
                worker.side_effect=RuntimeError("fixture transport lost")
                with self.assertRaises(RuntimeError):await extended.call("extended_create_poll",req)
                count=worker.call_count
                unknown=await extended.call("extended_create_poll",req)
                self.assertTrue(unknown["isError"]);self.assertEqual(worker.call_count,count)

    async def test_native_write_transport(self):
        requests=[]
        class Fixture(BaseHTTPRequestHandler):
            def log_message(self,*args):pass
            def do_POST(self):
                payload=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                requests.append((self.path,self.headers.get("X-Request-ID"),self.headers.get("X-API-Key"),payload))
                body=json.dumps({"success":True,"message_id":"fixture","timestamp":1000,"recipient":PHONE}).encode()
                self.send_response(200);self.send_header("Content-Type","application/json");self.send_header("Content-Length",str(len(body)));self.end_headers();self.wfile.write(body)
        server=ThreadingHTTPServer(("127.0.0.1",0),Fixture)
        thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
        try:
            with tempfile.TemporaryDirectory() as root,patch.object(extended,"STATE",Path(root)),patch.dict(os.environ,{"WA_SKIP_DB_CHECK":"1","BRIDGE_URL":f"http://127.0.0.1:{server.server_port}/api","COPILOT_BRIDGE_TOKEN":"fixture-bridge-token"}):
                try:
                    cases=[("extended_create_poll",{"chat_jid":PHONE,"question":"fixture","options":["A","B"]},"/api/poll/create"),("extended_send_reaction",{"chat_jid":PHONE,"message_id":"m","emoji":"👍"},"/api/reaction"),("extended_send_message",{"recipient":PHONE,"message":"fixture"},"/api/extended/send")]
                    for name,args,path in cases:
                        req=dict(args,request_id=str(uuid.uuid4()))
                        first=await extended.call(name,req)
                        self.assertFalse(first.get("isError"),first)
                        self.assertEqual(await extended.call(name,req),first)
                        self.assertEqual(requests[-1][:3],(path,req["request_id"],"fixture-bridge-token"))
                    self.assertEqual(len(requests),len(cases))
                finally:await extended.shutdown()
        finally:
            await asyncio.to_thread(server.shutdown);server.server_close();thread.join(timeout=2)

    async def test_memory_scope_and_handoff(self):
        with tempfile.TemporaryDirectory() as root:
            w=Workspace(root,Path(root)/"messages.db")
            with sqlite3.connect(w.messages) as db:
                db.executescript("CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TEXT); CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TEXT,is_from_me INTEGER,media_type TEXT,PRIMARY KEY(id,chat_jid));")
                db.executemany("INSERT INTO chats VALUES(?,?,?)",[(PHONE,"fixture",when(-1)),(OTHER,"other",when(-1))])
                db.execute("INSERT INTO messages VALUES(?,?,?,?,?,?,?)",("m",PHONE,PHONE,"Original fact",when(-1),0,""))
            data={"text":"Original fact","chat_jid":PHONE,"confirmed_by_user":True,"shareable":True,"allowed_chat_jids":[PHONE],"source_message_id":"m","memory_key":"fixture"}
            saved=shared_memory.save_record(w,"memory",data)
            self.assertEqual(shared_memory.records(w,PHONE,share_only=True)[0]["text"],"Original fact")
            self.assertEqual(shared_memory.records(w,OTHER,share_only=True),[])
            shared_memory.save_record(w,"memory",{"text":"private","chat_jid":PHONE,"confirmed_by_user":True})
            self.assertEqual(len(shared_memory.records(w,PHONE,share_only=True)),1)
            with sqlite3.connect(w.messages) as db:db.execute("UPDATE messages SET content='edited'")
            self.assertEqual(shared_memory.records(w,PHONE,share_only=True),[])
            with self.assertRaises(ValueError):shared_memory.save_record(w,"memory",{"text":"unconfirmed"})
            scope=voice_scope.validate({"facts":[{"label":"fixture","text":"read only","source":"ChatGPT owner instruction","expires_at":when(1)}],"shared_memory":True})
            snap=voice_scope.prepare(root,w,PHONE,scope)
            self.assertEqual(snap["facts"][0]["text"],"read only");self.assertEqual(snap["memory"],[])
            with self.assertRaises(ValueError):voice_scope.validate({"tools":["send_reply"]})
            with voice_manager.db(root) as db:
                db.execute("INSERT INTO calls(id,digest,recipient,objective,seconds,state,created,updated) VALUES(?,?,?,?,?,'connected',?,?)",("fixture-call","x",PHONE,"meeting",60,time.time(),time.time()));db.commit()
            proposal={"kind":"calendar_create","title":"fixture","details":"agreed","start":when(1),"end":when(2),"participants":["fixture"]}
            self.assertTrue(voice_manager.record_proposal(root,"fixture-call",proposal))
            self.assertFalse(voice_manager.record_proposal(root,"fixture-call",proposal))
            result=voice_manager.get(root,"fixture-call")
            self.assertEqual(len(result["proposed_actions"]),1)
            self.assertFalse(result["proposed_actions"][0]["executed"])
            self.assertTrue(result["proposed_actions"][0]["requires_owner_authorization"])

    async def test_google_consent_scope_and_freebusy(self):
        with tempfile.TemporaryDirectory() as root,patch.dict(os.environ,{"GOOGLE_OAUTH_CLIENT_ID":"fixture-id","GOOGLE_OAUTH_CLIENT_SECRET":"fixture-secret","GOOGLE_OAUTH_REDIRECT_URI":"https://copilot.example/oauth/google/callback"}):
            self.assertFalse(google.status(root)["connected"])
            result=google.begin(root)
            q=parse_qs(urlparse(result["authorization_url"]).query)
            self.assertEqual(q["scope"],[google.SCOPE]);self.assertEqual(q["code_challenge_method"],["S256"])
            self.assertNotIn("fixture-secret",result["authorization_url"])
            with patch.object(google,"_post",return_value={"scope":google.SCOPE,"refresh_token":"fixture-refresh"}):
                google.finish(root,q["state"][0],"fixture-code")
                with self.assertRaises(ValueError):google.finish(root,q["state"][0],"fixture-code")
            self.assertTrue(google.status(root)["connected"])
            scope={"calendar_ids":["A","B"],"start":when(1),"end":when(5)}
            busy={"calendars":{"A":{"busy":[{"start":when(2),"end":when(3)}]},"B":{"busy":[]}}}
            with patch.object(google,"access",return_value="fixture-access"),patch.object(google,"_post",return_value=busy):
                free=google.available_intervals(root,scope)
                self.assertEqual(len(free["common_free"]),2);self.assertEqual(free["status"],"verified_snapshot")
                self.assertNotIn("fixture-access",json.dumps(free))
                busy["calendars"]["B"]={"errors":[{"reason":"notFound"}],"busy":[]}
                with self.assertRaises(ValueError):google.available_intervals(root,scope)
            google.disconnect(root);self.assertFalse(google.status(root)["connected"])

if __name__=="__main__":unittest.main(verbosity=2)
