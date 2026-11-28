package main

import (
	"crypto/subtle"
	"net/http"
	"os"
)

// Legacy and Extended routes share authentication. Health is read-only.
func authenticatedBridge(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/health" {
			key := os.Getenv("API_KEY")
			if len(key) < 32 || subtle.ConstantTimeCompare([]byte(r.Header.Get("X-API-Key")), []byte(key)) != 1 {
				http.Error(w, "Unauthorized", http.StatusUnauthorized)
				return
			}
		}
		next.ServeHTTP(w, r)
	})
}
