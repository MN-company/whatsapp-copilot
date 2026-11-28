"""Release gate: isolated fixtures, no credentials, no WhatsApp/Gemini calls."""
import contextlib
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from unittest.mock import patch

ROOT=Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name=="deploy" else Path(__file__).resolve().parents[1]
sys.path[:0]=[str(ROOT/"vendor/whatsapp-mcp-server"),str(ROOT/"service"),str(ROOT)]
from workspace import Workspace
from service import backup_restore, reply_decision, operator_media, reply_schedule, tool_contract, gemini, reply_queue
from service.context_selection import pending_questions

PHONE="100000001@s.whatsapp.net"
LID="200000001@lid"
OTHER="100000002@s.whatsapp.net"

class Release(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.state=self.root/"state"
        self.store=self.root/"store"
        self.state.mkdir();self.store.mkdir()
        self.messages=self.store/"messages.db"
        self.w=Workspace(self.state,self.messages)
        with sqlite3.connect(self.store/"whatsapp.db") as db:
            db.execute("CREATE TABLE whatsmeow_lid_map(lid TEXT,pn TEXT)")
            db.execute("INSERT INTO whatsmeow_lid_map VALUES(?,?)",(LID,PHONE))
        with sqlite3.connect(self.messages) as db:
            db.executescript("CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TEXT);"
                "CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TEXT,is_from_me INTEGER,media_type TEXT,file_sha256 BLOB,file_enc_sha256 BLOB,file_length INTEGER,PRIMARY KEY(id,chat_jid));")
            db.executemany("INSERT INTO chats VALUES(?,?,?)",[(PHONE,"fixture","2026-01-01"),(LID,"fixture alias","2026-01-01"),(OTHER,"other","2026-01-01")])
            db.executemany("INSERT INTO messages VALUES(?,?,?,?,?,?,?,?,?,?)",[
                ("m1",PHONE,PHONE,"original caption","2026-01-01",0,"image",b"A"*32,b"B"*32,42),
                ("m1",OTHER,OTHER,"other caption","2026-01-01",0,"image",b"C"*32,b"D"*32,42)])
        reply_queue.init(self.w)
    def test_backup_covers_voice_and_intentionally_excludes_sessions(self):
        for name in ("voice.sqlite3","dashboard_sessions.sqlite3","pending.db"):
            with sqlite3.connect(self.state/name) as db:
                db.execute("CREATE TABLE fixture(value TEXT)")
                db.execute("INSERT INTO fixture VALUES('synthetic')")
        with patch.dict(os.environ,{"SEMANTIC_INDEX_DIR":""}):
            saved=backup_restore.backup(self.state,self.store)
        self.assertIn("voice.sqlite3",saved["coverage"])
        self.assertIn("pending.db",saved["coverage"])
        self.assertNotIn("dashboard_sessions.sqlite3",saved["coverage"])
        self.assertFalse(saved["off_volume"])
        self.assertEqual(backup_restore.drill(saved["directory"])["status"],"passed")
        # A restore drill must refuse an existing destination.
        with self.assertRaises(ValueError):backup_restore.drill(saved["directory"],self.state)
        path=Path(saved["directory"])/"voice.sqlite3"
        path.write_bytes(b"tampered")
        with self.assertRaises(ValueError):backup_restore.drill(saved["directory"])
    def test_media_singleflight_and_edit_delete_privacy(self):
        calls=[]
        def infer(jid,mid,**kwargs):
            calls.append((jid,mid));time.sleep(.03);return "synthetic description"
        with patch.object(operator_media,"understand",side_effect=infer):
            with ThreadPoolExecutor(max_workers=4) as pool:
                results=list(pool.map(lambda _:operator_media.cached_understand(self.w,PHONE,"m1"),range(4)))
            self.assertEqual(results,["synthetic description"]*4)
            self.assertEqual(len(calls),1)
            self.assertEqual(operator_media.cached_analysis(self.w,PHONE,"m1"),"synthetic description")
            with sqlite3.connect(self.messages) as db:
                db.execute("UPDATE messages SET content='edited' WHERE chat_jid=? AND id='m1'",(PHONE,))
            self.assertIsNone(operator_media.cached_analysis(self.w,PHONE,"m1"))
            operator_media.cached_understand(self.w,PHONE,"m1")
            self.assertEqual(len(calls),2)
            with sqlite3.connect(self.messages) as db:
                db.execute("INSERT INTO messages VALUES(?,?,?,?,?,?,?,?,?,?)",("m1",LID,LID,"","2026-01-01",0,"view_once_image",None,None,0))
            self.assertIsNone(operator_media.cached_analysis(self.w,PHONE,"m1"))
            with self.assertRaises(ValueError):operator_media.cached_understand(self.w,PHONE,"m1")
            self.assertEqual(len(calls),2)
            self.assertIsNone(operator_media.cached_analysis(self.w,OTHER,"m1"))
            with sqlite3.connect(self.messages) as db:db.execute("DELETE FROM messages WHERE chat_jid IN (?,?)",(PHONE,LID))
            self.assertIsNone(operator_media.cached_analysis(self.w,PHONE,"m1"))
    def test_media_changed_while_processing(self):
        def infer(*args,**kwargs):
            with sqlite3.connect(self.messages) as db:
                db.execute("UPDATE messages SET file_sha256=? WHERE chat_jid=?",(b"E"*32,PHONE))
            return "obsolete"
        with patch.object(operator_media,"understand",side_effect=infer):
            with self.assertRaises(ValueError):operator_media.cached_understand(self.w,PHONE,"m1")
        self.assertIsNone(operator_media.cached_analysis(self.w,PHONE,"m1"))
    def test_durable_ticket_and_lane_capacity(self):
        reply_schedule.init(self.w)
        first=reply_schedule.schedule(self.w,{PHONE:1})[PHONE]
        self.assertEqual(reply_schedule.load(self.w)[PHONE],first)
        second=reply_schedule.schedule(self.w,{PHONE:2})[PHONE]
        self.assertFalse(reply_schedule.acknowledge(self.w,first))
        self.assertEqual(reply_schedule.load(self.w)[PHONE],second)
        self.assertTrue(reply_schedule.acknowledge(self.w,second))
        self.assertEqual(reply_schedule.load(self.w),{})
        self.assertFalse(reply_schedule.admit(["media"],2,"media"))
        self.assertTrue(reply_schedule.admit(["media"],2,"text"))
        self.assertFalse(reply_schedule.admit([],2,"media",True))
        self.assertFalse(reply_schedule.admit(["text","media"],2,"text"))
    def test_decision_validation(self):
        policy={"allow_freeform":True}
        ctx={"messages":[{"content":"Ciao","is_from_me":False}],"expressive":False}
        self.assertEqual(reply_decision.validate({"action":"no_reply","message":""},policy,ctx)["action"],"no_reply")
        self.assertEqual(reply_decision.validate({"action":"reply","message":"👍","format":"reaction"},policy,ctx)["action"],"blocked")
        self.assertEqual(reply_decision.validate({"action":"reply","message":"unexpected"},{"allow_freeform":False,"approved_replies":["ok"]},ctx)["action"],"blocked")
        with self.assertRaises(ValueError):reply_decision.validate({"action":"blocked","message":"outgoing"},policy,ctx)
        with self.assertRaises(ValueError):reply_decision.validate({"action":"invented","message":"outgoing"},policy,ctx)
        ctx["messages"][0]["content"]="Non scrivermi più!"
        self.assertEqual(reply_decision.validate({"action":"reply","message":"Ciao"},policy,ctx)["reason"],"contact_opt_out")
        with patch.object(gemini,"generate",side_effect=AssertionError("model called for opt-out")):
            self.assertEqual(gemini.analyze({"policy":policy,"context":ctx})["action"],"ask_user")
        self.assertEqual(pending_questions([{"content":None,"id":"m"}]),[])
    def test_structured_model_contract(self):
        ctx={"messages":[{"content":"ok","is_from_me":False}],"expressive":False}
        with patch.object(gemini,"generate",return_value={"draft":json.dumps({"action":"no_reply","message":"","format":"text","reason":"not_needed"})}) as generate:
            self.assertEqual(gemini.analyze({"policy":{"allow_freeform":True},"context":ctx})["action"],"no_reply")
            self.assertEqual(generate.call_args.kwargs["schema"],reply_decision.SCHEMA)
        err=tool_contract.error(ValueError("Conversation changed"),"send_reply")
        self.assertEqual(err["code"],"CONTEXT_STALE")
        self.assertFalse(err["retry_safe"])
        self.assertNotIn("secret",tool_contract.error(RuntimeError("secret"),"start_call")["error"])

if __name__=="__main__":
    unittest.main(verbosity=2)
