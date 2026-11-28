"""Offline regression tests; never use the live WhatsApp session or Gemini API."""
import copy
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import threading
import time
import unittest
from datetime import datetime, timezone
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name == "deploy" else Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT / "vendor/whatsapp-mcp-server"))
sys.path.insert(0,str(ROOT / "service"))
sys.path.insert(0,str(ROOT))

from workspace import Workspace
from service import gemini, operator_media, reply_queue
from service.gemini_worker import process, source_signatures
from service.operator_api import init, save


def stamp(value):
    return datetime.fromtimestamp(value,timezone.utc).isoformat()


class MediaReliability(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.w=Workspace(self.temp.name,Path(self.temp.name)/"unused.db")
        init(self.w)
        self.now=time.time()
        self.policy=dict(id="fixture",chat_jid="fixture",mode="automatic",
                         confirmed_by_user=True,allow_freeform=True,activated_at=stamp(self.now-30))
        with self.w.db() as db:
            db.execute("INSERT INTO records VALUES(?,?,?,?)",("policy","fixture",json.dumps(self.policy),self.now))
        self.sent=[]
        self.captured=[]
        self.stop=threading.Event()
        # This class injects synthetic context without a bridge source DB.
        # Source identity/cache validation has separate real SQLite fixtures.
        version=patch.object(operator_media,"source_version",return_value=("fixture",True))
        version.start()
        self.addCleanup(version.stop)

    def context(self, messages):
        return {"messages":messages,"context_fingerprint":"fixture-fingerprint"}

    def m(self, mid, content, media_type="", offset=2):
        return dict(id=mid,content=content,media_type=media_type,is_from_me=False,timestamp=stamp(self.now-offset))

    def model(self,payload):
        self.captured.append(copy.deepcopy(payload["context"]))
        return dict(action="reply",message="Risposta di prova")

    def send(self,payload):
        self.sent.append(payload)
        return {"status":"sent","message_id":"fixture-out"}

    def run_process(self,context,model=None):
        return process(self.w,self.policy,self.send,self.stop,model=model or self.model,read_context=lambda *_:copy.deepcopy(context))

    def states(self):
        with self.w.db() as db:
            return dict(db.execute("SELECT mid,state FROM reply_queue").fetchall())

    def test_caption_voice_and_text_burst(self):
        save(self.w,"media:fixture",True)
        ctx=self.context([self.m("photo","Testo originale della foto","image",5),
                          self.m("voice","","audio",4),self.m("text","E il testo finale?",offset=2)])
        with patch.object(operator_media,"understand",side_effect=lambda jid,mid,**kwargs:"descrizione foto" if mid=="photo" else "trascrizione vocale") as media:
            self.run_process(ctx)
            self.run_process(ctx)
            self.assertEqual(media.call_count,2)
        self.assertEqual(len(self.sent),1)
        self.assertEqual(self.states(),{"photo":"covered","voice":"covered","text":"sent"})
        messages=self.captured[0]["messages"]
        self.assertEqual(messages[0]["content"],"Testo originale della foto")
        self.assertEqual(messages[0]["media_analysis"],"descrizione foto")
        self.assertEqual(messages[1]["media_analysis"],"trascrizione vocale")
        self.assertEqual(gemini._model_message(messages[0])["text"],"Testo originale della foto")
        self.assertEqual(gemini._model_message(messages[0])["media_analysis"],"descrizione foto")

    def test_no_media_inference_without_opt_in(self):
        ctx=self.context([self.m("photo","Caption","image")])
        with patch.object(operator_media,"understand") as media:
            self.run_process(ctx)
            media.assert_not_called()
        self.assertEqual(self.captured[0]["messages"][0]["content"],"Caption")
        self.assertEqual(self.captured[0]["messages"][0]["media_status"],"disabled")

    def test_generation_failure_retries_before_send_only(self):
        ctx=self.context([self.m("text","Ciao")])
        self.assertTrue(self.run_process(ctx,model=lambda _:(_ for _ in ()).throw(RuntimeError("temporary"))))
        self.assertEqual(self.states(),{"text":"queued"})
        self.run_process(ctx)
        self.run_process(ctx)
        self.assertEqual(len(self.sent),1)
        self.assertEqual(self.states(),{"text":"sent"})

    def test_media_failure_keeps_original_text(self):
        save(self.w,"media:fixture",True)
        ctx=self.context([self.m("photo","Caption originale","image",5),self.m("text","Domanda",offset=2)])
        with patch.object(operator_media,"understand",side_effect=ValueError("temporary")):
            self.run_process(ctx)
        self.assertEqual(self.states(),{"photo":"media_failed","text":"sent"})
        self.assertEqual(self.captured[0]["messages"][0]["content"],"Caption originale")
        self.assertEqual(self.captured[0]["messages"][0]["media_status"],"unavailable")

    def test_owner_reply_before_inference(self):
        save(self.w,"media:fixture",True)
        outgoing=self.m("owner","Rispondo io",offset=1)
        outgoing["is_from_me"]=True
        ctx=self.context([self.m("photo","Didascalia","image",5),outgoing])
        with patch.object(operator_media,"understand") as media:
            self.run_process(ctx)
            media.assert_not_called()
        self.assertEqual(self.states(),{"photo":"handled_outgoing"})
        self.assertEqual(self.sent,[])
        self.assertEqual(self.captured,[])

    def test_owner_reply_during_media_stops_generation(self):
        save(self.w,"media:fixture",True)
        ctx=self.context([self.m("photo","Caption","image")])
        def media(*args,**kwargs):
            outgoing=self.m("owner","Risposta dal telefono",offset=1)
            outgoing["is_from_me"]=True
            ctx["messages"].append(outgoing)
            ctx["context_fingerprint"]="changed"
            kwargs["checkpoint"]()
            self.fail("Media must stop")
        with patch.object(operator_media,"understand",side_effect=media):
            self.run_process(ctx)
        self.assertEqual(self.states(),{"photo":"handled_outgoing"})
        self.assertEqual(self.sent,[])
        self.assertEqual(self.captured,[])

    def test_owner_reply_between_two_incoming_messages(self):
        outgoing=self.m("owner","Risposta",offset=4)
        outgoing["is_from_me"]=True
        ctx=self.context([self.m("old","Vecchia foto","image",5),outgoing,self.m("new","Altra domanda",offset=2)])
        save(self.w,"media:fixture",True)
        with patch.object(operator_media,"understand") as media:
            self.run_process(ctx)
            media.assert_not_called()
        self.assertEqual(self.states(),{"old":"handled_outgoing","new":"sent"})
        self.assertEqual(len(self.sent),1)

    def test_mime_sniffing(self):
        self.assertEqual(operator_media.mime_for(Path("old.ogg"),"audio",b"\x00\x00\x00\x18ftypM4A"),"audio/mp4")
        self.assertEqual(operator_media.mime_for(Path("old.jpg"),"image",b"RIFF1234WEBP"),"image/webp")
        self.assertEqual(operator_media.mime_for(Path("old.ogg"),"audio",b"OggS"),"audio/ogg")

    def test_scheduler_detects_changed_text(self):
        with sqlite3.connect(self.w.messages) as db:
            db.execute("CREATE TABLE messages(id TEXT,chat_jid TEXT,timestamp TEXT,is_from_me INT,content TEXT,media_type TEXT)")
            db.execute("INSERT INTO messages VALUES(?,?,?,?,?,?)",("mid","fixture",stamp(self.now),0,"original","image"))
        first=source_signatures(self.w,["fixture"])
        with sqlite3.connect(self.w.messages) as db:
            db.execute("UPDATE messages SET content='caption recovered'")
        self.assertNotEqual(first,source_signatures(self.w,["fixture"]))



class WakeReliability(unittest.IsolatedAsyncioTestCase):
    async def test_database_write_wakes_scheduler(self):
        import asyncio
        from service.db_wake import DatabaseWake
        with tempfile.TemporaryDirectory() as root:
            db=Path(root)/"messages.db"
            db.touch()
            watcher=DatabaseWake(db)
            try:
                if watcher.fd is None:self.skipTest("inotify unavailable")
                started=time.monotonic()
                async def write():
                    await asyncio.sleep(.04)
                    db.write_bytes(b"fixture")
                task=asyncio.create_task(write())
                await watcher.wait(1.0)
                await task
                self.assertLess(time.monotonic()-started,.8)
                self.assertFalse(watcher.event.is_set())
            finally:watcher.close()


class DashboardSessionReliability(unittest.TestCase):
    def test_persistent_session_and_revocation(self):
        from service import dashboard_session as s
        key="fixture-"+"A"*40
        origin="https://console.example"
        with tempfile.TemporaryDirectory() as root, patch.dict("os.environ",{"DASHBOARD_ACCESS_TOKEN":key}):
            self.assertTrue(s.key_matches("Bearer "+key))
            self.assertFalse(s.key_matches("Bearer wrong"))
            token=s.issue(root,origin)
            self.assertTrue(s.valid(root,origin,token))
            self.assertFalse(s.valid(root,"https://other-console.example",token))
            with sqlite3.connect(Path(root)/"dashboard_sessions.sqlite3") as db:
                row=db.execute("SELECT digest,expires FROM sessions").fetchone()
                self.assertNotEqual(row[0],token)
                self.assertGreater(row[1],int(time.time())+s.TTL-10)
            with patch.dict("os.environ",{"DASHBOARD_ACCESS_TOKEN":"rotated-"+"B"*40}):
                self.assertFalse(s.valid(root,origin,token))
            new=s.issue(root,origin,token)
            self.assertFalse(s.valid(root,origin,token))
            s.revoke(root,origin,new)
            self.assertFalse(s.valid(root,origin,new))
    def test_cookie_endpoint_and_csrf(self):
        from starlette.applications import Starlette
        from starlette.routing import Route
        from starlette.testclient import TestClient
        from service.operator_api import endpoint
        from service.dashboard_session import COOKIE
        origin="https://console.example"
        key="fixture-"+"C"*40
        app=Starlette(routes=[Route("/operator",endpoint,methods=["POST","OPTIONS"])])
        with tempfile.TemporaryDirectory() as root, patch.dict("os.environ",{"DASHBOARD_ACCESS_TOKEN":key,"STATE_DIR":root}), patch("service.operator_api.ALLOWED_ORIGINS",frozenset({origin})):
            with TestClient(app,base_url=origin) as client:
                headers={"Origin":origin}
                def post(action,extra={}):
                    return client.post("/operator",json={"action":action},headers={**headers,**extra})
                self.assertEqual(post("session_status").status_code,401)
                self.assertEqual(post("session_login",{"Authorization":"Bearer wrong"}).status_code,401)
                response=post("session_login",{"Authorization":"Bearer "+key})
                self.assertEqual(response.status_code,200)
                cookie=response.headers["set-cookie"]
                for flag in ("HttpOnly","Secure","SameSite=strict","Max-Age=2592000","Path=/"):
                    self.assertIn(flag,cookie)
                self.assertIn(COOKIE,client.cookies)
                self.assertEqual(post("session_status").status_code,200)
                self.assertEqual(post("session_logout",{"Origin":"https://evil.invalid"}).status_code,403)
                self.assertEqual(post("session_status").status_code,200)
                self.assertEqual(post("session_logout").status_code,200)
                self.assertEqual(post("session_status").status_code,401)

if __name__=="__main__":
    unittest.main(verbosity=2)
