package main
import("database/sql";"os";"path/filepath";"testing";"time")
func TestReceiptReplayPreservesCaption(t *testing.T){
 db,e:=sql.Open("sqlite3","file:"+filepath.Join(t.TempDir(),"test.db")+"?_foreign_keys=on");if e!=nil{t.Fatal(e)};defer db.Close()
 db.SetMaxOpenConns(1)
 _,e=db.Exec("CREATE TABLE chats(jid TEXT PRIMARY KEY,name TEXT,last_message_time TIMESTAMP); CREATE TABLE messages(id TEXT,chat_jid TEXT,sender TEXT,content TEXT,timestamp TIMESTAMP,is_from_me BOOLEAN,media_type TEXT,filename TEXT,url TEXT,media_key BLOB,file_sha256 BLOB,file_enc_sha256 BLOB,file_length INTEGER,direct_path TEXT,PRIMARY KEY(id,chat_jid),FOREIGN KEY(chat_jid) REFERENCES chats(jid))");if e!=nil{t.Fatal(e)}
 s:=&MessageStore{db:db};if e=s.initAttention();e!=nil{t.Fatal(e)}
 r:=receiveRecord{ID:"test",Chat:"123@s.whatsapp.net",Sender:"123",At:time.Now(),Content:"new caption",MediaType:"image",Source:"live"}
 if e=s.applyReceipt(r,false);e!=nil{t.Fatal(e)}
 r.Content="old caption";r.URL="recovered-url";dir:=t.TempDir();if e=spoolReceipt(dir,r);e!=nil{t.Fatal(e)}
 s.replayReceipts(dir)
 var caption string
 if e=db.QueryRow("SELECT content FROM messages WHERE id='test'").Scan(&caption);e!=nil||caption!="new caption"{t.Fatalf("caption %q, err %v",caption,e)}
 var url string
 if e=db.QueryRow("SELECT url FROM messages WHERE id='test'").Scan(&url);e!=nil||url!="recovered-url"{t.Fatalf("missing media recovery %q, err %v",url,e)}
 r.Source="history";r.Content="stale history";r.URL="stale-url"
 if e=s.applyReceipt(r,false);e!=nil{t.Fatal(e)}
 if e=db.QueryRow("SELECT content,url FROM messages WHERE id='test'").Scan(&caption,&url);e!=nil||caption!="new caption"||url!="recovered-url"{t.Fatal("history overwrote canonical metadata")}
 var count int
 if e=db.QueryRow("SELECT count(*) FROM message_attention WHERE message_id='test'").Scan(&count);e!=nil||count!=1{t.Fatal("attention not atomic")}
 entries,e:=os.ReadDir(dir);if e!=nil||len(entries)!=0{t.Fatal("spool not cleared")}
 r.MediaType="view_once_image";r.Content="private";r.URL="secret";r.MediaKey=[]byte("secret");r.sanitize()
 if r.URL!=""||r.MediaKey!=nil||r.Content=="private"{t.Fatal("view once metadata leaked")}
}
