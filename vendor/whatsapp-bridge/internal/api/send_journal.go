package api

import (
	"crypto/sha256"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"regexp"
	"time"

	bridgeTypes "whatsapp-client/internal/types"
)

var validOperationID = regexp.MustCompile(`^[A-Za-z0-9_.:-]{8,128}$`)
var errOperationConflict = errors.New("request_id already used for different content")

type sendJournal struct{ db *sql.DB }

func newSendJournal(db *sql.DB) (*sendJournal, error) {
	_, err := db.Exec(`CREATE TABLE IF NOT EXISTS send_operations(request_id TEXT PRIMARY KEY,payload_hash TEXT NOT NULL,payload TEXT NOT NULL,state TEXT NOT NULL,result TEXT,updated INTEGER NOT NULL)`)
	return &sendJournal{db}, err
}

// Reserve before network I/O. A crashed reservation is never automatically dispatched again.
func (j *sendJournal) reserve(id string, req bridgeTypes.SendMessageRequest) (bool, string, string, error) {
	payload, err := json.Marshal(req)
	if err != nil {
		return false, "", "", err
	}
	hash := fmt.Sprintf("%x", sha256.Sum256(payload))
	tx, err := j.db.Begin()
	if err != nil {
		return false, "", "", err
	}
	defer tx.Rollback()
	result, err := tx.Exec(`INSERT OR IGNORE INTO send_operations VALUES(?,?,?,'dispatching',NULL,?)`, id, hash, string(payload), time.Now().Unix())
	if err != nil {
		return false, "", "", err
	}
	n, _ := result.RowsAffected()
	var previousHash, state string
	var response sql.NullString
	if err = tx.QueryRow(`SELECT payload_hash,state,result FROM send_operations WHERE request_id=?`, id).Scan(&previousHash, &state, &response); err != nil {
		return false, "", "", err
	}
	if previousHash != hash {
		return false, "", "", errOperationConflict
	}
	if err = tx.Commit(); err != nil {
		return false, "", "", err
	}
	return n == 1, state, response.String, nil
}
func (j *sendJournal) finish(id, state string, response bridgeTypes.SendMessageResponse) error {
	data, err := json.Marshal(response)
	if err != nil {
		return err
	}
	_, err = j.db.Exec(`UPDATE send_operations SET state=?,result=?,updated=? WHERE request_id=?`, state, string(data), time.Now().Unix(), id)
	return err
}
func (s *Server) handleOperationStatus(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		SendJSONError(w, "Method not allowed", 405)
		return
	}
	id := r.URL.Query().Get("request_id")
	if !validOperationID.MatchString(id) {
		SendJSONError(w, "Invalid request_id", 400)
		return
	}
	j, err := newSendJournal(s.messageStore.GetDB())
	if err != nil {
		SendJSONError(w, "Journal unavailable", 503)
		return
	}
	var state string
	var result sql.NullString
	err = j.db.QueryRow(`SELECT state,result FROM send_operations WHERE request_id=?`, id).Scan(&state, &result)
	if errors.Is(err, sql.ErrNoRows) {
		SendJSONError(w, "Operation not found; this is not permission to resend", 404)
		return
	}
	if err != nil {
		SendJSONError(w, "Journal unavailable", 503)
		return
	}
	var response any
	if result.Valid {
		_ = json.Unmarshal([]byte(result.String), &response)
	}
	if state == "dispatching" {
		state = "unknown_no_retry"
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]any{"request_id": id, "state": state, "response": response, "automatic_retry": false})
}

// Reconcile only an acknowledged text message into the local index. Never calls SendMessage.
func (s *Server) handleOperationReconcile(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		SendJSONError(w, "Method not allowed", 405)
		return
	}
	var input struct {
		RequestID string `json:"request_id"`
	}
	if json.NewDecoder(r.Body).Decode(&input) != nil || !validOperationID.MatchString(input.RequestID) {
		SendJSONError(w, "Invalid request_id", 400)
		return
	}
	j, err := newSendJournal(s.messageStore.GetDB())
	if err != nil {
		SendJSONError(w, "Journal unavailable", 503)
		return
	}
	var state, payload, result string
	if err = j.db.QueryRow(`SELECT state,payload,COALESCE(result,'') FROM send_operations WHERE request_id=?`, input.RequestID).Scan(&state, &payload, &result); err != nil || state != "sent" {
		SendJSONError(w, "No acknowledged message to reconcile", 409)
		return
	}
	var req bridgeTypes.SendMessageRequest
	var ack bridgeTypes.SendMessageResponse
	if json.Unmarshal([]byte(payload), &req) != nil || json.Unmarshal([]byte(result), &ack) != nil || ack.MessageID == "" {
		SendJSONError(w, "Incomplete acknowledgement", 409)
		return
	}
	if !ack.LocalStored && req.MediaPath == "" && req.Message != "" {
		sender := ""
		if s.client.Store != nil && s.client.Store.ID != nil {
			sender = s.client.Store.ID.ToNonAD().String()
		}
		err = s.messageStore.StoreMessage(ack.MessageID, ack.Recipient, sender, sender, req.Message, ack.Timestamp, true, "", "", "", "", nil, nil, nil, 0)
		if err != nil {
			SendJSONError(w, "Acknowledged but local indexing unavailable; never resend", 503)
			return
		}
		ack.LocalStored = true
		if err = j.finish(input.RequestID, "sent", ack); err != nil {
			SendJSONError(w, "Journal unavailable", 503)
			return
		}
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]any{"success": true, "message_id": ack.MessageID, "local_stored": ack.LocalStored, "resent": false})
}
