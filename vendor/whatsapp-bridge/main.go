package main

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"math"
	"math/rand"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"path/filepath"
	"reflect"
	"strings"
	"sync/atomic"
	"syscall"
	"time"

	_ "github.com/mattn/go-sqlite3"
	"github.com/mdp/qrterminal"

	"bytes"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/appstate"
	waProto "go.mau.fi/whatsmeow/binary/proto"
	"go.mau.fi/whatsmeow/store/sqlstore"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	waLog "go.mau.fi/whatsmeow/util/log"
	"google.golang.org/protobuf/proto"
)

var pairingReady atomic.Bool
var bridgeLastConnected atomic.Int64
var bridgeLastEvent atomic.Int64
var bridgeLastHistory atomic.Int64

func diagnostic(stage, status string) {
	f, err := os.OpenFile("../../data/bridge-diagnostics.jsonl", os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0600)
	if err != nil {
		return
	}
	defer f.Close()
	json.NewEncoder(f).Encode(map[string]interface{}{"timestamp": time.Now().UTC().Format(time.RFC3339Nano), "elapsed_ms": 0, "correlation_id": fmt.Sprintf("bridge-%x", time.Now().UnixNano()), "component": "bridge", "stage": stage, "status": status})
}

// One client and one session. Force dead sockets to reconnect after wall-clock
// gaps; let launchd recover persistent disconnection instead of starting clients.
func connectionWatchdog(client *whatsmeow.Client) {
	previous := time.Now()
	disconnected := time.Time{}
	for range time.NewTicker(10 * time.Second).C {
		now := time.Now()
		if now.Unix()-previous.Unix() > 35 {
			diagnostic("wake", "requested")
			if client.IsConnected() {
				client.ResetConnection()
			}
		}
		previous = now
		if client.IsConnected() && client.IsLoggedIn() {
			disconnected = time.Time{}
			continue
		}
		if disconnected.IsZero() {
			disconnected = now
			diagnostic("disconnected", "stale")
		}
		if now.Sub(disconnected) > 90*time.Second && client.Store.ID != nil {
			diagnostic("reconnect", "requested")
			os.Exit(75)
		}
	}
}

// Message represents a chat message for our client
type Message struct {
	Time      time.Time
	Sender    string
	Content   string
	IsFromMe  bool
	MediaType string
	Filename  string
}

// Database handler for storing message history
type MessageStore struct {
	db *sql.DB
}

// Initialize message store
func NewMessageStore() (*MessageStore, error) {
	// Create directory for database if it doesn't exist
	if err := os.MkdirAll("store", 0755); err != nil {
		return nil, fmt.Errorf("failed to create store directory: %v", err)
	}

	// Open SQLite database for messages
	db, err := sql.Open("sqlite3", "file:store/messages.db?_foreign_keys=on&_busy_timeout=5000&_journal_mode=WAL")
	if err != nil {
		return nil, fmt.Errorf("failed to open message database: %v", err)
	}

	// Create tables if they don't exist
	_, err = db.Exec(`
		CREATE TABLE IF NOT EXISTS chats (
			jid TEXT PRIMARY KEY,
			name TEXT,
			last_message_time TIMESTAMP
		);
		
		CREATE TABLE IF NOT EXISTS messages (
			id TEXT,
			chat_jid TEXT,
			sender TEXT,
			content TEXT,
			timestamp TIMESTAMP,
			is_from_me BOOLEAN,
			media_type TEXT,
			filename TEXT,
			url TEXT,
			media_key BLOB,
			file_sha256 BLOB,
			file_enc_sha256 BLOB,
			file_length INTEGER,
			direct_path TEXT NOT NULL DEFAULT '',
			PRIMARY KEY (id, chat_jid),
			FOREIGN KEY (chat_jid) REFERENCES chats(jid)
		);
	`)
	if err != nil {
		db.Close()
		return nil, fmt.Errorf("failed to create tables: %v", err)
	}

	store := &MessageStore{db: db}
	if err := store.ensureMediaSchema(); err != nil {
		db.Close()
		return nil, err
	}
	if err := store.initAttention(); err != nil {
		db.Close()
		return nil, err
	}
	return store, nil
}

// Add the direct path column to pre-existing databases without replacing them.
func (store *MessageStore) ensureMediaSchema() error {
	rows, err := store.db.Query("PRAGMA table_info(messages)")
	if err != nil { return err }
	found := false
	for rows.Next() {
		var cid, notNull, primary int
		var name, kind string
		var def interface{}
		if err := rows.Scan(&cid, &name, &kind, &notNull, &def, &primary); err != nil {
			rows.Close()
			return err
		}
		if name == "direct_path" { found = true }
	}
	err = rows.Err()
	rows.Close()
	if err != nil { return err }
	if !found {
		_, err = store.db.Exec("ALTER TABLE messages ADD COLUMN direct_path TEXT NOT NULL DEFAULT ''")
	}
	if err != nil { return err }
	_, err = store.db.Exec("CREATE INDEX IF NOT EXISTS messages_chat_julian ON messages(chat_jid,julianday(timestamp) DESC)")
	if err != nil { return err }
	// Index the global newest-message path without materializing the archive.
	_, err = store.db.Exec("CREATE INDEX IF NOT EXISTS messages_global_julian ON messages(julianday(timestamp) DESC)")
	return err
}

// Close the database connection
func (store *MessageStore) Close() error {
	return store.db.Close()
}

// Store a chat in the database
func (store *MessageStore) StoreChat(jid, name string, lastMessageTime time.Time) error {
	_, err := store.db.Exec(
		"INSERT INTO chats (jid, name, last_message_time) VALUES (?, ?, ?) ON CONFLICT(jid) DO UPDATE SET name=CASE WHEN excluded.name!='' THEN excluded.name ELSE chats.name END, last_message_time=CASE WHEN chats.last_message_time IS NULL OR julianday(excluded.last_message_time)>julianday(chats.last_message_time) THEN excluded.last_message_time ELSE chats.last_message_time END",
		jid, name, lastMessageTime,
	)
	return err
}

// Store a message in the database
func (store *MessageStore) StoreMessage(id, chatJID, sender, content string, timestamp time.Time, isFromMe bool,
	mediaType, filename, url string, mediaKey, fileSHA256, fileEncSHA256 []byte, fileLength uint64, directPaths ...string) error {
	return storeMessageSQL(store.db,id,chatJID,sender,content,timestamp,isFromMe,mediaType,filename,url,mediaKey,fileSHA256,fileEncSHA256,fileLength,directPaths...)
}

type sqlExecutor interface { Exec(string,...any)(sql.Result,error) }

func storeMessageSQL(db sqlExecutor,id, chatJID, sender, content string, timestamp time.Time, isFromMe bool,
	mediaType, filename, url string, mediaKey, fileSHA256, fileEncSHA256 []byte, fileLength uint64, directPaths ...string) error {
	if id == "" || chatJID == "" { return fmt.Errorf("missing message identity") }
	// Only store if there's actual content or media
	if content == "" && mediaType == "" {
		return nil
	}

	directPath := ""
	if len(directPaths) > 0 { directPath = directPaths[0] }
	if strings.HasPrefix(mediaType, "view_once_") {
		directPath, url, filename = "", "", ""
		mediaKey, fileSHA256, fileEncSHA256, fileLength = nil, nil, nil, 0
	}
	_, err := db.Exec(
		`INSERT INTO messages
		(id, chat_jid, sender, content, timestamp, is_from_me, media_type, filename, url, media_key, file_sha256, file_enc_sha256, file_length, direct_path)
		VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT(id,chat_jid) DO UPDATE SET
		content=CASE WHEN excluded.media_type LIKE 'view_once_%' THEN excluded.content WHEN messages.media_type LIKE 'view_once_%' THEN messages.content WHEN excluded.content!='' THEN excluded.content ELSE messages.content END,
		media_type=CASE WHEN messages.media_type LIKE 'view_once_%' THEN messages.media_type WHEN excluded.media_type!='' THEN excluded.media_type ELSE messages.media_type END,
		filename=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN '' WHEN COALESCE(messages.filename,'')!='' THEN messages.filename ELSE excluded.filename END,
		url=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN '' WHEN excluded.url!='' THEN excluded.url ELSE messages.url END,
		media_key=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN NULL WHEN length(excluded.media_key)=32 THEN excluded.media_key ELSE messages.media_key END,
		file_sha256=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN NULL WHEN length(excluded.file_sha256)=32 THEN excluded.file_sha256 ELSE messages.file_sha256 END,
		file_enc_sha256=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN NULL WHEN length(excluded.file_enc_sha256)=32 THEN excluded.file_enc_sha256 ELSE messages.file_enc_sha256 END,
		file_length=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN 0 WHEN excluded.file_length>0 THEN excluded.file_length ELSE messages.file_length END,
		direct_path=CASE WHEN excluded.media_type LIKE 'view_once_%' OR messages.media_type LIKE 'view_once_%' THEN '' WHEN excluded.direct_path!='' THEN excluded.direct_path ELSE messages.direct_path END`,
		id, chatJID, sender, content, timestamp, isFromMe, mediaType, filename, url, mediaKey, fileSHA256, fileEncSHA256, fileLength, directPath,
	)
	return err
}

// Get messages from a chat
func (store *MessageStore) GetMessages(chatJID string, limit int) ([]Message, error) {
	rows, err := store.db.Query(
		"SELECT sender, content, timestamp, is_from_me, media_type, filename FROM messages WHERE chat_jid = ? ORDER BY timestamp DESC LIMIT ?",
		chatJID, limit,
	)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var messages []Message
	for rows.Next() {
		var msg Message
		var timestamp time.Time
		err := rows.Scan(&msg.Sender, &msg.Content, &timestamp, &msg.IsFromMe, &msg.MediaType, &msg.Filename)
		if err != nil {
			return nil, err
		}
		msg.Time = timestamp
		messages = append(messages, msg)
	}

	return messages, nil
}

// Get all chats
func (store *MessageStore) GetChats() (map[string]time.Time, error) {
	rows, err := store.db.Query("SELECT jid, last_message_time FROM chats ORDER BY last_message_time DESC")
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	chats := make(map[string]time.Time)
	for rows.Next() {
		var jid string
		var lastMessageTime time.Time
		err := rows.Scan(&jid, &lastMessageTime)
		if err != nil {
			return nil, err
		}
		chats[jid] = lastMessageTime
	}

	return chats, nil
}

// Unwrap only ordinary transport wrappers. Never unwrap view-once content for storage.
func unwrapOrdinaryMessage(msg *waProto.Message) *waProto.Message {
	if viewOnceKind(msg, false) != "" { return msg }
	for depth := 0; msg != nil && depth < 8; depth++ {
		switch {
		case msg.GetDeviceSentMessage().GetMessage() != nil:
			msg = msg.GetDeviceSentMessage().GetMessage()
		case msg.GetEphemeralMessage().GetMessage() != nil:
			msg = msg.GetEphemeralMessage().GetMessage()
		default:
			return msg
		}
	}
	return msg
}

// Extract text content from a message
func extractTextContent(msg *waProto.Message) string {
	if kind := viewOnceKind(msg, false); kind != "" { return viewOnceLabel(kind) }
	msg = unwrapOrdinaryMessage(msg)
	if msg == nil {
		return ""
	}

	// Try to get text content
	if text := msg.GetConversation(); text != "" {
		return text
	} else if extendedText := msg.GetExtendedTextMessage(); extendedText != nil {
		return extendedText.GetText()
	}

	// Captions belong to the same message ID as the attachment.
	if image := msg.GetImageMessage(); image != nil { return image.GetCaption() }
	if video := msg.GetVideoMessage(); video != nil { return video.GetCaption() }
	if document := msg.GetDocumentMessage(); document != nil { return document.GetCaption() }
	return ""
}

// SendMessageResponse represents the response for the send message API
type SendMessageResponse struct {
	Success bool   `json:"success"`
	Message string `json:"message"`
}

// SendMessageRequest represents the request body for the send message API
type SendMessageRequest struct {
	Recipient    string `json:"recipient"`
	Message      string `json:"message"`
	MediaPath    string `json:"media_path,omitempty"`
	ReplyTo      string `json:"reply_to,omitempty"`
	QuotedSender string `json:"quoted_sender,omitempty"`
	QuotedText   string `json:"quoted_text,omitempty"`
}

// Function to send a WhatsApp message
func sendWhatsAppMessage(client *whatsmeow.Client, recipient string, message string, mediaPath string, replyTo string, quotedSender string, quotedText string) (bool, string) {
	if !client.IsConnected() {
		return false, "Not connected to WhatsApp"
	}

	// Create JID for recipient
	var recipientJID types.JID
	var err error

	// Check if recipient is a JID
	isJID := strings.Contains(recipient, "@")

	if isJID {
		// Parse the JID string
		recipientJID, err = types.ParseJID(recipient)
		if err != nil {
			return false, fmt.Sprintf("Error parsing JID: %v", err)
		}
	} else {
		// Create JID from phone number
		recipientJID = types.JID{
			User:   recipient,
			Server: "s.whatsapp.net", // For personal chats
		}
	}

	msg := &waProto.Message{}

	// Check if we have media to send
	if mediaPath != "" {
		// Read media file
		mediaData, err := os.ReadFile(mediaPath)
		if err != nil {
			return false, fmt.Sprintf("Error reading media file: %v", err)
		}

		// Determine media type and mime type based on file extension
		fileExt := strings.ToLower(mediaPath[strings.LastIndex(mediaPath, ".")+1:])
		var mediaType whatsmeow.MediaType
		var mimeType string

		// Handle different media types
		switch fileExt {
		// Image types
		case "jpg", "jpeg":
			mediaType = whatsmeow.MediaImage
			mimeType = "image/jpeg"
		case "png":
			mediaType = whatsmeow.MediaImage
			mimeType = "image/png"
		case "gif":
			mediaType = whatsmeow.MediaImage
			mimeType = "image/gif"
		case "webp":
			mediaType = whatsmeow.MediaImage
			mimeType = "image/webp"

		// Audio types
		case "ogg":
			mediaType = whatsmeow.MediaAudio
			mimeType = "audio/ogg; codecs=opus"

		// Video types
		case "mp4":
			mediaType = whatsmeow.MediaVideo
			mimeType = "video/mp4"
		case "avi":
			mediaType = whatsmeow.MediaVideo
			mimeType = "video/avi"
		case "mov":
			mediaType = whatsmeow.MediaVideo
			mimeType = "video/quicktime"

		// Document types (for any other file type)
		default:
			mediaType = whatsmeow.MediaDocument
			mimeType = "application/octet-stream"
		}

		// Upload media to WhatsApp servers
		resp, err := client.Upload(context.Background(), mediaData, mediaType)
		if err != nil {
			return false, fmt.Sprintf("Error uploading media: %v", err)
		}

		// Do not log media credentials.

		// Create the appropriate message type based on media type
		switch mediaType {
		case whatsmeow.MediaImage:
			msg.ImageMessage = &waProto.ImageMessage{
				Caption:       proto.String(message),
				Mimetype:      proto.String(mimeType),
				URL:           &resp.URL,
				DirectPath:    &resp.DirectPath,
				MediaKey:      resp.MediaKey,
				FileEncSHA256: resp.FileEncSHA256,
				FileSHA256:    resp.FileSHA256,
				FileLength:    &resp.FileLength,
			}
		case whatsmeow.MediaAudio:
			// Handle ogg audio files
			var seconds uint32 = 30 // Default fallback
			var waveform []byte = nil

			// Try to analyze the ogg file
			if strings.Contains(mimeType, "ogg") {
				analyzedSeconds, analyzedWaveform, err := analyzeOggOpus(mediaData)
				if err == nil {
					seconds = analyzedSeconds
					waveform = analyzedWaveform
				} else {
					return false, fmt.Sprintf("Failed to analyze Ogg Opus file: %v", err)
				}
			} else {
				fmt.Printf("Not an Ogg Opus file: %s\n", mimeType)
			}

			msg.AudioMessage = &waProto.AudioMessage{
				Mimetype:      proto.String(mimeType),
				URL:           &resp.URL,
				DirectPath:    &resp.DirectPath,
				MediaKey:      resp.MediaKey,
				FileEncSHA256: resp.FileEncSHA256,
				FileSHA256:    resp.FileSHA256,
				FileLength:    &resp.FileLength,
				Seconds:       proto.Uint32(seconds),
				PTT:           proto.Bool(true),
				Waveform:      waveform,
			}
		case whatsmeow.MediaVideo:
			msg.VideoMessage = &waProto.VideoMessage{
				Caption:       proto.String(message),
				Mimetype:      proto.String(mimeType),
				URL:           &resp.URL,
				DirectPath:    &resp.DirectPath,
				MediaKey:      resp.MediaKey,
				FileEncSHA256: resp.FileEncSHA256,
				FileSHA256:    resp.FileSHA256,
				FileLength:    &resp.FileLength,
			}
		case whatsmeow.MediaDocument:
			msg.DocumentMessage = &waProto.DocumentMessage{
				Title:         proto.String(mediaPath[strings.LastIndex(mediaPath, "/")+1:]),
				Caption:       proto.String(message),
				Mimetype:      proto.String(mimeType),
				URL:           &resp.URL,
				DirectPath:    &resp.DirectPath,
				MediaKey:      resp.MediaKey,
				FileEncSHA256: resp.FileEncSHA256,
				FileSHA256:    resp.FileSHA256,
				FileLength:    &resp.FileLength,
			}
		}
	} else {
		if replyTo != "" {
			msg.ExtendedTextMessage = &waProto.ExtendedTextMessage{Text: proto.String(message), ContextInfo: &waProto.ContextInfo{StanzaID: proto.String(replyTo), Participant: proto.String(quotedSender), QuotedMessage: &waProto.Message{Conversation: proto.String(quotedText)}}}
		} else {
			msg.Conversation = proto.String(message)
		}
	}

	// Send message
	_, err = client.SendMessage(context.Background(), recipientJID, msg)

	if err != nil {
		return false, fmt.Sprintf("Error sending message: %v", err)
	}

	return true, fmt.Sprintf("Message sent to %s", recipient)
}

// Retain a direct-only media location when WhatsApp omits the CDN URL.
func mediaLocation(rawURL, directPath string) string {
	if rawURL != "" {
		return rawURL
	}
	if strings.HasPrefix(directPath, "/") {
		return "https://mmg.whatsapp.net" + directPath
	}
	return ""
}

// Store the exact CDN direct path alongside the URL when available.
func extractMediaDirectPath(msg *waProto.Message) string {
	if msg == nil || viewOnceKind(msg, false) != "" { return "" }
	msg = unwrapOrdinaryMessage(msg)
	if m := msg.GetImageMessage(); m != nil { return m.GetDirectPath() }
	if m := msg.GetVideoMessage(); m != nil { return m.GetDirectPath() }
	if m := msg.GetAudioMessage(); m != nil { return m.GetDirectPath() }
	if m := msg.GetDocumentMessage(); m != nil { return m.GetDirectPath() }
	return ""
}

func audioExtension(mime string) string {
	switch strings.TrimSpace(strings.Split(strings.ToLower(mime), ";")[0]) {
	case "audio/mpeg": return ".mp3"
	case "audio/mp4", "audio/aac", "audio/x-m4a": return ".m4a"
	case "audio/wav", "audio/x-wav": return ".wav"
	default: return ".ogg"
	}
}

// Extract media info from a message
func extractMediaInfo(msg *waProto.Message) (mediaType string, filename string, url string, mediaKey []byte, fileSHA256 []byte, fileEncSHA256 []byte, fileLength uint64) {
	if msg == nil {
		return "", "", "", nil, nil, nil, 0
	}

	// View-once content is represented only by metadata, never download keys.
	if kind := viewOnceKind(msg, false); kind != "" {
		return kind, "", "", nil, nil, nil, 0
	}
	msg = unwrapOrdinaryMessage(msg)
	// Check for image message
	if img := msg.GetImageMessage(); img != nil {
		return "image", "image_" + time.Now().Format("20060102_150405") + ".jpg",
			mediaLocation(img.GetURL(), img.GetDirectPath()), img.GetMediaKey(), img.GetFileSHA256(), img.GetFileEncSHA256(), img.GetFileLength()
	}

	// Check for video message
	if vid := msg.GetVideoMessage(); vid != nil {
		return "video", "video_" + time.Now().Format("20060102_150405") + ".mp4",
			mediaLocation(vid.GetURL(), vid.GetDirectPath()), vid.GetMediaKey(), vid.GetFileSHA256(), vid.GetFileEncSHA256(), vid.GetFileLength()
	}

	// Check for audio message
	if aud := msg.GetAudioMessage(); aud != nil {
		return "audio", "audio_" + time.Now().Format("20060102_150405") + audioExtension(aud.GetMimetype()),
			mediaLocation(aud.GetURL(), aud.GetDirectPath()), aud.GetMediaKey(), aud.GetFileSHA256(), aud.GetFileEncSHA256(), aud.GetFileLength()
	}

	// Check for document message
	if doc := msg.GetDocumentMessage(); doc != nil {
		filename := doc.GetFileName()
		if filename == "" {
			filename = "document_" + time.Now().Format("20060102_150405")
		}
		return "document", filename,
			mediaLocation(doc.GetURL(), doc.GetDirectPath()), doc.GetMediaKey(), doc.GetFileSHA256(), doc.GetFileEncSHA256(), doc.GetFileLength()
	}

	return "", "", "", nil, nil, nil, 0
}

// Handle regular incoming messages with media support
func handleMessage(client *whatsmeow.Client, messageStore *MessageStore, msg *events.Message, logger waLog.Logger) {
	// Save message to database
	chatJID := msg.Info.Chat.String()
	sender := msg.Info.Sender.User

	// Persist before any remote chat-name lookup. Metadata enrichment is secondary.
	name := ""
	_ = messageStore.db.QueryRow("SELECT name FROM chats WHERE jid=?",chatJID).Scan(&name)

	// Extract text content
	content := extractTextContent(msg.Message)

	// Extract media info
	mediaType, filename, url, mediaKey, fileSHA256, fileEncSHA256, fileLength := extractMediaInfo(msg.Message)
	if kind := viewOnceKind(msg.Message, msg.IsViewOnce); kind != "" {
		mediaType = kind
		content = viewOnceLabel(kind)
		filename = ""
		url = ""
		mediaKey = nil
		fileSHA256 = nil
		fileEncSHA256 = nil
		fileLength = 0
	}

	// Skip if there's no content and no media
	if content == "" && mediaType == "" {
		return
	}

	// Store message in database
	err := messageStore.receive(receiveRecord{
		ID: msg.Info.ID, Chat: chatJID, Sender: sender, SenderFull: msg.Info.Sender.String(),
		Name: name, At: msg.Info.Timestamp, FromMe: msg.Info.IsFromMe, Content: content,
		MediaType: mediaType, Filename: filename, URL: url, MediaKey: mediaKey,
		SHA: fileSHA256, EncSHA: fileEncSHA256, Length: fileLength,
		Direct: extractMediaDirectPath(msg.Message), Source: "live",
	})
	if err != nil {
		logger.Warnf("Failed to store message: %v", err)
		diagnostic("store_message", "failed")
	} else {
		// Best effort bounded metadata lookup, only after durable receipt.
		if name=="" {
			name=GetChatName(client,messageStore,msg.Info.Chat,chatJID,nil,sender,logger)
			if name!="" {_=messageStore.StoreChat(chatJID,name,msg.Info.Timestamp)}
		}
		// Log message reception
		timestamp := msg.Info.Timestamp.Format("2006-01-02 15:04:05")
		direction := "←"
		if msg.Info.IsFromMe {
			direction = "→"
		}

		// Log based on message type
		if mediaType != "" {
			_ = fmt.Sprintf("[%s] %s %s: [%s: %s] %s\n", timestamp, direction, sender, mediaType, filename, content)
		} else if content != "" {
			_ = fmt.Sprintf("[%s] %s %s: %s\n", timestamp, direction, sender, content)
		}
	}
}

// DownloadMediaRequest represents the request body for the download media API
type DownloadMediaRequest struct {
	MessageID string `json:"message_id"`
	ChatJID   string `json:"chat_jid"`
}

// DownloadMediaResponse represents the response for the download media API
type DownloadMediaResponse struct {
	MediaType string `json:"media_type,omitempty"`
	Success  bool   `json:"success"`
	Message  string `json:"message"`
	Filename string `json:"filename,omitempty"`
	Path     string `json:"path,omitempty"`
}

// Store additional media info in the database
func (store *MessageStore) StoreMediaInfo(id, chatJID, url string, mediaKey, fileSHA256, fileEncSHA256 []byte, fileLength uint64) error {
	_, err := store.db.Exec(
		"UPDATE messages SET url = ?, media_key = ?, file_sha256 = ?, file_enc_sha256 = ?, file_length = ? WHERE id = ? AND chat_jid = ?",
		url, mediaKey, fileSHA256, fileEncSHA256, fileLength, id, chatJID,
	)
	return err
}

// Get media info from the database
func (store *MessageStore) GetMediaInfo(id, chatJID string) (string, string, string, []byte, []byte, []byte, uint64, error) {
	var mediaType, filename, url string
	var mediaKey, fileSHA256, fileEncSHA256 []byte
	var fileLength uint64

	err := store.db.QueryRow(
		"SELECT media_type, filename, url, media_key, file_sha256, file_enc_sha256, file_length FROM messages WHERE id = ? AND chat_jid = ?",
		id, chatJID,
	).Scan(&mediaType, &filename, &url, &mediaKey, &fileSHA256, &fileEncSHA256, &fileLength)

	return mediaType, filename, url, mediaKey, fileSHA256, fileEncSHA256, fileLength, err
}

// MediaDownloader implements the whatsmeow.DownloadableMessage interface
type MediaDownloader struct {
	URL           string
	DirectPath    string
	MediaKey      []byte
	FileLength    uint64
	FileSHA256    []byte
	FileEncSHA256 []byte
	MediaType     whatsmeow.MediaType
}

// GetDirectPath implements the DownloadableMessage interface
func (d *MediaDownloader) GetDirectPath() string {
	return d.DirectPath
}

// GetURL implements the DownloadableMessage interface
func (d *MediaDownloader) GetURL() string {
	return d.URL
}

// GetMediaKey implements the DownloadableMessage interface
func (d *MediaDownloader) GetMediaKey() []byte {
	return d.MediaKey
}

// GetFileLength implements the DownloadableMessage interface
func (d *MediaDownloader) GetFileLength() uint64 {
	return d.FileLength
}

// GetFileSHA256 implements the DownloadableMessage interface
func (d *MediaDownloader) GetFileSHA256() []byte {
	return d.FileSHA256
}

// GetFileEncSHA256 implements the DownloadableMessage interface
func (d *MediaDownloader) GetFileEncSHA256() []byte {
	return d.FileEncSHA256
}

// GetMediaType implements the DownloadableMessage interface
func (d *MediaDownloader) GetMediaType() whatsmeow.MediaType {
	return d.MediaType
}

// Function to download media from a message
func downloadMedia(client *whatsmeow.Client, messageStore *MessageStore, messageID, chatJID string) (bool, string, string, string, error) {
	// Query the database for the message
	var mediaType, filename, url string
	var mediaKey, fileSHA256, fileEncSHA256 []byte
	var fileLength uint64
	var err error

	// First, check if we already have this file
	chatHash := sha256.Sum256([]byte(chatJID))
	messageHash := sha256.Sum256([]byte(messageID))
	chatDir := filepath.Join("store", "media", fmt.Sprintf("%x", chatHash[:12]), fmt.Sprintf("%x", messageHash[:12]))
	localPath := ""

	// Get media info from the database
	mediaType, filename, url, mediaKey, fileSHA256, fileEncSHA256, fileLength, err = messageStore.GetMediaInfo(messageID, chatJID)

	if err != nil {
		// Try to get basic info if extended info isn't available
		err = messageStore.db.QueryRow(
			"SELECT media_type, filename FROM messages WHERE id = ? AND chat_jid = ?",
			messageID, chatJID,
		).Scan(&mediaType, &filename)

		if err != nil {
			return false, "", "", "", fmt.Errorf("failed to find message: %v", err)
		}
	}

	// View-once media is never exposed, including cached files.
	if strings.HasPrefix(mediaType, "view_once_") { return false, "", "", "", fmt.Errorf("view-once media unavailable") }
	// Check if this is a media message
	if mediaType == "" {
		return false, "", "", "", fmt.Errorf("not a media message")
	}

	// Create directory for the chat if it doesn't exist
	if err := os.MkdirAll(chatDir, 0700); err != nil {
		return false, "", "", "", fmt.Errorf("failed to create chat directory: %v", err)
	}

	// A document name is untrusted; each message has an isolated cache.
	filename = safeMediaFilename(filename)
	localPath = filepath.Join(chatDir, filename)

	// Get absolute path
	absPath, err := filepath.Abs(localPath)
	if err != nil {
		return false, "", "", "", fmt.Errorf("failed to get absolute path: %v", err)
	}

	// Check if file already exists
	if cached, readErr := os.ReadFile(localPath); readErr == nil {
		digest := sha256.Sum256(cached)
		if len(cached) > 0 && (fileLength == 0 || uint64(len(cached)) == fileLength) && len(fileSHA256) == sha256.Size && bytes.Equal(digest[:], fileSHA256) {
			diagnostic("media_cache", "verified")
			return true, mediaType, filename, absPath, nil
		}
		diagnostic("media_cache", "invalid")
	}

	// Extract direct path from URL
	directPath := ""
	if err := messageStore.db.QueryRow("SELECT COALESCE(direct_path, '') FROM messages WHERE id=? AND chat_jid=?", messageID, chatJID).Scan(&directPath); err != nil {
		return false, "", "", "", fmt.Errorf("media metadata lookup: %w", err)
	}
	if directPath == "" {
		directPath = extractDirectPathFromURL(url)
	}

	if (url == "" && directPath == "") || len(mediaKey) != 32 || len(fileSHA256) != 32 || len(fileEncSHA256) != 32 || fileLength == 0 {
		return false, "", "", "", fmt.Errorf("incomplete media metadata: location=%t key=%t plaintext_hash=%t encrypted_hash=%t length=%t", url != "" || directPath != "", len(mediaKey) == 32, len(fileSHA256) == 32, len(fileEncSHA256) == 32, fileLength > 0)
	}
	// Create a downloader that implements DownloadableMessage
	var waMediaType whatsmeow.MediaType
	switch mediaType {
	case "image":
		waMediaType = whatsmeow.MediaImage
	case "video":
		waMediaType = whatsmeow.MediaVideo
	case "audio":
		waMediaType = whatsmeow.MediaAudio
	case "document":
		waMediaType = whatsmeow.MediaDocument
	default:
		return false, "", "", "", fmt.Errorf("unsupported media type: %s", mediaType)
	}

	downloader := &MediaDownloader{
		URL:           url,
		DirectPath:    directPath,
		MediaKey:      mediaKey,
		FileLength:    fileLength,
		FileSHA256:    fileSHA256,
		FileEncSHA256: fileEncSHA256,
		MediaType:     waMediaType,
	}

	// Download the media using whatsmeow client
	downloadContext, cancelDownload := context.WithTimeout(context.Background(), 50*time.Second)
	defer cancelDownload()
	mediaData, err := client.Download(downloadContext, downloader)
	if err != nil && downloader.DirectPath != "" && downloader.URL != "" {
		diagnostic("media_cdn", "direct_path_fallback")
		downloader.URL = ""
		mediaData, err = client.Download(downloadContext, downloader)
	}
	if err != nil && (strings.Contains(err.Error(), "403") || strings.Contains(err.Error(), "404") || strings.Contains(err.Error(), "410")) {
		mediaData, err = retryMediaFromPhone(downloadContext, client, messageStore, chatJID, messageID, downloader)
	}
	if err != nil {
		return false, "", "", "", fmt.Errorf("failed to download media: %v", err)
	}

	// Save the downloaded media to file
	tmp, err := os.CreateTemp(chatDir, ".media-*")
	if err != nil {
		return false, "", "", "", err
	}
	tmpName := tmp.Name()
	defer os.Remove(tmpName)
	if _, err = tmp.Write(mediaData); err != nil {
		tmp.Close()
		return false, "", "", "", err
	}
	if err = tmp.Close(); err != nil {
		return false, "", "", "", err
	}
	if err := os.Rename(tmpName, localPath); err != nil {
		return false, "", "", "", fmt.Errorf("failed to save media file: %v", err)
	}

	_ = fmt.Sprintf("Successfully downloaded %s media to %s (%d bytes)\n", mediaType, absPath, len(mediaData))
	return true, mediaType, filename, absPath, nil
}

// Extract direct path from a WhatsApp media URL
func extractDirectPathFromURL(raw string) string {
	parsed, err := url.Parse(raw)
	if err != nil || parsed.Path == "" {
		return ""
	}
	if parsed.IsAbs() && parsed.Scheme != "https" {
		return ""
	}
	if !strings.HasPrefix(parsed.Path, "/") {
		return ""
	}
	return parsed.RequestURI()
}

// Start a REST API server to expose the WhatsApp client functionality
func startRESTServer(client *whatsmeow.Client, messageStore *MessageStore, port int) {
	registerExtended(client)
	http.HandleFunc("/api/health", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]interface{}{"connected": client.IsConnected() && client.IsLoggedIn(), "qr_ready": pairingReady.Load(), "last_connected": bridgeLastConnected.Load(), "last_event": bridgeLastEvent.Load(), "last_history_sync": bridgeLastHistory.Load(), "history_complete": false, "receipt_recovery":receiptHealth()})
	})

	// Fetch existing WhatsApp read-state, never mark any messages read.
	http.HandleFunc("/api/refresh-read-state", func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost {
			http.Error(w, "Method not allowed", 405)
			return
		}
		if !client.IsConnected() {
			http.Error(w, "Disconnected", 503)
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 30*time.Second)
		defer cancel()
		if err := client.FetchAppState(ctx, appstate.WAPatchRegularLow, true, false); err != nil {
			http.Error(w, "Read-state sync failed", 502)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]bool{"synced": true, "read_receipts_sent": false})
	})

	// /api/send is a compatibility alias for the authenticated Extended sender.
	// Handler for downloading media
	http.HandleFunc("/api/download", func(w http.ResponseWriter, r *http.Request) {
		// Only allow POST requests
		if r.Method != http.MethodPost {
			http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
			return
		}

		// Parse the request body
		var req DownloadMediaRequest
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			http.Error(w, "Invalid request format", http.StatusBadRequest)
			return
		}

		// Validate request
		if req.MessageID == "" || req.ChatJID == "" {
			http.Error(w, "Message ID and Chat JID are required", http.StatusBadRequest)
			return
		}

		// Download the media
		success, mediaType, filename, path, err := downloadMedia(client, messageStore, req.MessageID, req.ChatJID)

		// Set response headers
		w.Header().Set("Content-Type", "application/json")

		// Handle download result
		if !success || err != nil {
			errMsg := "Unknown error"
			if err != nil {
				errMsg = err.Error()
			}

			w.WriteHeader(http.StatusInternalServerError)
			json.NewEncoder(w).Encode(DownloadMediaResponse{
				Success: false,
				Message: fmt.Sprintf("Failed to download media: %s", errMsg),
			})
			return
		}

		// Send successful response
		json.NewEncoder(w).Encode(DownloadMediaResponse{
			Success:  true,
			Message:  fmt.Sprintf("Successfully downloaded %s media", mediaType),
			MediaType: mediaType,
			Filename: filename,
			Path:     path,
		})
	})

	// Start the server
	host := os.Getenv("API_BIND_HOST")
	if host == "" {
		host = "127.0.0.1"
	}
	serverAddr := fmt.Sprintf("%s:%d", host, port)
	fmt.Printf("Starting REST API server on %s...\n", serverAddr)

	// Run server in a goroutine so it doesn't block
	go func() {
		if err := http.ListenAndServe(serverAddr, authenticatedBridge(http.DefaultServeMux)); err != nil {
			fmt.Printf("REST API server error: %v\n", err)
		}
	}()
}

func main() {
	// Set up logger
	logger := waLog.Noop
	logger.Infof("Starting WhatsApp client...")

	// Create database connection for storing session data
	dbLog := waLog.Noop

	// Create directory for database if it doesn't exist
	if err := os.MkdirAll("store", 0755); err != nil {
		logger.Errorf("Failed to create store directory: %v", err)
		return
	}

	container, err := sqlstore.New(context.Background(), "sqlite3", "file:store/whatsapp.db?_foreign_keys=on", dbLog)
	if err != nil {
		logger.Errorf("Failed to connect to database: %v", err)
		return
	}

	// Get device store - This contains session information
	deviceStore, err := container.GetFirstDevice(context.Background())
	if err != nil {
		if err == sql.ErrNoRows {
			// No device exists, create one
			deviceStore = container.NewDevice()
			logger.Infof("Created new device")
		} else {
			logger.Errorf("Failed to get device: %v", err)
			return
		}
	}

	// Create client instance
	client := whatsmeow.NewClient(deviceStore, logger)
	client.EmitAppStateEventsOnFullSync = true
	client.EnableAutoReconnect = true
	client.InitialAutoReconnect = true
	if client == nil {
		logger.Errorf("Failed to create WhatsApp client")
		return
	}

	// Initialize message store
	messageStore, err := NewMessageStore()
	if err != nil {
		logger.Errorf("Failed to initialize message store: %v", err)
		return
	}
	defer messageStore.Close()
	go messageStore.recoverReceipts()

	// Setup event handling for messages and history sync
	client.AddEventHandler(func(evt interface{}) {
		switch v := evt.(type) {
		case *events.Message:
			bridgeLastEvent.Store(time.Now().Unix())
			// Process regular messages
			handleMessage(client, messageStore, v, logger)

		case *events.UndecryptableMessage:
			if v.IsUnavailable && v.UnavailableType == events.UnavailableTypeViewOnce {
				bridgeLastEvent.Store(time.Now().Unix())
				if err := storeViewOnceUnavailable(messageStore, v.Info); err != nil {
					diagnostic("view_once_metadata", "error")
				} else {
					diagnostic("view_once_metadata", "ok")
				}
			}
		case *events.MarkChatAsRead:
			messageStore.observeMarkRead(v)
		case *events.Receipt:
			messageStore.observeReceipt(v)
		case *events.HistorySync:
			bridgeLastHistory.Store(time.Now().Unix())
			diagnostic("sync", "ok")
			// Process history sync events
			handleHistorySync(client, messageStore, v, logger)

		case *events.Connected:
			bridgeLastConnected.Store(time.Now().Unix())
			diagnostic("connected", "ok")

		case *events.LoggedOut:
			logger.Warnf("Device logged out, please scan QR code to log in again")
		}
	})

	// Create channel to track connection success
	connected := make(chan bool, 1)

	go connectionWatchdog(client)

	// Start the loopback API early so health can report pairing state.
	startRESTServer(client, messageStore, 8080)

	// Connect to WhatsApp
	if client.Store.ID == nil {
		if os.Getenv("REQUIRE_EXISTING_SESSION") == "true" {
			panic("Existing WhatsApp session required; pairing is disabled")
		}
		// No ID stored, this is a new client, need to pair with phone
		qrChan, _ := client.GetQRChannel(context.Background())
		err = client.Connect()
		if err != nil {
			logger.Errorf("Failed to connect: %v", err)
			return
		}

		// Print QR code for pairing with phone
		for evt := range qrChan {
			if evt.Event == "code" {
				pairingReady.Store(true)
				fmt.Println("\nScan this QR code with your WhatsApp app:")
				qrterminal.GenerateHalfBlock(evt.Code, qrterminal.L, os.Stdout)
			} else if evt.Event == "success" {
				pairingReady.Store(false)
				connected <- true
				break
			}
		}

		// Wait for connection
		select {
		case <-connected:
			fmt.Println("\nSuccessfully connected and authenticated!")
        if os.Getenv("COPILOT_PAIR_ONLY") == "1" {
            client.Disconnect()
            if err := os.WriteFile("/data/state/paired", []byte("paired\n"), 0600); err != nil {
                panic(err)
            }
            return
        }
		case <-time.After(3 * time.Minute):
			logger.Errorf("Timeout waiting for QR code scan")
			return
		}
	} else {
		if os.Getenv("COPILOT_PAIR_ONLY") == "1" {
            if err := os.WriteFile("/data/state/paired", []byte("paired\n"), 0600); err != nil {
                panic(err)
            }
            return
        }
        // Already logged in, just connect
		err = client.Connect()
		if err != nil {
			logger.Errorf("Failed to connect: %v", err)
			return
		}
		connected <- true
	}

	// Wait a moment for connection to stabilize
	time.Sleep(2 * time.Second)

	if !client.IsConnected() {
		logger.Errorf("Failed to establish stable connection")
		return
	}

	fmt.Println("\n✓ Connected to WhatsApp! Type 'help' for commands.")

	// REST API already running on loopback.

	// Create a channel to keep the main goroutine alive
	exitChan := make(chan os.Signal, 1)
	signal.Notify(exitChan, syscall.SIGINT, syscall.SIGTERM)

	fmt.Println("REST server is running. Press Ctrl+C to disconnect and exit.")

	// Wait for termination signal
	<-exitChan

	fmt.Println("Disconnecting...")
	// Disconnect client
	client.Disconnect()
}

// GetChatName determines the appropriate name for a chat based on JID and other info
func GetChatName(client *whatsmeow.Client, messageStore *MessageStore, jid types.JID, chatJID string, conversation interface{}, sender string, logger waLog.Logger) string {
	// First, check if chat already exists in database with a name
	var existingName string
	err := messageStore.db.QueryRow("SELECT name FROM chats WHERE jid = ?", chatJID).Scan(&existingName)
	if err == nil && existingName != "" {
		// Chat exists with a name, use that
		logger.Infof("Using existing chat name for %s: %s", chatJID, existingName)
		return existingName
	}

	// Need to determine chat name
	var name string

	if jid.Server == "g.us" {
		// This is a group chat
		logger.Infof("Getting name for group: %s", chatJID)

		// Use conversation data if provided (from history sync)
		if conversation != nil {
			// Extract name from conversation if available
			// This uses type assertions to handle different possible types
			var displayName, convName *string
			// Try to extract the fields we care about regardless of the exact type
			v := reflect.ValueOf(conversation)
			if v.Kind() == reflect.Ptr && !v.IsNil() {
				v = v.Elem()

				// Try to find DisplayName field
				if displayNameField := v.FieldByName("DisplayName"); displayNameField.IsValid() && displayNameField.Kind() == reflect.Ptr && !displayNameField.IsNil() {
					dn := displayNameField.Elem().String()
					displayName = &dn
				}

				// Try to find Name field
				if nameField := v.FieldByName("Name"); nameField.IsValid() && nameField.Kind() == reflect.Ptr && !nameField.IsNil() {
					n := nameField.Elem().String()
					convName = &n
				}
			}

			// Use the name we found
			if displayName != nil && *displayName != "" {
				name = *displayName
			} else if convName != nil && *convName != "" {
				name = *convName
			}
		}

		// If we didn't get a name, try group info
		if name == "" {
			ctx,cancel:=context.WithTimeout(context.Background(),3*time.Second)
			groupInfo, err := client.GetGroupInfo(ctx, jid)
			cancel()
			if err == nil && groupInfo.Name != "" {
				name = groupInfo.Name
			} else {
				// Fallback name for groups
				name = fmt.Sprintf("Group %s", jid.User)
			}
		}

		logger.Infof("Using group name: %s", name)
	} else {
		// This is an individual contact
		logger.Infof("Getting name for contact: %s", chatJID)

		// Just use contact info (full name)
		contact, err := client.Store.Contacts.GetContact(context.Background(), jid)
		if err == nil && contact.FullName != "" {
			name = contact.FullName
		} else if sender != "" {
			// Fallback to sender
			name = sender
		} else {
			// Last fallback to JID
			name = jid.User
		}

		logger.Infof("Using contact name: %s", name)
	}

	return name
}

// Handle history sync events
func handleHistorySync(client *whatsmeow.Client, messageStore *MessageStore, historySync *events.HistorySync, logger waLog.Logger) {
	fmt.Printf("Received history sync event with %d conversations\n", len(historySync.Data.Conversations))

	syncedCount := 0
	for _, conversation := range historySync.Data.Conversations {
		// Parse JID from the conversation
		if conversation.ID == nil {
			continue
		}

		chatJID := *conversation.ID
		if conversation.UnreadCount != nil || conversation.MarkedAsUnread != nil {
			var n interface{}
			var marked interface{}
			if conversation.UnreadCount != nil {
				n = int64(conversation.GetUnreadCount())
			}
			if conversation.MarkedAsUnread != nil {
				marked = conversation.GetMarkedAsUnread()
			}
			messageStore.observeReadState(chatJID, n, marked, "history_sync", 0)
		}

		// Try to parse the JID
		jid, err := types.ParseJID(chatJID)
		if err != nil {
			logger.Warnf("Failed to parse JID %s: %v", chatJID, err)
			continue
		}

		// Get appropriate chat name by passing the history sync conversation directly
		name := GetChatName(client, messageStore, jid, chatJID, conversation, "", logger)

		// Process messages
		messages := conversation.Messages
		if len(messages) > 0 {
			// Update chat with latest message timestamp
			latestMsg := messages[0]
			if latestMsg == nil || latestMsg.Message == nil {
				continue
			}

			// Get timestamp from message info
			timestamp := time.Time{}
			if ts := latestMsg.Message.GetMessageTimestamp(); ts != 0 {
				timestamp = time.Unix(int64(ts), 0)
			} else {
				continue
			}

			messageStore.StoreChat(chatJID, name, timestamp)

			// Store messages
			for _, msg := range messages {
				if msg == nil || msg.Message == nil {
					continue
				}

				// The live and history paths must use the same caption extractor.
				content := extractTextContent(msg.Message.Message)

				// Extract media info
				var mediaType, filename, url string
				var mediaKey, fileSHA256, fileEncSHA256 []byte
				var fileLength uint64

				if msg.Message.Message != nil {
					mediaType, filename, url, mediaKey, fileSHA256, fileEncSHA256, fileLength = extractMediaInfo(msg.Message.Message)
					if strings.HasPrefix(mediaType, "view_once_") {
						content = viewOnceLabel(mediaType)
					}
				}

				// Log the message content for debugging
				// Private message content is not logged.

				// Skip messages with no content and no media
				if content == "" && mediaType == "" {
					continue
				}

				// Determine sender
				var sender string
				isFromMe := false
				if msg.Message.Key != nil {
					if msg.Message.Key.FromMe != nil {
						isFromMe = *msg.Message.Key.FromMe
					}
					if !isFromMe && msg.Message.Key.Participant != nil && *msg.Message.Key.Participant != "" {
						sender = *msg.Message.Key.Participant
					} else if isFromMe {
						sender = client.Store.ID.User
					} else {
						sender = jid.User
					}
				} else {
					sender = jid.User
				}

				// Store message
				msgID := ""
				if msg.Message.Key != nil && msg.Message.Key.ID != nil {
					msgID = *msg.Message.Key.ID
				}

				// Get message timestamp
				timestamp := time.Time{}
				if ts := msg.Message.GetMessageTimestamp(); ts != 0 {
					timestamp = time.Unix(int64(ts), 0)
				} else {
					continue
				}

				err = messageStore.receive(receiveRecord{
					ID:msgID, Chat:chatJID, Sender:sender, SenderFull:sender, Name:name,
					At:timestamp, FromMe:isFromMe, Content:content, MediaType:mediaType,
					Filename:filename, URL:url, MediaKey:mediaKey,SHA:fileSHA256,EncSHA:fileEncSHA256,
					Length:fileLength,Direct:extractMediaDirectPath(msg.Message.Message),Source:"history",
				})
				if err != nil {
					logger.Warnf("Failed to store history message: %v", err)
					diagnostic("store_history_message", "failed")
				} else {
					syncedCount++
					// Receipt attention is recorded by receive().
				}
			}
		}
	}

	fmt.Printf("History sync complete. Stored %d messages.\n", syncedCount)
}

// Request history sync from the server
func requestHistorySync(client *whatsmeow.Client) {
	if client == nil {
		fmt.Println("Client is not initialized. Cannot request history sync.")
		return
	}

	if !client.IsConnected() {
		fmt.Println("Client is not connected. Please ensure you are connected to WhatsApp first.")
		return
	}

	if client.Store.ID == nil {
		fmt.Println("Client is not logged in. Please scan the QR code first.")
		return
	}

	// Build and send a history sync request
	historyMsg := client.BuildHistorySyncRequest(nil, 100)
	if historyMsg == nil {
		fmt.Println("Failed to build history sync request.")
		return
	}

	_, err := client.SendMessage(context.Background(), types.JID{
		Server: "s.whatsapp.net",
		User:   "status",
	}, historyMsg)

	if err != nil {
		fmt.Printf("Failed to request history sync: %v\n", err)
	} else {
		fmt.Println("History sync requested. Waiting for server response...")
	}
}

// analyzeOggOpus tries to extract duration and generate a simple waveform from an Ogg Opus file
func analyzeOggOpus(data []byte) (duration uint32, waveform []byte, err error) {
	// Try to detect if this is a valid Ogg file by checking for the "OggS" signature
	// at the beginning of the file
	if len(data) < 4 || string(data[0:4]) != "OggS" {
		return 0, nil, fmt.Errorf("not a valid Ogg file (missing OggS signature)")
	}

	// Parse Ogg pages to find the last page with a valid granule position
	var lastGranule uint64
	var sampleRate uint32 = 48000 // Default Opus sample rate
	var preSkip uint16 = 0
	var foundOpusHead bool

	// Scan through the file looking for Ogg pages
	for i := 0; i < len(data); {
		// Check if we have enough data to read Ogg page header
		if i+27 >= len(data) {
			break
		}

		// Verify Ogg page signature
		if string(data[i:i+4]) != "OggS" {
			// Skip until next potential page
			i++
			continue
		}

		// Extract header fields
		granulePos := binary.LittleEndian.Uint64(data[i+6 : i+14])
		pageSeqNum := binary.LittleEndian.Uint32(data[i+18 : i+22])
		numSegments := int(data[i+26])

		// Extract segment table
		if i+27+numSegments >= len(data) {
			break
		}
		segmentTable := data[i+27 : i+27+numSegments]

		// Calculate page size
		pageSize := 27 + numSegments
		for _, segLen := range segmentTable {
			pageSize += int(segLen)
		}

		// Check if we're looking at an OpusHead packet (should be in first few pages)
		if !foundOpusHead && pageSeqNum <= 1 {
			// Look for "OpusHead" marker in this page
			pageData := data[i : i+pageSize]
			headPos := bytes.Index(pageData, []byte("OpusHead"))
			if headPos >= 0 && headPos+12 < len(pageData) {
				// Found OpusHead, extract sample rate and pre-skip
				// OpusHead format: Magic(8) + Version(1) + Channels(1) + PreSkip(2) + SampleRate(4) + ...
				headPos += 8 // Skip "OpusHead" marker
				// PreSkip is 2 bytes at offset 10
				if headPos+12 <= len(pageData) {
					preSkip = binary.LittleEndian.Uint16(pageData[headPos+10 : headPos+12])
					sampleRate = binary.LittleEndian.Uint32(pageData[headPos+12 : headPos+16])
					foundOpusHead = true
					fmt.Printf("Found OpusHead: sampleRate=%d, preSkip=%d\n", sampleRate, preSkip)
				}
			}
		}

		// Keep track of last valid granule position
		if granulePos != 0 {
			lastGranule = granulePos
		}

		// Move to next page
		i += pageSize
	}

	if !foundOpusHead {
		fmt.Println("Warning: OpusHead not found, using default values")
	}

	// Calculate duration based on granule position
	if lastGranule > 0 {
		// Formula for duration: (lastGranule - preSkip) / sampleRate
		durationSeconds := float64(lastGranule-uint64(preSkip)) / float64(sampleRate)
		duration = uint32(math.Ceil(durationSeconds))
		fmt.Printf("Calculated Opus duration from granule: %f seconds (lastGranule=%d)\n",
			durationSeconds, lastGranule)
	} else {
		// Fallback to rough estimation if granule position not found
		fmt.Println("Warning: No valid granule position found, using estimation")
		durationEstimate := float64(len(data)) / 2000.0 // Very rough approximation
		duration = uint32(durationEstimate)
	}

	// Make sure we have a reasonable duration (at least 1 second, at most 300 seconds)
	if duration < 1 {
		duration = 1
	} else if duration > 300 {
		duration = 300
	}

	// Generate waveform
	waveform = placeholderWaveform(duration)

	fmt.Printf("Ogg Opus analysis: size=%d bytes, calculated duration=%d sec, waveform=%d bytes\n",
		len(data), duration, len(waveform))

	return duration, waveform, nil
}

// min returns the smaller of x or y
func min(x, y int) int {
	if x < y {
		return x
	}
	return y
}

// placeholderWaveform generates a synthetic waveform for WhatsApp voice messages
// that appears natural with some variability based on the duration
func placeholderWaveform(duration uint32) []byte {
	// WhatsApp expects a 64-byte waveform for voice messages
	const waveformLength = 64
	waveform := make([]byte, waveformLength)

	// Seed the random number generator for consistent results with the same duration
	rand.Seed(int64(duration))

	// Create a more natural looking waveform with some patterns and variability
	// rather than completely random values

	// Base amplitude and frequency - longer messages get faster frequency
	baseAmplitude := 35.0
	frequencyFactor := float64(min(int(duration), 120)) / 30.0

	for i := range waveform {
		// Position in the waveform (normalized 0-1)
		pos := float64(i) / float64(waveformLength)

		// Create a wave pattern with some randomness
		// Use multiple sine waves of different frequencies for more natural look
		val := baseAmplitude * math.Sin(pos*math.Pi*frequencyFactor*8)
		val += (baseAmplitude / 2) * math.Sin(pos*math.Pi*frequencyFactor*16)

		// Add some randomness to make it look more natural
		val += (rand.Float64() - 0.5) * 15

		// Add some fade-in and fade-out effects
		fadeInOut := math.Sin(pos * math.Pi)
		val = val * (0.7 + 0.3*fadeInOut)

		// Center around 50 (typical voice baseline)
		val = val + 50

		// Ensure values stay within WhatsApp's expected range (0-100)
		if val < 0 {
			val = 0
		} else if val > 100 {
			val = 100
		}

		waveform[i] = byte(val)
	}

	return waveform
}

func safeMediaFilename(name string) string {
	name = filepath.Base(strings.ReplaceAll(name, "\\", "/"))
	if name == "." || name == "/" || name == "" || name == ".." {
		return "attachment.bin"
	}
	return name
}

// Ask the linked phone to refresh an expired attachment URL. This does not send a chat message.
func retryMediaFromPhone(ctx context.Context, client *whatsmeow.Client, store *MessageStore, chatID, messageID string, downloader *MediaDownloader) ([]byte, error) {
	chat, err := types.ParseJID(chatID)
	if err != nil {
		return nil, err
	}
	var sender string
	var fromMe bool
	if err = store.db.QueryRow("SELECT sender,is_from_me FROM messages WHERE id=? AND chat_jid=?", messageID, chatID).Scan(&sender, &fromMe); err != nil {
		return nil, err
	}
	if !strings.Contains(sender, "@") {
		sender += "@s.whatsapp.net"
	}
	senderJID, err := types.ParseJID(sender)
	if err != nil {
		return nil, err
	}
	info := types.MessageInfo{MessageSource: types.MessageSource{Chat: chat, Sender: senderJID, IsFromMe: fromMe, IsGroup: chat.Server == types.GroupServer}, ID: messageID}
	paths := make(chan string, 1)
	handler := client.AddEventHandler(func(raw any) {
		evt, ok := raw.(*events.MediaRetry)
		if !ok || evt.MessageID != messageID || evt.ChatID != chat {
			return
		}
		retry, decodeErr := whatsmeow.DecryptMediaRetryNotification(evt, downloader.MediaKey)
		path := ""
		if decodeErr == nil {
			path = retry.GetDirectPath()
		}
		select {
		case paths <- path:
		default:
		}
	})
	defer client.RemoveEventHandler(handler)
	if err = client.SendMediaRetryReceipt(ctx, &info, downloader.MediaKey); err != nil {
		return nil, fmt.Errorf("attachment refresh unavailable: %w", err)
	}
	select {
	case path := <-paths:
		if path == "" {
			return nil, fmt.Errorf("linked phone could not recover attachment")
		}
		downloader.URL = ""
		downloader.DirectPath = path
		data, err := client.Download(ctx, downloader)
		if err != nil {
			diagnostic("media_refresh", "download_failed")
			return nil, err
		}
		if _, err = store.db.Exec("UPDATE messages SET direct_path=? WHERE id=? AND chat_jid=?", path, messageID, chatID); err != nil {
			return nil, fmt.Errorf("persist refreshed media metadata: %w", err)
		}
		diagnostic("media_refresh", "recovered")
		return data, nil
	case <-time.After(15 * time.Second):
		return nil, fmt.Errorf("linked phone attachment refresh timed out")
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}
