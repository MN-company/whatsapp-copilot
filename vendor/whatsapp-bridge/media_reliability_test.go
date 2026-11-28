package main

import (
	"bytes"
	"database/sql"
	"testing"
	"time"

	waProto "go.mau.fi/whatsmeow/binary/proto"
	"google.golang.org/protobuf/proto"
)

func TestCaptionLiveAndHistoryExtraction(t *testing.T) {
	photo := &waProto.Message{ImageMessage: &waProto.ImageMessage{
		Caption: proto.String("Didascalia originale"), DirectPath: proto.String("/media/a"),
	}}
	wrapped := &waProto.Message{EphemeralMessage: &waProto.FutureProofMessage{Message: photo}}
	for _, msg := range []*waProto.Message{photo, wrapped} {
		if got := extractTextContent(msg); got != "Didascalia originale" {
			t.Fatalf("lost caption: %q", got)
		}
		if got := extractMediaDirectPath(msg); got != "/media/a" {
			t.Fatalf("lost media path: %q", got)
		}
		kind, _, _, _, _, _, _ := extractMediaInfo(msg)
		if kind != "image" {
			t.Fatalf("lost image type: %q", kind)
		}
	}
	text := &waProto.Message{EphemeralMessage: &waProto.FutureProofMessage{
		Message: &waProto.Message{Conversation: proto.String("testo in sequenza")},
	}}
	if got := extractTextContent(text); got != "testo in sequenza" {
		t.Fatalf("wrapped text lost: %q", got)
	}
	private := &waProto.Message{ViewOnceMessage: &waProto.FutureProofMessage{Message: photo}}
	if extractTextContent(private) == "Didascalia originale" || extractMediaDirectPath(private) != "" {
		t.Fatal("view-once content must not be stored")
	}
}

func TestCaptionAndMediaSurviveDuplicateHistory(t *testing.T) {
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil { t.Fatal(err) }
	defer db.Close()
	db.SetMaxOpenConns(1)
	_, err = db.Exec(`CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TIMESTAMP);
	CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TIMESTAMP,is_from_me BOOLEAN,media_type TEXT,filename TEXT,url TEXT,media_key BLOB,file_sha256 BLOB,file_enc_sha256 BLOB,file_length INTEGER,PRIMARY KEY(id,chat_jid));`)
	if err != nil { t.Fatal(err) }
	store := &MessageStore{db:db}
	if err = store.ensureMediaSchema(); err != nil { t.Fatal(err) }
	if err = store.ensureMediaSchema(); err != nil { t.Fatal("migration is not idempotent",err) }
	stamp := time.Now()
	if err = store.StoreChat("chat", "Fixture", stamp); err != nil { t.Fatal(err) }
	key := bytes.Repeat([]byte{1},32)
	if err = store.StoreMessage("id","chat","sender","caption",stamp,false,"image","photo.jpg","https://example.invalid/a",key,key,key,123,"/media/a"); err != nil { t.Fatal(err) }
	if err = store.StoreMessage("id","chat","sender","",stamp,false,"image","duplicate.jpg","",nil,nil,nil,0); err != nil { t.Fatal(err) }
	var count, size int
	var text, path, filename string
	var actualKey []byte
	err = db.QueryRow("SELECT count(*),content,direct_path,filename,file_length,media_key FROM messages").Scan(&count,&text,&path,&filename,&size,&actualKey)
	if err != nil { t.Fatal(err) }
	if count!=1 || text!="caption" || path!="/media/a" || filename!="photo.jpg" || size!=123 || !bytes.Equal(key,actualKey) {
		t.Fatal("duplicate destroyed original caption or media metadata")
	}
	if err = store.StoreChat("chat","",stamp.Add(-time.Hour)); err != nil { t.Fatal(err) }
	var name string
	var latest time.Time
	if err = db.QueryRow("SELECT name,last_message_time FROM chats WHERE jid='chat'").Scan(&name,&latest); err != nil { t.Fatal(err) }
	if name!="Fixture" || !latest.Equal(stamp) { t.Fatal("history regressed chat metadata") }
}
