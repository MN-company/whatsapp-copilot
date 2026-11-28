"""Exact parity tests for optimized canonical reads. All rows are synthetic."""
import os
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
ROOT=Path(__file__).resolve().parents[2] if Path(__file__).resolve().parents[1].name=="deploy" else Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"vendor/whatsapp-mcp-server"));sys.path.insert(0,str(ROOT/"service"));sys.path.insert(0,str(ROOT))
from service.read_store import ReadStore,FIELDS
from service import read_fast
import aliasdb

class CanonicalReads(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root=Path(self.temp.name);self.path=root/"messages.db"
        self.phone="391111111111@s.whatsapp.net";self.lid="10101@lid"
        self.other="392222222222@s.whatsapp.net";self.group="100000@g.us"
        with sqlite3.connect(root/"whatsapp.db") as c:
            c.execute("CREATE TABLE whatsmeow_lid_map(lid TEXT,pn TEXT)")
            c.execute("INSERT INTO whatsmeow_lid_map VALUES(?,?)",(self.lid,self.phone))
        with sqlite3.connect(self.path) as c:
            c.executescript("""CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TEXT);
              CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TEXT,is_from_me BOOLEAN,media_type TEXT,filename TEXT,file_length INTEGER,media_key BLOB,url TEXT,PRIMARY KEY(id,chat_jid));
              CREATE TABLE message_attention(chat_jid TEXT,message_id TEXT,sender_jid TEXT,read_state TEXT,source TEXT,observed_at TEXT,PRIMARY KEY(chat_jid,message_id));
              CREATE TABLE contact_nicknames(jid TEXT,nickname TEXT);
              CREATE INDEX messages_chat_julian ON messages(chat_jid,julianday(timestamp) DESC);
              CREATE INDEX messages_global_julian ON messages(julianday(timestamp) DESC);""")
            c.executemany("INSERT INTO chats VALUES(?,?,?)",[(self.phone,"Phone","2026-01-01T10:00:00Z"),(self.lid,"Alias","2026-01-01T11:00:00Z"),(self.other,"Other","2026-01-01T10:00:00Z"),(self.group,"Group","2026-01-01T12:00:00Z"),("393333333333@s.whatsapp.net","Empty","2026-01-01T13:00:00Z")])
            c.execute("INSERT INTO contact_nicknames VALUES(?,?)",(self.lid,"Nickname"))
            rows=[
                ("dup",self.phone,"10101","caption","2026-01-01T10:00:00Z",False,"image"),
                ("dup",self.lid,"10101","","2026-01-01T10:00:00Z",False,"image"),
                ("private",self.phone,"10101","must not win","2026-01-01T12:00:00Z",False,"image"),
                ("private",self.lid,"10101","","2026-01-01T09:00:00Z",False,"view_once_image"),
                ("tie",self.phone,"10101","phone row","2026-01-01T10:30:00+00:00",False,""),
                ("tie",self.lid,"10101","alias row","2026-01-01T11:30:00+01:00",False,""),
                ("same",self.phone,"10101","one chat","2026-01-01T10:31:00Z",True,""),
                ("same",self.other,"392222222222","another chat","2026-01-01T10:32:00Z",False,""),
                ("group",self.group,"10101","group message","2026-01-01T11:01:00Z",False,"")]
            c.executemany("INSERT INTO messages(id,chat_jid,sender,content,timestamp,is_from_me,media_type) VALUES(?,?,?,?,?,?,?)",rows)
            c.execute("UPDATE messages SET media_key=x'1234',url='private-fixture' WHERE id='dup'")
            c.executemany("INSERT INTO message_attention VALUES(?,?,?,?,?,?)",[(self.phone,"dup",self.phone,"read","receipt","2026-01-01T10:01:00Z"),(self.lid,"dup",self.lid,"unknown","local","2026-01-01T12:00:00Z")])
        self.store=ReadStore(self.path)
    def legacy(self,method,**kwargs):
        with patch.dict(os.environ,{"COPILOT_FAST_READS":"0"}):
            return getattr(self.store,method)(**kwargs)
    def test_exact_message_parity_no_fallback(self):
        for kwargs in ({},{"chat_jid":self.phone},{"chat_jid":self.lid},{"chat_jid":self.phone,"limit":2,"page":1},{"chat_jid":self.phone,"query":"caption"},{"chat_jid":self.phone,"after":"2026-01-01T10:00:00Z"},{"limit":2,"page":1},{"query":"caption"},{"query":"must not win"},{"after":"2026-01-01T10:30:00Z"},{"before":"2026-01-01T10:31:00Z"},{"sender_phone_number":"391111111111"}):
            expected=self.legacy("messages",**kwargs)
            with self.subTest(kwargs=kwargs):
                if kwargs.get("chat_jid"):
                    # Validate the optional fast implementation directly as well as
                    # the production hybrid selection.
                    self.assertEqual([self.store._message(r) for r in read_fast.messages(self.path,FIELDS,**kwargs)],expected)
                    self.assertEqual(self.store.messages(**kwargs),expected)
                else:
                    with patch.object(self.store,"_legacy_messages",side_effect=AssertionError("unexpected fallback")):
                        self.assertEqual(self.store.messages(**kwargs),expected)
        result=self.store.messages(limit=20)
        private=next(r for r in result if r["id"]=="private")
        self.assertEqual(private["media_type"],"view_once_image")
        self.assertNotIn("media_key",str(result));self.assertNotIn("private-fixture",str(result))
        dup=next(r for r in result if r["id"]=="dup")
        self.assertEqual(dup["content"],"caption");self.assertEqual(dup["read_state"],"read")
    def test_exact_chat_parity_no_fallback(self):
        for kwargs in ({},{"jid":self.phone},{"jid":self.lid},{"sort_by":"name"},{"query":"Nickname"},{"include_last_message":False},{"limit":2,"page":1}):
            expected=self.legacy("chats",**kwargs)
            with self.subTest(kwargs=kwargs),patch.object(self.store,"_legacy_chats",side_effect=AssertionError("unexpected fallback")):
                self.assertEqual(self.store.chats(**kwargs),expected)
    def test_source_changes_are_visible(self):
        with sqlite3.connect(self.path) as c:
            c.execute("INSERT INTO messages(id,chat_jid,sender,content,timestamp,is_from_me,media_type) VALUES(?,?,?,?,?,?,?)",("new",self.phone,"10101","fresh","2026-01-02T10:00:00Z",False,""))
        self.assertEqual(self.store.messages(limit=1)[0]["id"],"new")
        self.assertEqual(self.store.chats(limit=1)[0]["last_message_id"],"new")
    def test_no_alias_map_uses_existing_path(self):
        with sqlite3.connect(self.path.parent/"whatsapp.db") as c:c.execute("DELETE FROM whatsmeow_lid_map")
        self.assertEqual(self.store.messages(),self.legacy("messages"))
if __name__=="__main__":unittest.main()
