package main
import (
 "go.mau.fi/whatsmeow"
 waLog "go.mau.fi/whatsmeow/util/log"
 "whatsapp-client/internal/api"
 "whatsapp-client/internal/database"
 "whatsapp-client/internal/webhook"
 ext "whatsapp-client/internal/whatsapp"
)
func registerExtended(client *whatsmeow.Client) {
 store,err:=database.NewMessageStore()
 if err!=nil {panic("extended database initialization failed")}
 manager:=webhook.NewManager(store,waLog.Noop)
 // No delivery worker is started: webhooks remain inert until separately configured.
 api.NewServer(ext.WrapExisting(client),store,manager,8080,"127.0.0.1").RegisterExtendedHandlers()
}
