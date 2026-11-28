package api

import (
 "net/http"
 "net/http/httptest"
 "os"
 "path/filepath"
 "testing"
)

func TestOutboundPauseMiddleware(t *testing.T) {
 dir := t.TempDir()
 t.Setenv("STATE_DIR", dir)
 handler := OutboundPauseMiddleware(func(w http.ResponseWriter,r *http.Request){w.WriteHeader(http.StatusNoContent)})
 request := func(method,path string) int {
  w:=httptest.NewRecorder()
  handler(w,httptest.NewRequest(method,path,nil))
  return w.Code
 }
 if request("POST","/api/extended/send")!=204 {t.Fatal("unpaused write blocked")}
 if err:=os.WriteFile(filepath.Join(dir,"outbound-paused"),[]byte("paused"),0600);err!=nil {t.Fatal(err)}
 if request("POST","/api/extended/send")!=503 {t.Fatal("paused write admitted")}
 if request("GET","/api/operations/status")!=204 {t.Fatal("status unavailable")}
 if request("POST","/api/operations/reconcile")!=204 {t.Fatal("reconciliation blocked")}
 if err:=os.Remove(filepath.Join(dir,"outbound-paused"));err!=nil {t.Fatal(err)}
 if request("POST","/api/extended/send")!=204 {t.Fatal("resume failed")}
}
