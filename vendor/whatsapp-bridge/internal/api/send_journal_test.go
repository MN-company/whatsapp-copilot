package api

import (
	"bytes"
	"database/sql"
	"encoding/json"
	_ "github.com/mattn/go-sqlite3"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
	"whatsapp-client/internal/database"
	bridgeTypes "whatsapp-client/internal/types"
)

func TestSendJournalReservationSurvivesCrashWithoutRedispatch(t *testing.T) {
	db, err := sql.Open("sqlite3", t.TempDir()+"/journal.db")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	j, err := newSendJournal(db)
	if err != nil {
		t.Fatal(err)
	}
	req := bridgeTypes.SendMessageRequest{RequestID: "synthetic-001", Recipient: "1@s.whatsapp.net", Message: "synthetic"}
	fresh, _, _, err := j.reserve(req.RequestID, req)
	if err != nil || !fresh {
		t.Fatal(fresh, err)
	}
	restarted, _ := newSendJournal(db)
	fresh, state, _, err := restarted.reserve(req.RequestID, req)
	if err != nil || fresh || state != "dispatching" {
		t.Fatal(fresh, state, err)
	}
	ack := bridgeTypes.SendMessageResponse{Success: true, MessageID: "server-id", Timestamp: time.Now(), LocalStored: true}
	if err = j.finish(req.RequestID, "sent", ack); err != nil {
		t.Fatal(err)
	}
	fresh, state, response, err := restarted.reserve(req.RequestID, req)
	if err != nil || fresh || state != "sent" || response == "" {
		t.Fatal(fresh, state, response, err)
	}
	req.Message = "different"
	if _, _, _, err = j.reserve(req.RequestID, req); err != errOperationConflict {
		t.Fatal(err)
	}
}

func TestHTTPReplayAndUncertainReservationNeverTouchClient(t *testing.T) {
	t.Chdir(t.TempDir())
	store, err := database.NewMessageStore()
	if err != nil {
		t.Fatal(err)
	}
	defer store.Close()
	db := store.GetDB()
	j, _ := newSendJournal(db)
	req := bridgeTypes.SendMessageRequest{RequestID: "synthetic-replay", Recipient: "1@s.whatsapp.net", Message: "synthetic"}
	j.reserve(req.RequestID, req)
	j.finish(req.RequestID, "sent", bridgeTypes.SendMessageResponse{Success: true, MessageID: "server-id", LocalStored: true})
	// The nil client makes any accidental network dispatch panic, so the cached path is exercised directly.
	server := &Server{messageStore: store}
	body, _ := json.Marshal(req)
	r := httptest.NewRequest("POST", "/api/extended/send", bytes.NewReader(body))
	w := httptest.NewRecorder()
	server.handleSendMessage(w, r)
	if w.Code != 200 || !strings.Contains(w.Body.String(), "server-id") {
		t.Fatal(w.Code, w.Body.String())
	}
	req.RequestID = "synthetic-crashed"
	j.reserve(req.RequestID, req)
	body, _ = json.Marshal(req)
	w = httptest.NewRecorder()
	server.handleSendMessage(w, httptest.NewRequest("POST", "/api/extended/send", bytes.NewReader(body)))
	if w.Code != 409 {
		t.Fatal(w.Code)
	}
}
