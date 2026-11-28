package api

import (
	"database/sql"
	_ "github.com/mattn/go-sqlite3"
	"sync"
	"testing"
	bridgeTypes "whatsapp-client/internal/types"
)

func TestConcurrentReservationsDispatchOnlyOne(t *testing.T) {
	db, err := sql.Open("sqlite3", "file:"+t.TempDir()+"/ops.db?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	db.SetMaxOpenConns(1)
	j, err := newSendJournal(db)
	if err != nil {
		t.Fatal(err)
	}
	req := bridgeTypes.SendMessageRequest{RequestID: "synthetic-concurrent", Recipient: "1@s.whatsapp.net", Message: "synthetic"}
	var wg sync.WaitGroup
	results := make(chan bool, 8)
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			fresh, _, _, e := j.reserve(req.RequestID, req)
			if e != nil {
				t.Error(e)
			}
			results <- fresh
		}()
	}
	wg.Wait()
	close(results)
	n := 0
	for fresh := range results {
		if fresh {
			n++
		}
	}
	if n != 1 {
		t.Fatal(n)
	}
}
