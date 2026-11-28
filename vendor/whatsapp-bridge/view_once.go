package main

import (
	"database/sql"
	waProto "go.mau.fi/whatsmeow/binary/proto"
	"go.mau.fi/whatsmeow/types"
	"strings"
)

// Detect wrappers and already-unwrapped live events without retaining content.
func viewOnceKind(msg *waProto.Message, flagged bool) string {
	for depth := 0; msg != nil && depth < 8; depth++ {
		switch {
		case msg.GetDeviceSentMessage().GetMessage() != nil:
			msg = msg.GetDeviceSentMessage().GetMessage()
			continue
		case msg.GetEphemeralMessage().GetMessage() != nil:
			msg = msg.GetEphemeralMessage().GetMessage()
			continue
		case msg.GetViewOnceMessage().GetMessage() != nil:
			flagged = true
			msg = msg.GetViewOnceMessage().GetMessage()
			continue
		case msg.GetViewOnceMessageV2().GetMessage() != nil:
			flagged = true
			msg = msg.GetViewOnceMessageV2().GetMessage()
			continue
		case msg.GetViewOnceMessageV2Extension().GetMessage() != nil:
			flagged = true
			msg = msg.GetViewOnceMessageV2Extension().GetMessage()
			continue
		}
		if im := msg.GetImageMessage(); im != nil && (flagged || im.GetViewOnce()) {
			return "view_once_image"
		}
		if vi := msg.GetVideoMessage(); vi != nil && (flagged || vi.GetViewOnce()) {
			return "view_once_video"
		}
		if au := msg.GetAudioMessage(); au != nil && (flagged || au.GetViewOnce()) {
			return "view_once_audio"
		}
		break
	}
	if flagged {
		return "view_once_unknown"
	}
	return ""
}
func viewOnceLabel(kind string) string {
	switch kind {
	case "view_once_image":
		return "[Foto visualizzabile una volta — contenuto non acquisito]"
	case "view_once_video":
		return "[Video visualizzabile una volta — contenuto non acquisito]"
	case "view_once_audio":
		return "[Audio ascoltabile una volta — contenuto non acquisito]"
	default:
		return "[Messaggio visualizzabile una volta — contenuto non disponibile]"
	}
}
func storeViewOnceUnavailable(store *MessageStore, info types.MessageInfo) error {
	chat := info.Chat.String()
	// Preserve the established display name; no network request or identity guess.
	_, err := store.db.Exec(`INSERT INTO chats(jid,last_message_time) VALUES(?,?) ON CONFLICT(jid) DO UPDATE SET last_message_time=CASE WHEN julianday(excluded.last_message_time)>julianday(chats.last_message_time) THEN excluded.last_message_time ELSE chats.last_message_time END`, chat, info.Timestamp)
	if err != nil {
		return err
	}
	// A repeated unavailable notification must not overwrite an existing message.
	var existing string
	err = store.db.QueryRow("SELECT media_type FROM messages WHERE id=? AND chat_jid=?", info.ID, chat).Scan(&existing)
	if err == nil {
		return nil
	}
	if err != sql.ErrNoRows {
		return err
	}
	if !strings.HasSuffix(chat, "@broadcast") {
		err = store.StoreMessage(info.ID, chat, info.Sender.User, viewOnceLabel("view_once_unknown"), info.Timestamp, info.IsFromMe, "view_once_unknown", "", "", nil, nil, nil, 0)
		if err == nil {
			store.observeMessage(chat, info.ID, info.Sender.String(), "view_once_unavailable")
		}
	}
	return err
}
