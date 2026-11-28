package main

import (
	"database/sql"
	waProto "go.mau.fi/whatsmeow/binary/proto"
	"go.mau.fi/whatsmeow/types"
	"google.golang.org/protobuf/proto"
	"testing"
	"time"
)

func TestViewOnceMetadataNoDownloadMaterial(t *testing.T) {
	for _, kind := range []string{"image", "video"} {
		inner := &waProto.Message{}
		if kind == "image" {
			inner.ImageMessage = &waProto.ImageMessage{ViewOnce: proto.Bool(true), URL: proto.String("private"), MediaKey: []byte("private")}
		} else {
			inner.VideoMessage = &waProto.VideoMessage{ViewOnce: proto.Bool(true), URL: proto.String("private"), MediaKey: []byte("private")}
		}
		for _, m := range []*waProto.Message{inner, {ViewOnceMessage: &waProto.FutureProofMessage{Message: inner}}, {ViewOnceMessageV2: &waProto.FutureProofMessage{Message: inner}}, {ViewOnceMessageV2Extension: &waProto.FutureProofMessage{Message: inner}}} {
			media, filename, url, key, hash, enc, length := extractMediaInfo(m)
			if media != "view_once_"+kind || filename != "" || url != "" || key != nil || hash != nil || enc != nil || length != 0 {
				t.Fatal("view-once content escaped metadata boundary")
			}
		}
	}
	if viewOnceKind(nil, true) != "view_once_unknown" {
		t.Fatal("unavailable type must not be guessed")
	}
	if viewOnceKind(&waProto.Message{ImageMessage: &waProto.ImageMessage{}}, false) != "" {
		t.Fatal("ordinary image misclassified")
	}
}
func TestUnavailableViewOnceCountsAndIsIdempotent(t *testing.T) {
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	_, err = db.Exec(`CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TIMESTAMP);CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TIMESTAMP,is_from_me BOOLEAN,media_type TEXT,filename TEXT,url TEXT,media_key BLOB,file_sha256 BLOB,file_enc_sha256 BLOB,file_length INTEGER,PRIMARY KEY(id,chat_jid));`)
	if err != nil {
		t.Fatal(err)
	}
	store := &MessageStore{db: db}
	if err = store.ensureMediaSchema(); err != nil { t.Fatal(err) }
	if err = store.initAttention(); err != nil {
		t.Fatal(err)
	}
	jid := types.JID{User: "123", Server: "s.whatsapp.net"}
	info := types.MessageInfo{MessageSource: types.MessageSource{Chat: jid, Sender: jid}, ID: "synthetic", Timestamp: time.Now()}
	for i := 0; i < 2; i++ {
		if err = storeViewOnceUnavailable(store, info); err != nil {
			t.Fatal(err)
		}
	}
	var count int
	var kind, body string
	db.QueryRow("SELECT count(*),media_type,content FROM messages").Scan(&count, &kind, &body)
	if count != 1 || kind != "view_once_unknown" || body == "" {
		t.Fatal("view-once did not count exactly once")
	}
	db.Exec("UPDATE messages SET content='existing',media_type='view_once_image'")
	if err = storeViewOnceUnavailable(store, info); err != nil {
		t.Fatal(err)
	}
	db.QueryRow("SELECT content FROM messages").Scan(&body)
	if body != "existing" {
		t.Fatal("repeat unavailable event overwrote existing message")
	}
}
