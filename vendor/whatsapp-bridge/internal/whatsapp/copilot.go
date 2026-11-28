package whatsapp

import (
	"errors"
	"go.mau.fi/whatsmeow"
	waLog "go.mau.fi/whatsmeow/util/log"
	"time"
	"whatsapp-client/internal/antiban"
	"whatsapp-client/internal/config"
)

// WrapExisting shares the live client; never opens a session or calls Connect.
func WrapExisting(client *whatsmeow.Client) *Client {
	cfg := config.NewConfig()
	type initialized struct {
		protection *antiban.SendInterceptor
		err        error
	}
	result := make(chan initialized)
	done := make(chan struct{})
	go func() {
		p, e := antiban.NewSendInterceptor(antiban.LoadConfig())
		select {
		case result <- initialized{p, e}:
		case <-done:
			if p != nil {
				p.Close()
			}
		}
	}()
	var protection *antiban.SendInterceptor
	select {
	case state := <-result:
		protection = state.protection
		if state.err != nil {
			protection = antiban.NewUnavailableInterceptor(state.err)
		}
	case <-time.After(3 * time.Second):
		close(done)
		protection = antiban.NewUnavailableInterceptor(errors.New("protection initialization timed out"))
	}
	return &Client{Client: client, logger: waLog.Noop, cfg: cfg, startedAt: time.Now(), antiban: protection, presence: newPresenceManager(cfg.PresenceMode, cfg.PresenceLingerMin, cfg.PresenceLingerMax), pairingSuccessChan: make(chan struct{}, 1)}
}
