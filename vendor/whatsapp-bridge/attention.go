package main

import (
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"time"
)

func (s *MessageStore) initAttention() error {
	for _, q := range []string{
		`CREATE TABLE IF NOT EXISTS outgoing_receipts(chat_jid TEXT, message_id TEXT, stage INTEGER, at INTEGER, PRIMARY KEY(chat_jid,message_id))`,
		`CREATE TABLE IF NOT EXISTS chat_read_state(chat_jid TEXT PRIMARY KEY, unread_count INTEGER, marked_unread BOOLEAN, source TEXT NOT NULL, event_time INTEGER NOT NULL, observed_at INTEGER NOT NULL)`,
		`CREATE TABLE IF NOT EXISTS message_attention(chat_jid TEXT NOT NULL, message_id TEXT NOT NULL, sender_jid TEXT, read_state TEXT NOT NULL DEFAULT 'unknown', source TEXT NOT NULL, observed_at INTEGER NOT NULL, PRIMARY KEY(chat_jid,message_id))`,
		`CREATE INDEX IF NOT EXISTS messages_chat_time ON messages(chat_jid,timestamp DESC)`,
		`CREATE INDEX IF NOT EXISTS message_attention_chat ON message_attention(chat_jid,observed_at)`,
	} {
		if _, err := s.db.Exec(q); err != nil {
			return err
		}
	}
	_, err := s.db.Exec(`INSERT OR IGNORE INTO message_attention(chat_jid,message_id,sender_jid,read_state,source,observed_at) SELECT chat_jid,id,'','unknown','pre_upgrade',? FROM messages`, time.Now().Unix())
	return err
}
func (s *MessageStore) observeReadState(jid string, count interface{}, marked interface{}, source string, eventTime int64) error {
	_, err := s.db.Exec(`INSERT INTO chat_read_state VALUES(?,?,?,?,?,?) ON CONFLICT(chat_jid) DO UPDATE SET unread_count=excluded.unread_count,marked_unread=excluded.marked_unread,source=excluded.source,event_time=excluded.event_time,observed_at=excluded.observed_at WHERE excluded.event_time>=chat_read_state.event_time`, jid, count, marked, source, eventTime, time.Now().Unix())
	return err
}
func (s *MessageStore) observeMessage(chat, id, sender, source string) {
	s.db.Exec(`INSERT INTO message_attention VALUES(?,?,?,'unknown',?,?) ON CONFLICT(chat_jid,message_id) DO UPDATE SET sender_jid=CASE WHEN excluded.sender_jid!='' THEN excluded.sender_jid ELSE message_attention.sender_jid END`, chat, id, sender, source, time.Now().Unix())
}
func (s *MessageStore) observeMarkRead(e *events.MarkChatAsRead) {
	if e.Action == nil {
		return
	}
	var count interface{}
	if e.Action.GetRead() {
		count = 0
	}
	s.observeReadState(e.JID.String(), count, !e.Action.GetRead(), "app_state", e.Timestamp.Unix())
	if e.Action.GetRead() && e.Action.GetMessageRange() != nil {
		cutoff := e.Action.GetMessageRange().GetLastMessageTimestamp()
		if cutoff > 0 {
			s.db.Exec(`UPDATE message_attention SET read_state='read',source='app_state' WHERE chat_jid=? AND message_id IN (SELECT id FROM messages WHERE chat_jid=? AND is_from_me=0 AND CAST(strftime('%s',timestamp) AS INTEGER)<=?)`, e.JID.String(), e.JID.String(), cutoff)
		}
	}
}
func (s *MessageStore) observeReceipt(e *events.Receipt) {
	if !e.IsFromMe && e.Chat.Server != types.GroupServer {
		stage := 0
		switch e.Type {
		case types.ReceiptTypeDelivered:
			stage = 2
		case types.ReceiptTypeRead, types.ReceiptTypePlayed:
			stage = 3
		}
		if stage > 0 {
			for _, id := range e.MessageIDs {
				if _, err := s.db.Exec(`INSERT INTO outgoing_receipts VALUES(?,?,?,?)
                    ON CONFLICT(chat_jid,message_id) DO UPDATE SET stage=excluded.stage,at=excluded.at
                    WHERE excluded.stage>outgoing_receipts.stage`, e.Chat.ToNonAD().String(), id, stage, e.Timestamp.Unix()); err != nil {
					diagnostic("outgoing_receipt", "error")
				}
			}
		}
	}
	// Other people's receipts describe our outgoing messages, not our unread inbox.
	if !e.IsFromMe || (e.Type != types.ReceiptTypeRead && e.Type != types.ReceiptTypeReadSelf) {
		return
	}
	for _, id := range e.MessageIDs {
		s.db.Exec(`UPDATE message_attention SET read_state='read',source='self_receipt' WHERE chat_jid=? AND message_id=?`, e.Chat.String(), id)
	}
}
