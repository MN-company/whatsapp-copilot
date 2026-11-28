package main

import "testing"

func TestMediaDirectPathPreservesQuery(t *testing.T) {
	for _, tc := range []struct{ input, want string }{
		{"https://mmg.whatsapp.net/v/audio.enc?auth=abc&x=2", "/v/audio.enc?auth=abc&x=2"},
		{"/v/audio.enc?auth=abc", "/v/audio.enc?auth=abc"},
		{"not-a-path", ""}, {"http://example.net/a", ""}, {"", ""},
	} {
		if got := extractDirectPathFromURL(tc.input); got != tc.want {
			t.Errorf("got %q want %q", got, tc.want)
		}
	}
}
