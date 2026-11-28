package main

import (
	"database/sql"
	waSyncAction "go.mau.fi/whatsmeow/proto/waSyncAction"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
	"testing"
	"time"
)

func fixture(t *testing.T) *MessageStore {
	db, e := sql.Open("sqlite3", ":memory:")
	if e != nil {
		t.Fatal(e)
	}
	db.SetMaxOpenConns(1)
	t.Cleanup(func() { db.Close() })
	db.Exec(`CREATE TABLE messages(id TEXT,chat_jid TEXT,is_from_me BOOLEAN,timestamp TEXT)`)
	s := &MessageStore{db: db}
	if e = s.initAttention(); e != nil {
		t.Fatal(e)
	}
	return s
}
func TestReadStateOrdering(t *testing.T) {
	s := fixture(t)
	s.observeReadState("chat", 0, false, "app_state", 20)
	s.observeReadState("chat", 5, true, "history_sync", 0)
	var count int
	s.db.QueryRow(`SELECT unread_count FROM chat_read_state WHERE chat_jid='chat'`).Scan(&count)
	if count != 0 {
		t.Fatal("old history overwrote read state")
	}
}
func TestReceiptsDoNotConfuseTheirReadsWithOurs(t *testing.T) {
	s := fixture(t)
	jid := types.JID{User: "123", Server: "s.whatsapp.net"}
	s.observeMessage(jid.String(), "m1", "sender", "live")
	s.observeReceipt(&events.Receipt{MessageSource: types.MessageSource{Chat: jid, IsFromMe: false}, MessageIDs: []types.MessageID{"m1"}, Type: types.ReceiptTypeRead})
	var state string
	s.db.QueryRow(`SELECT read_state FROM message_attention`).Scan(&state)
	if state != "unknown" {
		t.Fatal(state)
	}
	s.observeReceipt(&events.Receipt{MessageSource: types.MessageSource{Chat: jid, IsFromMe: true}, MessageIDs: []types.MessageID{"m1"}, Type: types.ReceiptTypeReadSelf})
	s.db.QueryRow(`SELECT read_state FROM message_attention`).Scan(&state)
	if state != "read" {
		t.Fatal(state)
	}
}
func TestReadRangeDoesNotReadNewerMessages(t *testing.T) {
	s := fixture(t)
	jid := types.JID{User: "123", Server: "s.whatsapp.net"}
	s.db.Exec(`INSERT INTO messages VALUES('old',?,0,'2026-10-23 10:00:00'),('new',?,0,'2026-10-23 12:00:00')`, jid.String(), jid.String())
	s.observeMessage(jid.String(), "old", "sender", "history")
	s.observeMessage(jid.String(), "new", "sender", "live")
	cutoff := time.Date(2026, 10, 23, 11, 0, 0, 0, time.UTC).Unix()
	s.observeMarkRead(&events.MarkChatAsRead{JID: jid, Timestamp: time.Unix(cutoff, 0), Action: &waSyncAction.MarkChatAsReadAction{Read: proto.Bool(true), MessageRange: &waSyncAction.SyncActionMessageRange{LastMessageTimestamp: proto.Int64(cutoff)}}})
	var old, new string
	s.db.QueryRow(`SELECT read_state FROM message_attention WHERE message_id='old'`).Scan(&old)
	s.db.QueryRow(`SELECT read_state FROM message_attention WHERE message_id='new'`).Scan(&new)
	if old != "read" || new != "unknown" {
		t.Fatalf("old=%s new=%s", old, new)
	}
}

func TestMediaFilenameCannotEscapeCache(t *testing.T) {
	for _, name := range []string{"../../outside.txt", "..\\outside.txt", ".", ""} {
		got := safeMediaFilename(name)
		if got != "outside.txt" && got != "attachment.bin" {
			t.Fatalf("unsafe name: %q", got)
		}
	}
}

func TestOutgoingReceiptProgress(t *testing.T) {
	s := fixture(t)
	receipt := &events.Receipt{MessageSource: types.MessageSource{Chat: types.NewJID("123", types.DefaultUserServer)}, MessageIDs: []types.MessageID{"reply"}}
	for _, stage := range []types.ReceiptType{types.ReceiptTypeDelivered, types.ReceiptTypeRead, types.ReceiptTypeDelivered} {
		receipt.Type = stage
		s.observeReceipt(receipt)
	}
	var level int
	if err := s.db.QueryRow("SELECT stage FROM outgoing_receipts WHERE message_id='reply'").Scan(&level); err != nil || level != 3 {
		t.Fatalf("stage %d, error %v", level, err)
	}
}
