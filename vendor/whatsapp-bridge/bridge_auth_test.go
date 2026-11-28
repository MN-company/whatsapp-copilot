package main
import("net/http";"net/http/httptest";"strings";"testing")
func TestLegacyBridgeAuthentication(t *testing.T) {
 key:=strings.Repeat("x",32);t.Setenv("API_KEY",key)
 h:=authenticatedBridge(http.HandlerFunc(func(w http.ResponseWriter,r *http.Request){w.WriteHeader(204)}))
 for _,c:=range []struct{path,key string;want int}{{"/api/health","",204},{"/api/download","",401},{"/api/refresh-read-state","wrong",401},{"/api/download",key,204}} {
  r:=httptest.NewRequest("GET",c.path,nil);r.Header.Set("X-API-Key",c.key);w:=httptest.NewRecorder();h.ServeHTTP(w,r)
  if w.Code!=c.want {t.Fatalf("%s got %d want %d",c.path,w.Code,c.want)}
 }
 t.Setenv("API_KEY","");w:=httptest.NewRecorder();h.ServeHTTP(w,httptest.NewRequest("GET","/api/download",nil));if w.Code!=401 {t.Fatal("missing key must fail closed")}
}
